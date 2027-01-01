//! Optional, single-viewer LAN camera transport. No actuator or camera driver
//! handles cross into this worker. A slow socket can hold one batch in flight
//! while the publisher continually replaces the one most recent observation.
mod h264;
mod resize;
use super::{preview::Preview, preview_policy::NAMES};
use crate::drivers::cameras::{events::CameraEvents, yuyv::Capture, Cameras, Frame};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::{self, IoSlice},
    net::SocketAddr,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpSocket, TcpStream},
    sync::watch,
    time::{sleep_until, timeout},
};

#[derive(Default, Clone)]
struct Batch {
    jpeg: Vec<(Frame, Instant)>,
    raw: Option<Capture>,
}

#[derive(Default)]
struct Demand {
    mode: AtomicU8,
    // Zero means no raw request. Otherwise camera index plus one.
    raw: AtomicU8,
}
const CLOSED: u8 = 0;
const IDLE: u8 = 1;
const LIVE: u8 = 2;
const LEASE: Duration = Duration::from_secs(2);
const WRITE_LIMIT: Duration = Duration::from_millis(200);

pub struct NativeCamera {
    origin: Instant,
    address: SocketAddr,
    active: Arc<Demand>,
    latest: watch::Sender<Batch>,
    source: Option<Arc<CameraEvents>>,
}

impl NativeCamera {
    pub fn snapshot_ms(&self, at: Instant) -> u64 {
        Clock(self.origin).ms(at)
    }
    /// Only called when LAN observations are enabled. Port conflicts and
    /// runtime startup failures leave ordinary protocol 3 available.
    pub fn bind(address: SocketAddr, profile: &Value) -> io::Result<Self> {
        Self::listen(address, profile, None)
    }

    pub fn bind_cameras(
        address: SocketAddr,
        profile: &Value,
        cameras: Arc<Cameras>,
    ) -> io::Result<Self> {
        Self::listen(address, profile, Some(Arc::new(CameraEvents::new(cameras))))
    }

    fn listen(
        address: SocketAddr,
        profile: &Value,
        source: Option<Arc<CameraEvents>>,
    ) -> io::Result<Self> {
        let binding = ["device", "boot", "revision"]
            .map(|k| profile[k].as_str().unwrap())
            .join(":");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _enter = runtime.enter();
            let socket = TcpSocket::new_v4()?;
            #[cfg(unix)]
            socket.set_reuseaddr(true)?;
            socket.set_send_buffer_size(128 * 1024)?;
            socket.bind(address)?;
            socket.listen(1)?
        };
        let address = listener.local_addr()?;
        let active = Arc::new(Demand::default());
        let origin = Instant::now();
        let ready = active.clone();
        let events = source.clone();
        let (latest, mut batches) = watch::channel(Batch::default());
        thread::Builder::new()
            .name("native-camera".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let clock = Clock(origin);
                    loop {
                        tokio::select! {
                            accepted = listener.accept() => {
                                let Ok((socket, _)) = accepted else { break };
                                let _ = serve(socket, &binding, &clock, &ready, &mut batches,events.as_deref()).await;
                                if let Some(source)=events.as_ref(){source.clear();}
                                ready.raw.store(0, Ordering::Release);
                                ready.mode.store(CLOSED, Ordering::Release);
                            }
                            changed = batches.changed() => if changed.is_err() { break },
                        }
                    }
                })
            })?;
        Ok(Self {
            origin,
            address,
            active,
            latest,
            source,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn available(&self) -> bool {
        !self.latest.is_closed()
    }

    pub fn active(&self) -> bool {
        self.available() && self.active.mode.load(Ordering::Acquire) != CLOSED
    }

    pub fn idle(&self) -> bool {
        self.available() && self.active.mode.load(Ordering::Acquire) == IDLE
    }

    /// Local opt-in only. A client cannot select a new device or a format.
    pub fn direct_camera(&self) -> Option<&'static str> {
        if !self.available() || self.active.mode.load(Ordering::Acquire) != LIVE {
            return None;
        }
        let index = self.active.raw.load(Ordering::Acquire).checked_sub(1)?;
        NAMES.get(usize::from(index)).copied()
    }

    /// Refresh the short LAN observation lease without copying frames or
    /// waking the socket for every telemetry publication.
    pub fn advertise(&self, data: &mut Value) -> bool {
        if !self.available() {
            return false;
        }
        if let Some(source) = &self.source {
            source.observed();
        }
        data["capabilities"]["native_camera_v1"] = json!(true);
        let active = self.active();
        if active {
            data["native_camera_active"] = json!(true);
        }
        active
    }

    /// Only call for a writable LAN observation, after publishing any
    /// unmodified relay packet. A true return diverts just the JPEGs.
    pub fn route(&self, frames: &[(Frame, Instant)], data: &mut Value) -> bool {
        self.route_direct(frames, None, data)
    }

    pub fn route_direct(
        &self,
        frames: &[(Frame, Instant)],
        raw: Option<Capture>,
        data: &mut Value,
    ) -> bool {
        if !self.available() {
            return false;
        }
        data["capabilities"]["native_camera_v1"] = json!(true);
        let routed = self.publish_batch(frames, raw);
        if routed {
            data["native_camera_active"] = json!(true);
        }
        routed
    }

    pub fn publish(&self, frames: &[(Frame, Instant)]) -> bool {
        self.publish_batch(frames, None)
    }

    fn publish_batch(&self, frames: &[(Frame, Instant)], raw: Option<Capture>) -> bool {
        let mode = self.active.mode.load(Ordering::Acquire);
        if mode == LIVE {
            // Reuse the single pending vector. The receiver holds only a
            // brief guard to clone the Arc handles, never through a write.
            self.latest.send_modify(|pending| {
                pending.jpeg.clear();
                pending.jpeg.extend_from_slice(frames);
                pending.raw = raw;
            });
        } else {
            self.latest.send_if_modified(|pending| {
                pending.jpeg.clear();
                pending.raw = None;
                false
            });
        }
        mode != CLOSED && self.available()
    }
}

