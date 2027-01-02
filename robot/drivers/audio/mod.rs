//! Local kiosk-only audio diagnostics. No network endpoint, capture on open,
//! saved audio, inherited microphone grants or caller-controlled device paths.
use serde_json::{json, Value};
use std::io;

/// Resolve the trusted speaker and microphone routes by enumerating procfs.
/// This never opens a PCM, tests sound or changes a local permission.
#[cfg(target_os = "linux")]
pub fn presence() -> io::Result<[bool; 2]> {
    let config: Value = serde_json::from_slice(&std::fs::read("/etc/sourccey-kiosk/events.json")?)?;
    Ok(linux::presence(&config))
}
#[cfg(not(target_os = "linux"))]
pub fn presence() -> io::Result<[bool; 2]> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(any(test, target_os = "linux"))]
mod tones;

pub struct Audio {
    session: String,
    #[cfg(target_os = "linux")]
    service: linux::Service,
}
impl Audio {
    #[cfg(target_os = "linux")]
    pub(crate) fn qa(&self, report: &mut dyn FnMut(Value) -> io::Result<()>) -> io::Result<()> {
        self.service.qa(report)
    }
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn qa(&self, _: &mut dyn FnMut(Value) -> io::Result<()>) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn start() -> io::Result<Self> {
        Self::open(false)
    }
    pub fn standalone() -> io::Result<Self> {
        Self::open(true)
    }
    #[cfg(target_os = "linux")]
    fn open(direct: bool) -> io::Result<Self> {
        use std::io::Read;
        let mut id = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut id)?;
        let session = format!("{:032x}", u128::from_le_bytes(id));
        let service = linux::Service::start(direct, &session)?;
        Ok(Self { session, service })
    }
    #[cfg(not(target_os = "linux"))]
    fn open(_: bool) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// For the private local status file only.
    pub fn status(&self) -> Value {
        #[cfg(target_os = "linux")]
        if self.service.closed() {
            return json!({"enabled":false});
        }
        json!({"native":true,"enabled":true,"session_id":self.session})
    }
}

