//! Capture camera-produced JPEG or opt-in packed YUYV directly. The control path never waits for
//! USB, decoding, JPEG compression or a slow consumer.
use serde_json::{json, Value};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const CAMERAS: [(&str, &str); 5] = [
    ("front_left", "/dev/cameraFrontLeft"),
    ("front_right", "/dev/cameraFrontRight"),
    ("wrist_left", "/dev/cameraWristLeft"),
    ("wrist_right", "/dev/cameraWristRight"),
    ("front_bottom", "/dev/cameraFrontBottom"),
];
const FRESH: Duration = Duration::from_millis(500);

// Keep a recent first frame for a new stream. Demand comes from actual
// readers (including QA), independently of control mode and transport.
const WARM_PERIOD: Duration = Duration::from_millis(100);
const IDLE_PERIOD: Duration = Duration::from_millis(200);
const READER_GRACE: Duration = Duration::from_secs(1);
const WARM_FOR: Duration = Duration::from_secs(4);

pub(crate) mod dma;
pub(crate) mod events;
pub mod yuyv;
pub type Frame = (&'static str, Arc<Vec<u8>>);
#[derive(Default)]
struct Slot {
    last: Option<(Instant, Arc<Vec<u8>>)>,
    // Only present for direct raw capture. In that case last stores
    // the capture timestamp and an empty scheduling handle, never pixels.
    mapped: Option<dma::Lease>,
    retired: Option<Arc<Vec<u8>>>,
    error: Option<String>,
    sequence: u64,
    listener: Option<events::Listener>,
    reader_until: Option<Instant>,
    // Direct demand is exclusive. Any ordinary reader (cloud, QA, legacy)
    // takes priority and requests camera-produced MJPEG again.
    direct_until: Option<Instant>,
    is_yuyv: bool,
}
impl Slot {
    fn fresh(&self, now: Instant) -> Option<&Arc<Vec<u8>>> {
        self.last
            .as_ref()
            .filter(|(stamp, _)| now.saturating_duration_since(*stamp) < FRESH)
            .map(|(_, frame)| frame)
    }
    fn request(&mut self, now: Instant) -> Option<Arc<Vec<u8>>> {
        self.reader_until = Some(now + READER_GRACE);
        if self.is_yuyv {
            return None;
        }
        self.fresh(now).cloned()
    }
    fn wants_yuyv(&self, now: Instant) -> bool {
        self.direct_until.is_some_and(|until| now < until)
            && self.reader_until.is_none_or(|until| now >= until)
    }
    fn streaming(&self, now: Instant) -> bool {
        self.direct_until.is_some_and(|until| now < until)
            || self.reader_until.is_some_and(|until| now < until)
    }
    fn capture(&mut self, stamp: Instant, payload: &[u8]) {
        let native = self.preview_demand();
        // Still drain and validate every UVC buffer. A skipped copy must
        // never advance the timestamp or sequence of the retained bytes.
        if !self.streaming(stamp) {
            self.retired = None;
            // Keep rapid reconnects warm. Fixed-rate cameras still need
            // every USB buffer drained, even with no viewer attached.
            let period = match self.reader_until.max(self.direct_until) {
                Some(until) if stamp.duration_since(until) < WARM_FOR => WARM_PERIOD,
                _ => IDLE_PERIOD,
            };
            if self
                .last
                .as_ref()
                .is_some_and(|(at, _)| stamp.saturating_duration_since(*at) < period)
            {
                return;
            }
        }
        self.mapped = None;
        self.store(stamp, payload);
        if native {
            self.preview_ready();
        }
    }
    fn store(&mut self, stamp: Instant, payload: &[u8]) {
        // A reader may hold an older frame across captures. Reuse only
        // uniquely held storage, never overwrite a reader's bytes or clone
        // an old frame just to overwrite it.
        let streaming = self.streaming(stamp);
        let (at, frame) = self.last.get_or_insert_with(|| (stamp, Arc::default()));
        if Arc::get_mut(frame).is_none() {
            // The native publisher can hold the previous sample until it
            // receives a replacement. Rotate one spare across that handoff.
            // Slow readers keep their bytes and never delay UVC capture.
            let mut next = self.retired.take().unwrap_or_default();
            if Arc::get_mut(&mut next).is_none() {
                next = Arc::default();
            }
            std::mem::swap(frame, &mut next);
            if next.capacity() <= 256 * 1024 && streaming {
                self.retired = Some(next);
            }
        }
        let bytes = Arc::get_mut(frame).unwrap();
        bytes.clear();
        if payload.len() > bytes.capacity() || bytes.capacity() > payload.len().max(64 * 1024) * 4 {
            // Page rounding avoids repeated growth as frame lengths vary.
            // Release exceptional, oversized allocations on the next normal frame.
            *bytes = Vec::with_capacity(payload.len().next_multiple_of(4096));
        }
        bytes.extend_from_slice(payload);
        *at = stamp;
        self.error = None;
        self.sequence = self.sequence.wrapping_add(1);
    }
    fn mapped_capture(&mut self, stamp: Instant, lease: dma::Lease) {
        debug_assert!(self.is_yuyv);
        let native = self.preview_demand();
        if self.mapped.is_none() {
            self.last = Some((stamp, Arc::default()));
            self.retired = None;
        } else if let Some((at, _)) = &mut self.last {
            *at = stamp;
        }
        self.mapped = Some(lease);
        self.error = None;
        self.sequence = self.sequence.wrapping_add(1);
        if native {
            self.preview_ready();
        }
    }
    fn failed(&mut self, error: io::Error) {
        self.mapped = None;
        self.last = None;
        self.retired = None;
        self.error = Some(error.to_string());
    }
}
pub struct Cameras {
    slots: Vec<Arc<Mutex<Slot>>>,
    quit: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
}
impl Cameras {
    /// Call only inside the robot host after acquiring the hardware lock.
    pub fn start() -> Self {
        let mut result = Self {
            slots: Vec::new(),
            quit: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
        };
        for (name, path) in CAMERAS {
            let slot = Arc::new(Mutex::new(Slot::default()));
            result.slots.push(slot.clone());
            let quit = result.quit.clone();
            let status = slot.clone();
            match thread::Builder::new().name(name.into()).spawn(move || {
                let mut pause = Duration::from_millis(50);
                let mut can_try_raw = true;
                while !quit.load(Ordering::Relaxed) {
                    let raw = can_try_raw && slot.lock().unwrap().wants_yuyv(Instant::now());
                    let res = capture(path, raw, &quit, |at, frame, mapped| {
                        let mut current = slot.lock().unwrap();
                        if current.is_yuyv != raw {
                            current.mapped = None;
                            current.last = None;
                            current.retired = None;
                            current.is_yuyv = raw;
                        }
                        if let Some(lease) = mapped {
                            current.mapped_capture(at, lease);
                        } else {
                            current.capture(at, frame);
                        }
                        pause = Duration::from_millis(50);
                        // Exit the capture loop before reopening in another
                        // format. No other thread opens this camera.
                        raw == (can_try_raw && current.wants_yuyv(Instant::now()))
                    });
                    if raw {
                        let mut slot = slot.lock().unwrap();
                        if slot.mapped.take().is_some() {
                            slot.last = None;
                        }
                    }
                    if let Err(e) = res {
                        if raw {
                            // Driver refusal, bad layout or a raw stream stall.
                            // Retry MJPG immediately, without repeated mode churn.
                            can_try_raw = false;
                            slot.lock().unwrap().failed(e);
                            continue;
                        }
                        slot.lock().unwrap().failed(e);
                        thread::park_timeout(pause);
                        pause = (pause * 2).min(Duration::from_secs(1));
                    }
                }
            }) {
                Ok(worker) => result.workers.push(worker),
                Err(error) => status.lock().unwrap().failed(error),
            }
        }
        result
    }
    pub fn frames(&self) -> Vec<Frame> {
        self.captured().map(|(frame, _)| frame).collect()
    }
    /// Read the exact capture time and JPEG under one slot lock. A status
    /// sample taken before the frame lookup may refer to a different capture.
    pub fn captured(&self) -> impl Iterator<Item = (Frame, Instant)> + '_ {
        let now = Instant::now();
        self.slots
            .iter()
            .zip(CAMERAS)
            .filter_map(move |(slot, (name, _))| {
                let mut slot = slot.lock().unwrap();
                let frame = slot.request(now)?;
                Some(((name, frame), slot.last.as_ref()?.0))
            })
    }
    /// Kiosk-only samples don't need the full per-camera wire report.
    pub fn health(&self) -> Value {
        let now = Instant::now();
        self.slots
            .iter()
            .zip(CAMERAS)
            .map(|(slot, (name, _))| {
                (
                    name.to_owned(),
                    Value::Bool(slot.lock().unwrap().fresh(now).is_some()),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
    pub fn status(&self) -> Value {
        let now = Instant::now();
        let mut result = json!({});
        for (slot, (name, _)) in self.slots.iter().zip(CAMERAS) {
            let (age, healthy, error, sequence) = {
                let s = slot.lock().unwrap();
                (
                    s.last
                        .as_ref()
                        .map(|(at, _)| now.saturating_duration_since(*at).as_secs_f64()),
                    s.fresh(now).is_some(),
                    s.error.clone(),
                    s.sequence,
                )
            };
            result[name] = json!({"healthy":healthy,"age_s":age,"error":error,"sequence":sequence});
        }
        result
    }
}
impl Drop for Cameras {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        for w in &self.workers {
            w.thread().unpark();
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

#[cfg(any(test, all(target_os = "linux", target_pointer_width = "64")))]
fn jpeg(bytes: &[u8]) -> Option<&[u8]> {
    if !(4..=1_048_576).contains(&bytes.len()) || !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    // Some UVC devices pad the packet after JPEG EOI.
    let end = bytes.windows(2).rposition(|w| w == [0xff, 0xd9])? + 2;
    Some(&bytes[..end])
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn capture(
    _: &str,
    _: bool,
    _: &AtomicBool,
    _: impl FnMut(Instant, &[u8], Option<dma::Lease>) -> bool,
) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
use v4l2::capture;

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod v4l2 {
    use super::*;
    use std::{
        fs::OpenOptions,
        mem::size_of,
        os::{
            fd::{AsRawFd, RawFd},
            unix::fs::OpenOptionsExt,
        },
    };
    // Linux videodev2.h, single-planar VIDEO_CAPTURE and MMAP on a 64-bit Pi.
    const VIDEO: u32 = 1;
    const MMAP: u32 = 1;
    const MJPG: u32 = u32::from_le_bytes(*b"MJPG");
    #[repr(C, align(8))]
    struct Format {
        kind: u32,
        pad: u32,
        width: u32,
        height: u32,
        format: u32,
        field: u32,
        bytes_per_line: u32,
        rest: [u8; 180],
    }
    #[derive(Default)]
    #[repr(C)]
    struct Buffer {
        index: u32,
        kind: u32,
        used: u32,
        flags: u32,
        field: u32,
        pad: u32,
        seconds: i64,
        micros: i64,
        timecode: [u8; 16],
        sequence: u32,
        memory: u32,
        offset: u64,
        length: u32,
        reserved: u32,
        request_fd: i32,
        padding: u32,
    }
    const _: () = assert!(size_of::<Buffer>() == 88 && size_of::<Format>() == 208);
    impl Buffer {
        fn captured_at(&self, now: Instant) -> Option<Instant> {
            // Use the driver's monotonic exposure timestamp when available.
            // CPU pressure must not make an old queued frame look live.
            if self.flags & 0xe000 != 0x2000 {
                return Some(now);
            }
            let mut clock = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut clock) } != 0
                || !(0..1_000_000).contains(&self.micros)
            {
                return None;
            }
            let age_us = (i128::from(clock.tv_sec) - i128::from(self.seconds)) * 1_000_000
                + i128::from(clock.tv_nsec / 1_000 - self.micros);
            let age = Duration::from_micros(u64::try_from(age_us).ok()?);
            if age >= FRESH {
                return None;
            }
            now.checked_sub(age)
        }
        fn new(index: u32) -> Self {
            Self {
                index,
                kind: VIDEO,
                memory: MMAP,
                ..Self::default()
            }
        }
    }
    // ioctl size comes from the actual backing object to avoid kernel writes
    // past the Rust allocation. All members accept every bit pattern.
    pub(super) fn call<T>(fd: RawFd, n: u32, data: &mut T) -> io::Result<()> {
        let code = 0xc0005600u32 | ((size_of::<T>() as u32) << 16) | n;
        if unsafe { libc::ioctl(fd, code as _, data) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    struct Region(*mut libc::c_void, usize);
    impl Drop for Region {
        fn drop(&mut self) {
            unsafe {
                libc::munmap(self.0, self.1);
            }
        }
    }
    struct Stream(RawFd);
    impl Drop for Stream {
        fn drop(&mut self) {
            // STREAMOFF before unmapping. The File lives until after all buffers.
            unsafe {
                libc::ioctl(self.0, 0x40045613 as _, &VIDEO);
            }
        }
    }
    fn invalid() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "UVC 320x240 capture unavailable",
        )
    }
    pub(super) fn capture(
        path: &str,
        raw: bool,
        quit: &AtomicBool,
        mut publish: impl FnMut(Instant, &[u8], Option<dma::Lease>) -> bool,
    ) -> io::Result<()> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        let fd = file.as_raw_fd();
        let fourcc = if raw {
            u32::from_le_bytes(*b"YUYV")
        } else {
            MJPG
        };
        let mut fmt = Format {
            kind: VIDEO,
            pad: 0,
            width: 320,
            height: 240,
            format: fourcc,
            field: 0,
            bytes_per_line: 0,
            rest: [0; 180],
        };
        call(fd, 5, &mut fmt)?; // S_FMT
        if (fmt.width, fmt.height, fmt.format) != (320, 240, fourcc)
            || (raw && fmt.bytes_per_line != 640)
        {
            return Err(invalid());
        }
        let mut rate = [0u32; 51];
        rate[0] = VIDEO;
        rate[3] = 1;
        rate[4] = 30;
        let _ = call(fd, 22, &mut rate); // S_PARM, optional on fixed-rate devices

        // Only opt-in raw streams can lend exported buffers. Keep the
        // standard MMAP path ready if export fails or the pool is busy.
        let shared = raw && std::env::var("SOURCCEY_H264_DMABUF").as_deref() == Ok("1");
        let mut req = [if shared { 4u32 } else { 2 }, VIDEO, MMAP, 0, 0];
        if let Err(error) = call(fd, 8, &mut req) {
            if !shared {
                return Err(error);
            }
            req = [2, VIDEO, MMAP, 0, 0];
            call(fd, 8, &mut req)?;
        }
        if !(2..=8).contains(&req[0]) {
            return Err(invalid());
        }
        let mut regions = Vec::new();
        for i in 0..req[0] {
            let mut b = Buffer::new(i);
            call(fd, 9, &mut b)?;
            let len = b.length as usize;
            if !(1..=4 * 1024 * 1024).contains(&len) {
                return Err(invalid());
            }
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    b.offset as libc::off_t,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let region = Region(ptr, len);
            if ptr.is_null() {
                return Err(invalid());
            }
            regions.push(region);
        }
        let mut pool = if shared && regions.iter().all(|r| r.1 >= yuyv::SIZE) {
            dma::Pool::export(fd, req[0])
        } else {
            None
        };
        if shared {
            eprintln!(
                "{path}: {}",
                if pool.is_some() {
                    "DMA-BUF exports available for raw capture"
                } else {
                    "DMA-BUF export unavailable, using copied MMAP capture"
                }
            );
        }
        for i in 0..req[0] {
            call(fd, 15, &mut Buffer::new(i))?;
        }
        if unsafe { libc::ioctl(fd, 0x40045612 as _, &VIDEO) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let _stream = Stream(fd);
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut last = Instant::now();
        while !quit.load(Ordering::Relaxed) {
            if last.elapsed() > Duration::from_secs(1) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Some(pool) = &mut pool {
                pool.reclaim(|index, mapping| {
                    if !mapping.reusable() {
                        return Err(invalid());
                    }
                    call(fd, 15, &mut Buffer::new(index))
                })?;
            }
            let rc = unsafe { libc::poll(&mut poll, 1, 100) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            if rc == 0 {
                continue;
            }
            if poll.revents & libc::POLLIN == 0 {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let mut b = Buffer::new(0);
            if let Err(e) = call(fd, 17, &mut b) {
                if e.kind() == io::ErrorKind::WouldBlock {
                    continue;
                }
                return Err(e);
            }
            let at = b.captured_at(Instant::now());
            let region = regions.get(b.index as usize).ok_or_else(invalid)?;
            if b.used as usize > region.1 {
                return Err(invalid());
            }
            if let Some(stamp) = at.filter(|_| b.flags & 0x40 == 0 && b.used as usize == yuyv::SIZE)
            {
                // SAFETY: this is the current DQBUF index, validated above.
                // A leased buffer skips QBUF until reclaim has exclusive access.
                if let Some(lease) = pool
                    .as_mut()
                    .and_then(|p| unsafe { p.lease(b.index as usize) })
                {
                    if !publish(stamp, &[], Some(lease)) {
                        return Ok(());
                    }
                    last = stamp;
                    // Requeue on the capture thread after all readers drop.
                    continue;
                }
            }
            // Only borrow after DQBUF and before QBUF. The owned JPEG is one
            // copy regardless of the number of consumers.
            let data =
                unsafe { std::slice::from_raw_parts(region.0.cast::<u8>(), b.used as usize) };
            if let Some(at) = at.filter(|_| b.flags & 0x40 == 0) {
                let valid = if raw {
                    (data.len() == yuyv::SIZE).then_some(data)
                } else {
                    jpeg(data)
                };
                if let Some(frame) = valid {
                    if !publish(at, frame, None) {
                        return Ok(());
                    }
                    last = at;
                }
            }
            call(fd, 15, &mut b)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_sampling_resumes_on_read_and_expires() {
        let mut slot = Slot::default();
        let start = Instant::now();
        let at = |n: u64| start + Duration::from_micros(n * 1_000_000 / 30);
        for n in 0..300 {
            slot.capture(at(n), &[n as u8]);
        }
        assert_eq!(slot.sequence, 50);
        let held = slot.request(at(300)).unwrap();
        assert_eq!(&**held, &[294_u16 as u8]);
        for n in 300..600 {
            slot.capture(at(n), &[n as u8]);
            assert_eq!(&**slot.request(at(n)).unwrap(), &[n as u8]);
        }
        assert_eq!(slot.sequence, 350);
        assert_eq!(&**held, &[294_u16 as u8]);
        for n in 600..660 {
            slot.capture(at(n), &[n as u8]);
        }
        assert_eq!(slot.sequence, 389);
        assert!(slot.request(at(675)).is_none());
        slot.capture(at(676), &[4]);
        slot.capture(at(677), &[5]);
        assert_eq!(&**slot.fresh(at(677)).unwrap(), &[5]);
    }
    #[test]
    fn reconnects_stay_warm_then_idle_without_faking_a_new_frame() {
        let mut slot = Slot::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(slot.request(start).is_none());
        slot.capture(at(990), &[1]);
        slot.capture(at(1090), &[2]);
        slot.capture(at(4890), &[3]);
        slot.capture(at(4990), &[4]);
        slot.capture(at(5090), &[5]);
        assert_eq!(slot.sequence, 4);
        assert_eq!(slot.last.as_ref().unwrap().0, at(4990));
        let first = slot.request(at(5189)).unwrap();
        assert_eq!(first.as_slice(), &[4]);
        slot.capture(at(5190), &[6]);
        slot.capture(at(5223), &[7]);
        assert_eq!(slot.sequence, 6);
        assert_eq!(slot.request(at(5224)).unwrap().as_slice(), &[7]);
        assert_eq!(first.as_slice(), &[4]);
        slot.failed(io::ErrorKind::NotConnected.into());
        assert!(slot.request(at(5225)).is_none());
        slot.capture(at(5226), &[8]);
        assert_eq!(slot.fresh(at(5227)).unwrap().as_slice(), &[8]);
    }
    #[test]
    fn idle_health_matches_wire_and_does_not_request_frames() {
        let slot = Arc::new(Mutex::new(Slot::default()));
        let cameras = Cameras {
            slots: vec![slot.clone()],
            quit: Arc::default(),
            workers: vec![],
        };
        let now = Instant::now();
        slot.lock().unwrap().capture(now, &[1]);
        assert_eq!(cameras.health()["front_left"], true);
        assert_eq!(
            cameras.health()["front_left"],
            cameras.status()["front_left"]["healthy"]
        );
        let mut s = slot.lock().unwrap();
        s.capture(now + Duration::from_millis(20), &[2]);
        assert_eq!(s.last.as_ref().unwrap().0, now);
        assert!(s.fresh(now + FRESH).is_none());
        s.failed(io::ErrorKind::NotConnected.into());
        drop(s);
        assert_eq!(cameras.health()["front_left"], false);
        slot.lock().unwrap().capture(now, &[3]);
        assert_eq!(&**cameras.frames()[0].1, &[3]);
        slot.lock().unwrap().capture(now, &[4]);
        assert_eq!(&**cameras.frames()[0].1, &[4]);
        let ((_, bytes), at) = cameras.captured().next().unwrap();
        slot.lock()
            .unwrap()
            .capture(now + Duration::from_millis(30), &[5]);
        assert_eq!(at, now);
        assert_eq!(bytes.as_slice(), &[4]);
        assert_eq!(
            cameras.captured().next().unwrap().1,
            now + Duration::from_millis(30)
        );
    }
    #[test]
    fn malformed_frames_and_padding() {
        assert!(jpeg(&[0xff, 0xd8, 1, 2]).is_none());
        assert!(jpeg(&[0, 1, 0xff, 0xd9]).is_none());
        let data = [0xff, 0xd8, 1, 2, 0xff, 0xd9, 0, 0];
        assert_eq!(jpeg(&data), Some(&data[..6]));
        assert!(jpeg(&vec![0; 1_048_577]).is_none());
    }
    #[test]
    fn single_slot_freshness_disconnect_reconnect() {
        let mut s = Slot::default();
        let at = Instant::now();
        assert!(s.fresh(at).is_none());
        s.store(at, &[1]);
        let held = s.fresh(at).unwrap().clone();
        s.store(at, &[2]);
        assert_eq!(&**s.fresh(at).unwrap(), &[2]);
        assert_eq!(&*held, &[1]);
        assert!(s.fresh(at + FRESH).is_none());
        s.failed(io::ErrorKind::NotConnected.into());
        assert!(s.fresh(at).is_none());
        s.store(at, &[3]);
        assert!(s.error.is_none());
        assert_eq!(s.sequence, 3);
    }
    #[test]
    fn capture_reuses_two_buffers_across_native_publications() {
        let mut slot = Slot::default();
        let at = Instant::now();
        let mut pixels = vec![0; 24 * 1024];
        let mut addresses = [std::ptr::null(); 2];
        let mut reader: Option<Arc<Vec<u8>>> = None;
        for i in 0..300 {
            let now = at + Duration::from_millis(i as u64 * 33);
            pixels[0] = i as u8;
            slot.capture(now, &pixels);
            if let Some(old) = &reader {
                assert_eq!(old[0], (i - 1) as u8);
            }
            reader = slot.request(now);
            let bytes = reader.as_ref().unwrap();
            if i < 2 {
                addresses[i] = bytes.as_ptr();
            } else {
                assert_eq!(addresses[i % 2], bytes.as_ptr());
            }
            assert_eq!(bytes[0], i as u8);
        }
        assert_ne!(addresses[0], addresses[1]);
        assert!(slot.retired.is_some());
        drop(reader);
        slot.capture(at + Duration::from_secs(12), &pixels);
        assert!(slot.retired.is_none());
    }

    #[test]
    fn capture_releases_oversized_and_failed_slots() {
        let mut slot = Slot::default();
        let at = Instant::now();
        slot.store(at, &vec![1; 1_048_576]);
        let huge = slot.request(at).unwrap();
        slot.store(at, &[2]);
        assert!(slot.retired.is_none());
        let held = slot.request(at).unwrap();
        slot.store(at, &[3]);
        let also_held = slot.request(at).unwrap();
        slot.store(at, &[4]);
        assert_eq!(also_held.as_slice(), &[3]);
        assert_eq!(held.as_slice(), &[2]);
        assert_eq!(huge[0], 1);
        slot.failed(io::ErrorKind::NotConnected.into());
        assert!(slot.retired.is_none());
        assert!(slot.last.is_none());
    }

    #[test]
    fn variable_length_frames_recycle_storage_and_shed_oversized_buffers() {
        let mut slot = Slot::default();
        let now = Instant::now();
        let bytes = vec![1; 1_048_576];
        slot.store(now, &bytes);
        assert_eq!(slot.fresh(now).unwrap().capacity(), bytes.len());
        slot.store(now, &bytes[..24576]);
        let first = slot.fresh(now).unwrap();
        assert_eq!(first.capacity(), 24576);
        let (handle, buffer) = (Arc::as_ptr(first), first.as_ptr());
        for i in 0..300 {
            slot.store(now, &bytes[..(12000 + i * 41)]);
            let current = slot.fresh(now).unwrap();
            assert_eq!((Arc::as_ptr(current), current.as_ptr()), (handle, buffer));
            assert_eq!(current.len(), 12000 + i * 41);
        }
    }
}