// A common monotonic origin for client clock samples and the capture Instant
// attached to each JPEG. Allow one second for a pre-existing warm camera slot.
struct Clock(Instant);
impl Clock {
    fn ms(&self, instant: Instant) -> u64 {
        if instant >= self.0 {
            1000 + instant.duration_since(self.0).as_millis() as u64
        } else {
            1000u64.saturating_sub(self.0.duration_since(instant).as_millis() as u64)
        }
    }
    fn now(&self) -> u64 {
        self.ms(Instant::now())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Header<'a> {
    binding: &'a str,
    nonce: u64,
    received_ms: u64,
    sent_ms: u64,
    h264: bool,
    adaptive: bool,
    on_demand: bool,
    #[serde(skip)]
    negotiated: bool,
    dataset: bool,
    dataset_v1: bool,
    dataset_pacing: bool,
    #[serde(skip)]
    interval: u64,
    #[serde(skip)]
    last_dataset: [u64; 5],
    #[serde(skip)]
    originals: [Original; 5],
    frames: Vec<Image>,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Image {
    name: &'static str,
    bytes: usize,
    captured_ms: u64,
    preview: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeat_ms: Option<u64>,
    #[serde(skip)]
    payload: Arc<Vec<u8>>,
}

// A bounded comparison buffer avoids pinning the driver's rotating Arc or
// an encoder output slot. Require exact equality, including JPEG metadata.
#[derive(Default)]
struct Original {
    bytes: Vec<u8>,
    last: u64,
    sent: u64,
}

impl Original {
    fn compare(&mut self, image: &mut Image) {
        if image.preview || image.previous_ms.is_some() || image.captured_ms <= self.last {
            return;
        }
        let last = std::mem::replace(&mut self.last, image.captured_ms);
        if last != 0 && self.last - self.sent < 1000 && self.bytes == *image.payload {
            image.repeat_ms = Some(last);
            image.bytes = 0;
        } else {
            self.sent = self.last;
            self.bytes.clone_from(&image.payload);
        }
    }
}

impl Header<'_> {
    fn renew(
        &mut self,
        line: &[u8],
        now: u64,
        policy: &mut Preview,
    ) -> Option<(u8, Option<usize>, u8)> {
        let (request, nonce) = std::str::from_utf8(line).ok()?.rsplit_once(' ')?;
        let (request, photos) = match request.rsplit_once(" photos=") {
            Some((base, value))
                if value.len() <= 2 && value.bytes().all(|c| c.is_ascii_digit()) =>
            {
                (base, Some(value.parse::<u8>().ok()?))
            }
            Some(_) => return None,
            None => (request, None),
        };
        let (request, quality) = match request.rsplit_once(" adaptive=") {
            Some((base, q @ ("0" | "1" | "2"))) => (base, Some(q.parse::<u8>().ok()?)),
            Some(_) => return None,
            None => (request, None),
        };
        let (request, video) = match request.rsplit_once(" avc=") {
            Some((base, slot)) if self.h264 && slot.len() == 1 => {
                (base, Some(slot.parse::<usize>().ok()?))
            }
            Some(_) => return None,
            None => (request, None),
        };
        // The recording lease is separate from ordinary preview rates.
        // Validate the binding through the same policy and reject codec options.
        let interval = match request.strip_prefix(self.binding) {
            Some(" preview dataset15") => 60,
            Some(" preview dataset10") => 92,
            _ => 0,
        };
        let dataset =
            interval != 0 || request.strip_suffix(" preview dataset") == Some(self.binding);
        let demand;
        let request = if dataset {
            if video.is_some() || quality.is_some() || photos.is_some() {
                return None;
            }
            demand=format!("{} preview front_left:15,front_bottom:15,front_right:15,wrist_left:15,wrist_right:15",self.binding);
            demand.as_str()
        } else {
            request
        };
        let id = nonce.parse::<u64>().ok()?;
        if id == 0
            || !nonce.bytes().all(|b| b.is_ascii_digit())
            || (self.received_ms != 0 && id <= self.nonce)
            || !policy.request(now, request.as_bytes())
            || !policy.set_video(video)
            || (photos.is_some() && quality.is_none())
            || !policy.set_photos(photos)
        {
            return None;
        }
        if !dataset {
            self.last_dataset = [0; 5];
        }
        self.interval = interval;
        self.dataset = dataset;
        self.negotiated = quality.is_some();
        for (i, (cache, rate)) in self.originals.iter_mut().zip(policy.rates()).enumerate() {
            // A still request must also repair an evicted repeat reference.
            if photos.is_some_and(|bits| bits & (1 << i) != 0) {
                cache.last = 0;
            }
            if !self.negotiated || rate == 0 {
                *cache = Original::default();
            }
        }
        let level = policy.quality(quality.unwrap_or(0));
        self.nonce = id;
        self.received_ms = now;
        self.frames.clear();
        Some((
            if request.ends_with(" preview -") {
                IDLE
            } else {
                LIVE
            },
            video,
            if self.negotiated { level } else { 0 },
        ))
    }

    fn select(
        &mut self,
        preview: &mut Preview,
        clock: &Clock,
        batch: &Batch,
        start: Instant,
        mut encoder: Option<&mut h264::Encoder>,
    ) -> u64 {
        let now = clock.now();
        self.frames.clear();
        // Never pass raw storage to the JPEG downscaler or the socket.
        // An inactive encoder or a superseded selection drops this sample.
        let raw = batch.raw.as_ref().filter(|r| {
            encoder.as_ref().and_then(|e| e.direct) == Some(r.frame.0)
                && r.at >= start
                && r.at.elapsed() < Duration::from_millis(500)
        });
        let live = batch
            .jpeg
            .iter()
            .take(5)
            .filter_map(|(frame, at)| {
                if raw.is_some_and(|r| r.frame.0 == frame.0) {
                    return None;
                }
                let age = now.checked_sub(clock.ms(*at))?;
                (*at >= start && age < 500 && (4..=1_048_576).contains(&frame.1.len()))
                    .then_some((frame, age))
            })
            .chain(raw.map(|r| (&r.frame, now.saturating_sub(clock.ms(r.at)))));
        if self.dataset {
            // Share original MJPEG allocations with the vectored socket write.
            // No resizer, inter-frame references or preview budget on this path.
            let last = &mut self.last_dataset;
            let interval = self.interval;
            self.frames.extend(
                live.filter(|((name, _), _)| raw.is_none_or(|r| r.frame.0 != *name))
                    .filter(|((name, _), age)| {
                        if interval == 0 {
                            return true;
                        }
                        let Some(i) = NAMES.iter().position(|v| v == name) else {
                            return false;
                        };
                        let stamp = now.saturating_sub(*age);
                        if last[i] != 0 && stamp.saturating_sub(last[i]) < interval {
                            return false;
                        }
                        last[i] = stamp;
                        true
                    })
                    .map(|((name, jpeg), age)| Image {
                        name,
                        bytes: jpeg.len(),
                        captured_ms: now - age,
                        preview: false,
                        previous_ms: None,
                        repeat_ms: None,
                        payload: jpeg.clone(),
                    }),
            );
            return now;
        }
        let repeated =
            |i: usize, frame: &Frame| self.negotiated && self.originals[i].bytes == *frame.1;
        preview.choose(
            now,
            true,
            live,
            repeated,
            |(name, jpeg), age, small, video| {
                let image = Image {
                    name,
                    bytes: jpeg.len(),
                    captured_ms: now - age,
                    preview: small,
                    previous_ms: None,
                    repeat_ms: None,
                    payload: jpeg,
                };
                if let Some(capture) = raw.filter(|r| r.frame.0 == name) {
                    // Busy raw jobs are dropped, never passed through as JPEG.
                    if let Some(worker) = encoder.as_mut() {
                        let _ = worker.submit_source(image, video, capture.mapped.clone());
                    }
                } else if let Some(worker) =
                    encoder.as_mut().filter(|e| video && e.direct.is_none())
                {
                    if let Err(image) = worker.submit(image, true) {
                        self.frames.push(image);
                    }
                } else {
                    self.frames.push(image);
                }
            },
        );
        // The metadata order is also the vectored body order. Preserve
        // sibling order on ties and never copy payloads to sort them.
        if self.frames.len() > 1 {
            let rates = preview.rates();
            self.frames.sort_by_key(|f| {
                let i = NAMES
                    .iter()
                    .position(|&n| n == f.name)
                    .expect("scheduled camera");
                std::cmp::Reverse(rates[i])
            });
        }
        now
    }

    async fn send(
        &mut self,
        socket: &TcpStream,
        clock: &Clock,
        header: &mut Vec<u8>,
    ) -> io::Result<usize> {
        if self.negotiated {
            for image in &mut self.frames {
                if let Some(i) = NAMES.iter().position(|&name| name == image.name) {
                    self.originals[i].compare(image);
                }
            }
        }
        self.sent_ms = clock.now();
        header.clear();
        header.extend_from_slice(&[0; 4]);
        serde_json::to_writer(&mut *header, &self)?;
        let size = header.len() - 4;
        if size > 4096 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        header[..4].copy_from_slice(&(size as u32).to_be_bytes());
        // A short write advances the slices, never copies the camera bytes.
        let mut slices = [IoSlice::new(&[]); 6];
        slices[0] = IoSlice::new(header);
        for (slot, meta) in slices[1..].iter_mut().zip(&self.frames) {
            *slot = IoSlice::new(&meta.payload[..meta.bytes]);
        }
        let mut pending = &mut slices[..self.frames.len() + 1];
        let mut total = 0;
        timeout(WRITE_LIMIT, async {
            while !pending.is_empty() {
                socket.writable().await?;
                match socket.try_write_vectored(pending) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => {
                        total += n;
                        IoSlice::advance_slices(&mut pending, n);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(e) => return Err(e),
                }
            }
            Ok(total)
        })
        .await?
    }
}

// Starting and reaping FFmpeg must never block renewals or another camera.
// Keep at most one pending process. Results from superseded requests are
// discarded and a failed raw backend can retry with the MJPEG input path.
type Launch = tokio::task::JoinHandle<Option<h264::Encoder>>;
struct Switch {
    target: Option<(usize, u8)>,
    pending: Option<((usize, u8), Launch)>,
    next_start: Instant,
    failures: u8,
    raw_failed: bool,
}

fn retire(encoder: Option<h264::Encoder>) {
    if let Some(old) = encoder {
        tokio::task::spawn_blocking(move || drop(old));
    }
}

impl Switch {
    fn new() -> Self {
        Self {
            target: None,
            pending: None,
            next_start: Instant::now(),
            failures: 0,
            raw_failed: false,
        }
    }
    fn failed(&mut self, now: Instant) {
        let delay = 1u64 << self.failures.min(4);
        self.failures = self.failures.saturating_add(1);
        self.next_start = now + Duration::from_secs(delay);
    }
    fn request(
        &mut self,
        slot: Option<usize>,
        level: u8,
        backend: Option<&'static str>,
        direct_index: Option<usize>,
        encoder: &mut Option<h264::Encoder>,
        now: Instant,
    ) {
        if self.target.map(|(i, _)| i) != slot {
            retire(encoder.take());
        }
        self.target = slot.map(|i| (i, level));
        let (Some(target), Some(codec)) = (self.target, backend) else {
            return;
        };
        if self.pending.is_some()
            || now < self.next_start
            || encoder.as_ref().is_some_and(|e| e.level == level)
        {
            return;
        }
        self.next_start = now + Duration::from_secs(3);
        let direct = slot
            .filter(|i| !self.raw_failed && Some(*i) == direct_index)
            .map(|i| NAMES[i]);
        self.pending = Some((
            target,
            tokio::task::spawn_blocking(move || h264::Encoder::start(codec, direct, level)),
        ));
    }