#[cfg(any(test, target_os = "linux"))]
mod policy {
    use super::*;
    pub struct Permissions {
        pub playback: bool,
        pub microphone: bool,
        pub speaker_allowed: bool,
        pub mic_allowed: bool,
    }
    impl Permissions {
        pub fn read(config: &Value) -> Self {
            Self {
                // Allow local diagnostics by default, without opening either PCM.
                playback: config["playback_allowed"] == true,
                microphone: config["microphone_allowed"] == true,
                speaker_allowed: config["playback_allowed"] == true,
                mic_allowed: config["microphone_allowed"] == true,
            }
        }
        pub fn switch(&mut self, req: &Value) -> Result<(), &'static str> {
            let on = req["enabled"].as_bool().ok_or("Expected audio switch")?;
            match req["direction"].as_str() {
                Some("playback") if !on || self.speaker_allowed => self.playback = on,
                Some("microphone") if !on || self.mic_allowed => self.microphone = on,
                _ => return Err("Audio direction blocked by host policy"),
            }
            Ok(())
        }
        pub fn test(&self, req: &Value) -> Result<bool, &'static str> {
            if !self.playback {
                return Err("Enable speaker for the test");
            }
            match req["direction"].as_str() {
                Some("microphone") if self.microphone => Ok(true),
                Some("playback") => Ok(false),
                _ => Err("Audio test disabled"),
            }
        }
    }
    pub fn level(pcm: &[u8]) -> i32 {
        let (samples, _) = pcm.as_chunks::<2>();
        let mean = samples
            .iter()
            .map(|b| (i16::from_le_bytes(*b) as f64 / 32768.).powi(2))
            .sum::<f64>()
            / samples.len().max(1) as f64;
        (10. * mean.log10()).round().clamp(-100., 0.) as i32
    }
    // Only canonical playback/capture PCMs from the trusted profile.
    pub fn matches(route: &str, card: &str, device: u32, total: usize) -> bool {
        if card.is_empty() || !card.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        (route == "default" && total == 1) || route == format!("plughw:CARD={card},DEV={device}")
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{policy::Permissions, *};
    use std::{
        fs,
        io::{Read, Write},
        os::fd::AsRawFd,
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
        process::{Command, Stdio},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        },
        thread,
        time::{Duration, Instant},
    };
    type Result<T> = std::result::Result<T, &'static str>;
    struct State {
        switches: Permissions,
        active: Option<Arc<AtomicBool>>,
        capturing: bool,
    }
    struct Shared {
        config: Value,
        session: String,
        quit: AtomicBool,
        state: Mutex<State>,
    }
    pub(super) struct Service {
        shared: Arc<Shared>,
        worker: Option<thread::JoinHandle<()>>,
        shutdown: Option<UnixStream>,
        path: &'static str,
    }
    // A closed peer wakes the listener even if shutdown races with poll.
    // No periodic wakeups, and no synthetic request on the control socket.
    fn wait_for_request(listener: &impl AsRawFd, shutdown: &UnixStream) -> bool {
        let watch = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [watch(listener.as_raw_fd()), watch(shutdown.as_raw_fd())];
        loop {
            // SAFETY: both descriptors remain live throughout poll.
            let result = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if result >= 0 {
                return fds[1].revents == 0 && fds[0].revents & libc::POLLIN != 0;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
    }

    #[test]
    fn listener_wakes_for_audio_and_prioritizes_shutdown() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (stop, signal) = UnixStream::pair().unwrap();
        b.write_all(b"status").unwrap();
        assert!(wait_for_request(&a, &signal));
        drop(stop);
        assert!(!wait_for_request(&a, &signal));
    }

    impl Service {
        pub fn start(direct: bool, id: &str) -> io::Result<Self> {
            let config: Value =
                serde_json::from_slice(&fs::read("/etc/sourccey-kiosk/events.json")?)?;
            if config["enabled"] != true {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let path = if direct {
                "/run/sourccey-host/audio-control"
            } else {
                "/run/sourccey-host/native-audio"
            };
            // Same exclusive hardware lock as the supervisor. Never unlink an
            // active socket or take over the Python adapter's listener.
            if let Err(e) = UnixStream::connect(path) {
                if e.kind() == io::ErrorKind::ConnectionRefused {
                    fs::remove_file(path)?;
                }
            }
            let (shutdown, signal) = UnixStream::pair()?;
            let server = UnixListener::bind(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            server.set_nonblocking(true)?;
            let shared = Arc::new(Shared {
                session: id.to_owned(),
                quit: AtomicBool::new(false),
                state: Mutex::new(State {
                    switches: Permissions::read(&config),
                    active: None,
                    capturing: false,
                }),
                config,
            });
            let s = shared.clone();
            let worker = thread::Builder::new().name("audio".into()).spawn(move || {
                let mut jobs: Vec<thread::JoinHandle<()>> = Vec::new();
                while !s.quit.load(Ordering::Relaxed) {
                    jobs.retain(|j| !j.is_finished());
                    match server.accept() {
                        Ok((conn, _)) if jobs.len() < 4 => {
                            let s = s.clone();
                            jobs.push(thread::spawn(move || {
                                let _ = s.serve(conn);
                            }));
                        }
                        Ok(_) => (),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            if !wait_for_request(&server, &signal) {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                s.quit.store(true, Ordering::Relaxed);
                for j in jobs {
                    let _ = j.join();
                }
            })?;
            Ok(Self {
                shared,
                worker: Some(worker),
                shutdown: Some(shutdown),
                path,
            })
        }
        pub(super) fn qa(&self, report: &mut dyn FnMut(Value) -> io::Result<()>) -> io::Result<()> {
            let shared = &self.shared;
            let speaker = shared
                .route(false)
                .ok_or_else(|| io::Error::other("Speaker unavailable"))?;
            let mic = shared
                .route(true)
                .ok_or_else(|| io::Error::other("Microphone unavailable"))?;
            report(
                json!({"stage":"Listening for speaker tones","detail":"3 seconds. No audio saved."}),
            )?;
            let cancel = Arc::new(AtomicBool::new(false));
            {
                let mut state = shared.state.lock().unwrap();
                if state.active.is_some() {
                    return Err(io::Error::other("Audio busy"));
                }
                state
                    .switches
                    .test(&json!({"direction":"microphone"}))
                    .map_err(|_| {
                        io::Error::other("Enable speaker and microphone in Settings > Audio")
                    })?;
                state.active = Some(cancel.clone());
                state.capturing = true;
            }
            // Use the existing ALSA owner and cancellation flag. Never send
            // captured PCM to the speaker, kiosk, logs or filesystem.
            let result = thread::scope(|scope| -> io::Result<()> {
                let capture = scope.spawn(|| shared.alsa(&mic, None, &cancel));
                let start = Instant::now();
                let mut playback = None;
                while !capture.is_finished()
                    || playback.as_ref().is_some_and(
                        |p: &thread::ScopedJoinHandle<'_, Result<Vec<u8>>>| !p.is_finished(),
                    )
                {
                    if let Err(e) = report(Value::Null) {
                        cancel.store(true, Ordering::Relaxed);
                        return Err(e);
                    }
                    if playback.is_none()
                        && start.elapsed() >= Duration::from_millis(500)
                        && !capture.is_finished()
                    {
                        playback = Some(
                            scope.spawn(|| shared.alsa(&speaker, Some(tones::signal()), &cancel)),
                        );
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                let pcm = capture
                    .join()
                    .map_err(|_| io::Error::other("Microphone worker failed"))?
                    .map_err(io::Error::other)?;
                playback
                    .ok_or_else(|| io::Error::other("Microphone stopped early"))?
                    .join()
                    .map_err(|_| io::Error::other("Speaker worker failed"))?
                    .map_err(io::Error::other)?;
                if pcm.len() != 96000 {
                    return Err(io::Error::other("Incomplete microphone sample"));
                }
                let tones = tones::detect(&pcm);
                let level = policy::level(&pcm);
                eprintln!("Maintenance qa audio input={level}dBFS 800/1200Hz baseline_rms={:?} peak_rms={:?} hits={:?} matched={}",
                    tones.baseline, tones.peak, tones.hits, tones.matched);
                if !tones.matched {
                    let reason = match tones.hits {
                        _ if level <= -70 => "Microphone input too quiet. Check the microphone.",
                        [0, 0] => "No test tones heard. Check the speaker and microphone.",
                        _ => "Incomplete tone sequence. Retry audio in a quieter area.",
                    };
                    return Err(io::Error::other(reason));
                }
                Ok(())
            });
            let mut state = shared.state.lock().unwrap();
            state.active = None;
            state.capturing = false;
            result
        }

        pub fn closed(&self) -> bool {
            self.shared.quit.load(Ordering::Relaxed)
        }
    }
    impl Drop for Service {
        fn drop(&mut self) {
            self.shared.quit.store(true, Ordering::Relaxed);
            drop(self.shutdown.take());
            if let Some(j) = self.worker.take() {
                let _ = j.join();
            }
            let _ = fs::remove_file(self.path);
        }
    }
    impl Shared {
        fn serve(&self, mut conn: UnixStream) -> io::Result<()> {
            conn.set_write_timeout(Some(Duration::from_millis(300)))?;
            let deadline = Instant::now() + Duration::from_millis(300);
            let mut buf = [0u8; 4096];
            let mut used = 0;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() || used == buf.len() {
                    return Ok(());
                }
                conn.set_read_timeout(Some(remaining))?;
                let bytes = conn.read(&mut buf[used..])?;
                if bytes == 0 {
                    return Ok(());
                }
                used += bytes;
                if buf[used - 1] == b'\n' {
                    break;
                }
            }
            let req: Value = serde_json::from_slice(&buf[..used])?;
            let reply = match self.handle(&req) {
                Ok(v) => json!({"data":v}),
                Err(e) => json!({"error":e}),
            };
            writeln!(conn, "{reply}")
        }
        fn route(&self, mic: bool) -> Option<String> {
            route(&self.config, mic)
        }
    }
    pub(super) fn presence(config: &Value) -> [bool; 2] {
        let Ok(pcms) = fs::read_to_string("/proc/asound/pcm") else {
            return [false; 2];
        };
        [false, true].map(|mic| resolve(config, mic, &pcms).is_some())
    }
    fn route(config: &Value, mic: bool) -> Option<String> {
        resolve(config, mic, &fs::read_to_string("/proc/asound/pcm").ok()?)
    }
    fn resolve(config: &Value, mic: bool, pcms: &str) -> Option<String> {
        let (devices, id, kind) = if mic {
            ("microphone_devices", "microphone", "capture")
        } else {
            ("speaker_devices", "speaker", "playback")
        };
        let route = config[devices][id].as_str()?;
        let entries = pcms.lines().filter(|line| line.contains(kind));
        let total = entries.clone().count();
        for line in entries {
            let (n, d) = line.split(':').next()?.split_once('-')?;
            let index = n.parse::<u32>().ok()?;
            let device = d.parse::<u32>().ok()?;
            let card = fs::read_to_string(format!("/proc/asound/card{index}/id")).ok()?;
            if policy::matches(route, card.trim(), device, total) {
                return Some(format!("plughw:CARD={},DEV={device}", card.trim()));
            }
        }
        None
    }
    impl Shared {
        fn handle(&self, req: &Value) -> Result<Value> {
            let op = req["op"].as_str().ok_or("Missing operation")?;
            if op != "audioStatus" && req["session_id"] != self.session {
                return Err("Audio session changed");
            }
            let mut s = self.state.lock().unwrap();
            if self.quit.load(Ordering::Relaxed) {
                return Err("Audio shutting down");
            }
            match op {
                "audioStatus" => (),
                "audioDirection" => {
                    s.switches.switch(req)?;
                    if req["enabled"] == false {
                        if let Some(cancel) = &s.active {
                            cancel.store(true, Ordering::Relaxed)
                        }
                    }
                }
                "audioTest" => {
                    if s.active.is_some() {
                        return Err("Audio busy");
                    }
                    let mic = s.switches.test(req)?;
                    let cancel = Arc::new(AtomicBool::new(false));
                    s.active = Some(cancel.clone());
                    s.capturing = mic;
                    drop(s);
                    let result = self.test(mic, &cancel);
                    let mut state = self.state.lock().unwrap();
                    state.active = None;
                    state.capturing = false;
                    return result;
                }
                _ => return Err("Unsupported native audio operation"),
            }
            let p = &s.switches;
            let [speaker, microphone] = presence(&self.config);
            let tools = std::path::Path::new("/usr/bin/aplay").is_file()
                && (!p.mic_allowed || std::path::Path::new("/usr/bin/arecord").is_file());
            Ok(
                json!({"session_id":self.session,"microphone_enabled":p.microphone,"playback_enabled":p.playback,
                "microphone_allowed":p.mic_allowed,"playback_allowed":p.speaker_allowed,"speaker_connected":speaker,
                "microphone_connected":microphone,"executor_available":tools,"execution_fenced":false,
                "volume_supported":false,"capturing":s.capturing,"playing":s.active.is_some()&&!s.capturing,
                "capabilities":{"independent_switches":true,"continuous_listening":false}}),
            )
        }
        fn test(&self, mic: bool, cancel: &AtomicBool) -> Result<Value> {
            let speaker = self
                .route(false)
                .ok_or("Speaker unavailable or ambiguous")?;
            let pcm = if mic {
                let device = self
                    .route(true)
                    .ok_or("Microphone unavailable or ambiguous")?;
                let pcm = self.alsa(&device, None, cancel)?;
                if pcm.len() != 96000 {
                    return Err("Incomplete microphone sample");
                }
                self.state.lock().unwrap().capturing = false;
                pcm
            } else {
                // 250 ms at low amplitude.
                (0..4000)
                    .flat_map(|i| {
                        ((f64::sin(i as f64 * std::f64::consts::TAU * 440. / 16000.) * 1500.)
                            as i16)
                            .to_le_bytes()
                    })
                    .collect()
            };
            let level = policy::level(&pcm);
            self.alsa(&speaker, Some(pcm), cancel)?;
            Ok(if mic {
                json!({"level":level})
            } else {
                json!({"played":true})
            })
        }
        fn alsa(&self, route: &str, pcm: Option<Vec<u8>>, cancel: &AtomicBool) -> Result<Vec<u8>> {
            let cancelled = || self.quit.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed);
            if cancelled() {
                return Err("Audio test cancelled");
            }
            let parent = std::process::id();
            let recording = pcm.is_none();
            let mut cmd = Command::new(if recording {
                "/usr/bin/arecord"
            } else {
                "/usr/bin/aplay"
            });
            cmd.args([
                "-q", "-D", route, "-t", "raw", "-r", "16000", "-c", "1", "-f", "S16_LE",
            ]);
            if recording {
                cmd.args(["-d", "3"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped());
            } else {
                cmd.stdin(Stdio::piped()).stdout(Stdio::null());
            }
            // Do not leave a recorder behind on host failure.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != parent {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    Ok(())
                });
            }
            let mut child = cmd.spawn().map_err(|_| "ALSA utilities unavailable")?;
            let out = child.stdout.take();
            let input = child.stdin.take();
            let pipe = thread::spawn(move || -> io::Result<Vec<u8>> {
                let mut data = Vec::new();
                if let Some(source) = out {
                    source.take(96001).read_to_end(&mut data)?;
                }
                if let (Some(mut sink), Some(bytes)) = (input, pcm) {
                    sink.write_all(&bytes)?;
                }
                Ok(data)
            });
            let start = Instant::now();
            let ok = loop {
                if cancelled() || start.elapsed() > Duration::from_secs(4) {
                    break false;
                }
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Err(_) => break false,
                    Ok(None) => thread::sleep(Duration::from_millis(10)),
                }
            };
            if !ok {
                let _ = child.kill();
                let _ = child.wait();
            }
            let data = pipe
                .join()
                .ok()
                .and_then(|v| v.ok())
                .filter(|_| ok && !cancelled())
                .ok_or("Audio test interrupted")?;
            Ok(data)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{policy::*, *};
    #[test]
    fn defaults_respect_direction_policy() {
        let mut p = Permissions::read(&json!({"microphone_allowed":false,"playback_allowed":true}));
        let mut mic = json!({"direction":"microphone","enabled":true});
        assert!(p.switch(&mic).is_err());
        assert!(p.test(&mic).is_err());
        mic["direction"] = json!("playback");
        assert_eq!(p.test(&mic), Ok(false));
        p.switch(&json!({"direction":"playback","enabled":false}))
            .unwrap();
        assert!(p.test(&mic).is_err());
        p.switch(&mic).unwrap();
        assert_eq!(p.test(&mic), Ok(false));
        mic["direction"] = json!("microphone");
        assert!(p.test(&mic).is_err());
    }
    #[test]
    fn local_qa_starts_ready_only_when_both_directions_allowed() {
        let req = json!({"direction":"microphone"});
        let mut p = Permissions::read(&json!({"microphone_allowed":true,"playback_allowed":true}));
        assert_eq!(p.test(&req), Ok(true));
        p.switch(&json!({"direction":"microphone","enabled":false}))
            .unwrap();
        assert!(p.test(&req).is_err());
        assert!(p.playback);
        let blocked = Permissions::read(&json!({}));
        assert!(!blocked.microphone && !blocked.playback);
    }
    #[test]
    fn default_route_requires_unambiguous_device() {
        assert!(!matches("default", "Card_1", 0, 2));
        assert!(matches("plughw:CARD=Card_1,DEV=0", "Card_1", 0, 2));
        assert!(!matches("plughw:CARD=Card_1,DEV=0", "Card_2", 0, 2));
        assert_eq!(level(&[0; 16]), -100);
        assert_eq!(level(&[0, 128]), 0);
    }
}
