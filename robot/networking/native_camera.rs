//! Optional, single-viewer LAN camera transport. No actuator or camera driver
//! handles cross into this worker. A slow socket can hold one batch in flight
//! while the publisher continually replaces the one most recent observation.
mod h264;
use super::preview::Preview;
use crate::drivers::cameras::Frame;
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

type Batch = Vec<(Frame, Instant)>;
const CLOSED: u8 = 0;
const IDLE: u8 = 1;
const LIVE: u8 = 2;
const LEASE: Duration = Duration::from_secs(2);
const WRITE_LIMIT: Duration = Duration::from_millis(200);

pub struct NativeCamera {
    address: SocketAddr,
    active: Arc<AtomicU8>,
    latest: watch::Sender<Batch>,
}

impl NativeCamera {
    /// Only called when LAN observations are enabled. Port conflicts and
    /// runtime startup failures leave ordinary protocol 3 available.
    pub fn bind(address: SocketAddr, profile: &Value) -> io::Result<Self> {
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
        let active = Arc::new(AtomicU8::new(CLOSED));
        let ready = active.clone();
        let (latest, mut batches) = watch::channel(Vec::new());
        thread::Builder::new()
            .name("native-camera".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let clock = Clock(Instant::now());
                    loop {
                        tokio::select! {
                            accepted = listener.accept() => {
                                let Ok((socket, _)) = accepted else { break };
                                let _ = serve(socket, &binding, &clock, &ready, &mut batches).await;
                                ready.store(CLOSED, Ordering::Release);
                            }
                            changed = batches.changed() => if changed.is_err() { break },
                        }
                    }
                })
            })?;
        Ok(Self {
            address,
            active,
            latest,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn available(&self) -> bool {
        !self.latest.is_closed()
    }

    pub fn active(&self) -> bool {
        self.available() && self.active.load(Ordering::Acquire) != CLOSED
    }

    pub fn idle(&self) -> bool {
        self.available() && self.active.load(Ordering::Acquire) == IDLE
    }

    /// Only call for a writable LAN observation, after publishing any
    /// unmodified relay packet. A true return diverts just the JPEGs.
    pub fn route(&self, frames: &[(Frame, Instant)], data: &mut Value) -> bool {
        if !self.available() {
            return false;
        }
        data["capabilities"]["native_camera_v1"] = json!(true);
        let routed = self.publish(frames);
        if routed {
            data["native_camera_active"] = json!(true);
        }
        routed
    }

    pub fn publish(&self, frames: &[(Frame, Instant)]) -> bool {
        let mode = self.active.load(Ordering::Acquire);
        if mode == LIVE {
            // Reuse the single pending vector. The receiver holds only a
            // brief guard to clone the Arc handles, never through a write.
            self.latest.send_modify(|pending| {
                pending.clear();
                pending.extend_from_slice(frames);
            });
        } else if !self.latest.borrow().is_empty() {
            self.latest.send_modify(Vec::clear);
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
    #[serde(skip)]
    jpeg: Arc<Vec<u8>>,
}

impl Header<'_> {
    fn renew(
        &mut self,
        line: &[u8],
        now: u64,
        policy: &mut Preview,
    ) -> Option<(u8, Option<usize>)> {
        let (request, nonce) = std::str::from_utf8(line).ok()?.rsplit_once(' ')?;
        let (request, video) = match request.rsplit_once(" avc=") {
            Some((base, slot)) if self.h264 && slot.len() == 1 => {
                (base, Some(slot.parse::<usize>().ok()?))
            }
            Some(_) => return None,
            None => (request, None),
        };
        let id = nonce.parse::<u64>().ok()?;
        if id == 0
            || !nonce.bytes().all(|b| b.is_ascii_digit())
            || (self.received_ms != 0 && id <= self.nonce)
            || !policy.request(now, request.as_bytes())
            || !policy.set_video(video)
        {
            return None;
        }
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
        let live = batch.iter().take(5).filter_map(|(frame, at)| {
            let age = now.checked_sub(clock.ms(*at))?;
            (*at >= start && age < 500 && (4..=1_048_576).contains(&frame.1.len()))
                .then_some((frame, age))
        });
        preview.choose(now, true, live, |(name, jpeg), age, small, video| {
            let image = Image {
                name,
                bytes: jpeg.len(),
                captured_ms: now - age,
                preview: small,
                previous_ms: None,
                jpeg,
            };
            // Extra slots only. Preserve original JPEGs for snapshots.
            if !video || !encoder.as_mut().is_some_and(|e| e.submit(&image)) {
                self.frames.push(image);
            }
        });
        now
    }

    async fn send(
        &mut self,
        socket: &TcpStream,
        clock: &Clock,
        header: &mut Vec<u8>,
    ) -> io::Result<usize> {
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
            *slot = IoSlice::new(&meta.jpeg);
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

async fn serve(
    mut socket: TcpStream,
    binding: &str,
    clock: &Clock,
    active: &AtomicU8,
    batches: &mut watch::Receiver<Batch>,
) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let mut preview = Preview::for_stream(binding.to_owned());
    let backend = h264::configured();
    let mut encoder: Option<h264::Encoder> = None;
    let mut selected = None;
    let mut cooldown = Instant::now();
    let mut failed = false;
    let mut header = Header {
        h264: backend.is_some(),
        binding,
        nonce: 0,
        received_ms: 0,
        sent_ms: 0,
        frames: Vec::with_capacity(5),
    };
    let mut metadata = Vec::with_capacity(1024);
    let mut batch = Vec::with_capacity(5);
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
                    let Some((mode, slot)) = header.renew(&line[..end], clock.ms(received), &mut preview)
                        else { return Ok(()) };
                    expires = received + LEASE;
                    header.send(&socket,clock,&mut metadata).await?;
                    if selected != slot {
                        encoder = None;
                        selected = slot;
                    }
                    if slot.is_some() && !failed && encoder.is_none() && received >= cooldown {
                        cooldown = received + Duration::from_secs(3);
                        encoder = backend.and_then(h264::Encoder::start);
                        failed = encoder.is_none();
                    }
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
                    active.store(mode,Ordering::Release);
                    line.copy_within(end+1..used,0);
                    used -= end+1;
                }
                if used == line.len() { return Ok(()) }
            },
            image = async { encoder.as_mut().unwrap().next().await }, if encoder.is_some() => {
                let Some(image) = image else {
                    // A failed or late sidecar never breaks the JPEG stream.
                    failed = true;
                    encoder = None;
                    preview.set_video(None);
                    continue;
                };
                let now = clock.now();
                if now.saturating_sub(image.captured_ms) >= 500 { continue; }
                header.frames.clear();
                header.frames.push(image);
                let bytes = header.send(&socket,clock,&mut metadata).await?;
                preview.record(now, bytes, clock.now().saturating_sub(now) < 33);
                header.frames.clear();
            }
            changed = batches.changed() => {
                if changed.is_err() { return Ok(()) }
                let Some(start) = live_since else { continue };
                // Never hold a watch guard during encoding or socket I/O.
                batch.clone_from(&batches.borrow_and_update());
                let now = header.select(&mut preview, clock, &batch, start, encoder.as_mut());
                batch.clear();
                if header.frames.is_empty() { continue }
                let bytes = header.send(&socket,clock,&mut metadata).await?;
                preview.record(now, bytes, clock.now().saturating_sub(now) < 33);
                header.frames.clear();
            }
        }
    }
}