    async fn ready(&mut self) -> Option<(usize, h264::Encoder)> {
        let (target, launch) = self.pending.as_mut().unwrap();
        let target = *target;
        let result = launch.await.ok().flatten();
        self.pending = None;
        if self.target != Some(target) {
            retire(result);
            return None;
        }
        if let Some(encoder) = result {
            Some((target.0, encoder))
        } else {
            self.failed(Instant::now());
            None
        }
    }
}

async fn serve(
    mut socket: TcpStream,
    binding: &str,
    clock: &Clock,
    active: &Demand,
    batches: &mut watch::Receiver<Batch>,
    source: Option<&CameraEvents>,
) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let mut preview = Preview::for_stream(binding.to_owned());
    let backend = h264::configured();
    let direct_index = std::env::var("SOURCCEY_H264_RAW_CAMERA")
        .ok()
        .and_then(|name| NAMES.iter().position(|&v| v == name));
    let mut encoder: Option<h264::Encoder> = None;
    let mut switch = Switch::new();
    let mut resizes = resize::Resizes::default();
    let mut header = Header {
        h264: backend.is_some(),
        adaptive: true,
        on_demand: true,
        negotiated: false,
        dataset: false,
        dataset_v1: true,
        dataset_pacing: true,
        interval: 0,
        last_dataset: [0; 5],
        originals: Default::default(),
        binding,
        nonce: 0,
        received_ms: 0,
        sent_ms: 0,
        frames: Vec::with_capacity(5),
    };
    let mut metadata = Vec::with_capacity(1024);
    let mut batch = Batch::default();
    let mut line = [0; 448];
    let mut used = 0;
    let mut expires = Instant::now() + LEASE;
    let mut live_since = None;
    loop {
        tokio::select! {
            biased;
            _ = sleep_until(expires.into()) => return Ok(()),
            read = socket.read(&mut line[used..]) => {
                let n = read?;
                if n == 0 { return Ok(()) }
                used += n;
                while let Some(end) = line[..used].iter().position(|b| *b == b'\n') {
                    let received = Instant::now();
                    if received >= expires { return Ok(()) }
                    let Some((mode, slot, level)) = header.renew(&line[..end], clock.ms(received), &mut preview)
                        else { return Ok(()) };
                    expires = received + LEASE;
                    header.send(&socket,clock,&mut metadata).await?;
                    switch.request(slot,level,backend,direct_index,&mut encoder,received);
                    if encoder.is_none() {
                        preview.set_video(None);
                    }
                    if mode == IDLE {
                        live_since = None;
                        preview = Preview::for_stream(binding.to_owned());
                    } else if live_since.is_none() {
                        // Never resume buffered images from an earlier lease.
                        batches.borrow_and_update();
                        live_since = Some(received);
                    }
                    resizes.reconcile(&preview);
                    let raw = encoder.as_ref().and_then(|e| e.direct).and(direct_index);
                    active.raw.store(raw.map_or(0,|i|i as u8 + 1),Ordering::Release);
                    if let Some(source)=source {
                        if mode == LIVE {
                            source.subscribe(preview.rates(),raw.map(|i| NAMES[i]));
                        } else {
                            source.clear();
                        }
                    }
                    active.mode.store(mode,Ordering::Release);
                    line.copy_within(end+1..used,0);
                    used -= end+1;
                }
                if used == line.len() { return Ok(()) }
            },
            launched = switch.ready(), if switch.pending.is_some() => {
                if let Some((index,next))=launched {
                    let raw=next.direct;
                    retire(encoder.replace(next));
                    preview.set_video(Some(index));
                    resizes.reconcile(&preview);
                    active.raw.store(raw.map_or(0,|_| index as u8+1),Ordering::Release);
                    if let Some(source)=source {source.subscribe(preview.rates(),raw);}
                }
            }
            image = async { encoder.as_mut().unwrap().next().await }, if encoder.is_some() => {
                let Some(image) = image else {
                    // A failed or late sidecar never breaks the JPEG stream.
                    switch.raw_failed |= encoder.as_ref().is_some_and(|e|e.direct.is_some());
                    switch.failed(Instant::now());
                    active.raw.store(0, Ordering::Release);
                    retire(encoder.take());
                    preview.set_video(None);
                    if let Some(source)=source { source.subscribe(preview.rates(),None); }
                    continue;
                };
                let now = clock.now();
                if header.dataset || now.saturating_sub(image.captured_ms) >= 500 { continue; }
                if image.previous_ms.is_some() {switch.failures=0;}
                header.frames.clear();
                header.frames.push(image);
                let bytes = header.send(&socket,clock,&mut metadata).await?;
                for f in &header.frames { if !f.preview {preview.photo_sent(f.name);} }
                preview.record(now, bytes, clock.now().saturating_sub(now) < 33);
                header.frames.clear();
            }
            resized = resizes.next(&preview), if resizes.busy() => {
                let Some(image) = resized? else {continue};
                let now = clock.now();
                if header.dataset || live_since.is_none() || now.saturating_sub(image.captured_ms) >= 500 { continue; }
                header.frames.clear();
                header.frames.push(image);
                let bytes = header.send(&socket,clock,&mut metadata).await?;
                preview.record(now, bytes, clock.now().saturating_sub(now) < 33);
                header.frames.clear();
            }
            changed = async {
                if let Some(source)=source {
                    // Dropping the service closes the manual sender even when the
                    // socket is idle. Do not keep a viewer alive past shutdown.
                    tokio::select! {
                        biased;
                        changed = batches.changed() => changed.is_ok(),
                        _ = source.changed() => true,
                    }
                } else {batches.changed().await.is_ok()}
            } => {
                if !changed { return Ok(()) }
                let Some(start) = live_since else { continue };
                // Never hold a watch guard during encoding or socket I/O.
                if let Some(source)=source {
                    batch.raw = source.latest(&mut batch.jpeg);
                } else {
                    let latest = batches.borrow_and_update();
                    batch.jpeg.clone_from(&latest.jpeg);
                    batch.raw.clone_from(&latest.raw);
                }
                if batch.jpeg.is_empty() && batch.raw.is_none() { continue; }
                let now = header.select(&mut preview, clock, &batch, start, encoder.as_mut());
                batch.jpeg.clear();
                batch.raw = None;
                if !header.dataset {resizes.submit(&preview, &mut header);}
                if header.frames.is_empty() { continue }
                let bytes = header.send(&socket,clock,&mut metadata).await?;
                for f in &header.frames { if !f.preview {preview.photo_sent(f.name);} }
                preview.record(now, bytes, clock.now().saturating_sub(now) < 33);
                header.frames.clear();
            }
        }
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::*;
    #[test]
    fn dataset_lease_preserves_all_originals_and_validates_binding() {
        let mut policy = Preview::for_stream("robot:boot:v1".into());
        let mut header = Header {
            binding: "robot:boot:v1",
            nonce: 0,
            received_ms: 0,
            sent_ms: 0,
            h264: false,
            adaptive: true,
            on_demand: true,
            negotiated: false,
            dataset: false,
            dataset_v1: true,
            dataset_pacing: true,
            interval: 0,
            last_dataset: [0; 5],
            originals: Default::default(),
            frames: vec![],
        };
        assert!(header
            .renew(b"other:boot:v1 preview dataset 1", 1, &mut policy)
            .is_none());
        assert!(header
            .renew(
                b"robot:boot:v1 preview dataset adaptive=2 1",
                1,
                &mut policy
            )
            .is_none());
        assert!(header
            .renew(b"robot:boot:v1 preview dataset 1", 1, &mut policy)
            .is_some());
        assert!(header.dataset && !header.negotiated);
        let clock = Clock(Instant::now());
        let start = Instant::now();
        let jpeg = Arc::new(vec![255, 216, 255, 217]);
        for _ in 0..30 {
            let batch = Batch {
                jpeg: NAMES
                    .into_iter()
                    .map(|n| ((n, jpeg.clone()), Instant::now()))
                    .collect(),
                raw: None,
            };
            header.select(&mut policy, &clock, &batch, start, None);
            assert_eq!(header.frames.len(), 5);
            assert!(header
                .frames
                .iter()
                .all(|f| !f.preview && f.bytes == 4 && Arc::ptr_eq(&jpeg, &f.payload)));
        }
        assert!(header
            .renew(b"robot:boot:v1 preview - 2", 2, &mut policy)
            .is_some());
        assert!(!header.dataset);
        for (request, interval) in [
            ("robot:boot:v1 preview dataset15 3", 60),
            ("robot:boot:v1 preview dataset10 4", 92),
        ] {
            assert!(header.renew(request.as_bytes(), 4, &mut policy).is_some());
            assert_eq!(header.interval, interval);
            let batch = Batch {
                jpeg: vec![((NAMES[0], jpeg.clone()), Instant::now())],
                raw: None,
            };
            header.last_dataset = [0; 5];
            header.select(&mut policy, &clock, &batch, start, None);
            assert_eq!(header.frames.len(), 1);
            header.select(&mut policy, &clock, &batch, start, None);
            assert!(header.frames.is_empty());
        }
    }
    #[test]
    fn retries_back_off_and_are_bounded() {
        let mut switch = Switch::new();
        let now = Instant::now();
        for delay in [1, 2, 4, 8, 16, 16] {
            switch.failed(now);
            assert_eq!(
                switch.next_start.duration_since(now),
                Duration::from_secs(delay)
            );
        }
    }

    #[test]
    fn stationary_originals_refresh_and_never_substitute_video_or_small_previews() {
        let mut cache = Original::default();
        let data = Arc::new(vec![7; 24 * 1024]);
        let mut sent = 0;
        for i in 0..100 {
            let mut image = Image {
                name: "front_left",
                bytes: data.len(),
                captured_ms: 1000 + i * 100,
                preview: false,
                previous_ms: None,
                repeat_ms: None,
                payload: data.clone(),
            };
            cache.compare(&mut image);
            sent += image.bytes;
            if i % 10 == 0 {
                assert_eq!(image.bytes, data.len());
                assert!(image.repeat_ms.is_none());
            } else {
                assert_eq!(image.bytes, 0);
                assert_eq!(image.repeat_ms, Some(image.captured_ms - 100));
            }
            for previous_ms in [None, Some(0)] {
                let mut different = Image {
                    preview: true,
                    previous_ms,
                    repeat_ms: None,
                    captured_ms: image.captured_ms + 20,
                    bytes: data.len(),
                    ..image.clone()
                };
                cache.compare(&mut different);
                assert_eq!(different.bytes, data.len());
                assert!(different.repeat_ms.is_none());
            }
        }
        assert_eq!(sent, 10 * data.len());
        eprintln!(
            "100 static JPEG samples: {} -> {sent} payload bytes",
            100 * data.len()
        );
    }
}
