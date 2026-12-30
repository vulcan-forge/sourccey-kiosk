//! Linux service entry points. Only the owning thread may dispatch movement.
use serde_json::{json, Value};
#[cfg(feature = "relay")]
use sourccey_host::relay::Relay;
use sourccey_host::{
    control::{hardware::Hardware, kiosk::Kiosk, Controller},
    drivers::{audio::Audio, cameras::Cameras},
    lan::Socket,
    networking::{decode_action, encode_observation, MAX_COMMAND_BYTES},
    safety::Source,
    telemetry::Sensors,
};
use std::{
    env,
    fs::{self, File},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::MetadataExt, net::UnixDatagram},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
static RUN: AtomicBool = AtomicBool::new(true);
extern "C" fn interrupt(_: i32) {
    RUN.store(false, Ordering::Relaxed)
}
fn wall() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn mono() -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC uses the same origin as the kiosk supervisor.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) },
        0
    );
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}
const LOCK: &str = "/run/sourccey-motion.lock";
const SAMPLE: &str = "/run/sourccey-host/sample";
enum Input {
    Kiosk(Kiosk),
    Supervisor(UnixDatagram),
}
struct Snapshot {
    state: [Option<f32>; 16],
    status: Value,
    at: u64,
}
type Sample = SyncSender<Value>;
fn writer() -> Sample {
    let (tx, rx) = sync_channel::<Value>(1);
    thread::spawn(move || {
        while let Ok(sample) = rx.recv() {
            let temp = "/run/sourccey-host/sample.native.tmp";
            let Ok(bytes) = serde_json::to_vec(&sample) else {
                continue;
            };
            if let Err(e) = fs::write(temp, bytes).and_then(|_| fs::rename(temp, SAMPLE)) {
                eprintln!("Status publish failed: {e}");
                RUN.store(false, Ordering::Relaxed);
                return;
            }
        }
    });
    tx
}
struct Service {
    input: Input,
    _lock: File,
    local: bool,
    supervised: bool,
    #[cfg(feature = "relay")]
    relay: Option<Relay>,
}
fn flag(key: &str) -> bool {
    env::var(key).as_deref() == Ok("1")
}
fn acquire(args: &[String], home: &Path) -> io::Result<Service> {
    let mut lock = File::open(LOCK)?;
    let standalone = args == ["--standalone"];
    let local = !standalone && args.get(1).is_some_and(|v| v == "local");
    let mut sock = None;
    if !standalone {
        if args.len() != 8
            || args[0] != "--mode"
            || !matches!(args[1].as_str(), "observe" | "local")
            || args[2] != "--control-fd"
            || args[4] != "--lock-fd"
            || args[6] != "--status-path"
            || args[7] != SAMPLE
        {
            return Err(io::Error::other("Use --standalone or the kiosk manager"));
        }
        let fd = |s: &str| {
            s.parse::<i32>()
                .ok()
                .filter(|f| *f >= 3 && *f != lock.as_raw_fd())
                .ok_or_else(|| io::Error::other("Invalid descriptor"))
        };
        let a = fd(&args[3])?;
        let b = fd(&args[5])?;
        if a == b {
            return Err(io::Error::other("Duplicate descriptors"));
        }
        let duplicate = |f| -> io::Result<i32> {
            let dup = unsafe { libc::fcntl(f, libc::F_DUPFD_CLOEXEC, 3) };
            if dup < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(dup)
        };
        // Only adopt known valid, newly duplicated file descriptors.
        let inherited = unsafe { File::from_raw_fd(duplicate(b)?) };
        if (inherited.metadata()?.dev(), inherited.metadata()?.ino())
            != (lock.metadata()?.dev(), lock.metadata()?.ino())
        {
            return Err(io::Error::other("Wrong hardware lock"));
        }
        let channel = unsafe { UnixDatagram::from_raw_fd(duplicate(a)?) };
        channel.peer_addr()?;
        channel.set_nonblocking(true)?;
        sock = Some(channel);
        lock = inherited;
        for f in [a, b] {
            unsafe {
                libc::fcntl(f, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        let parent = unsafe { libc::getppid() };
        if parent <= 1
            || unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) } != 0
            || unsafe { libc::getppid() } != parent
        {
            return Err(io::Error::other("Supervisor unavailable"));
        }
    }
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other("Another host owns the hardware"));
    }
    if Path::new("/run/sourccey-kiosk-updater/maintenance.json").try_exists()? {
        return Err(io::Error::other("Update maintenance active"));
    }
    let input = if let Some(s) = sock {
        Input::Supervisor(s)
    } else {
        let id: String = serde_json::from_slice(&fs::read(
            home.join(".config/sourccey-kiosk/device-id.json"),
        )?)?;
        Input::Kiosk(Kiosk::start(id)?)
    };
    #[cfg(feature = "relay")]
    let relay = if !local && flag("SOURCCEY_NATIVE_RELAY") {
        Some(Relay::start()?)
    } else {
        None
    };
    #[cfg(not(feature = "relay"))]
    if flag("SOURCCEY_NATIVE_RELAY") {
        return Err(io::Error::other("Build with --features relay"));
    }
    Ok(Service {
        input,
        _lock: lock,
        local,
        supervised: !standalone,
        #[cfg(feature = "relay")]
        relay,
    })
}
fn publish(
    rx: Receiver<Snapshot>,
    sample: Sample,
    local: bool,
    standalone: bool,
    #[cfg(feature = "relay")] relay: Option<Relay>,
) -> io::Result<()> {
    let sensors = Sensors::start();
    let cameras = (!local).then(Cameras::start);
    let audio = if standalone {
        Audio::standalone()
    } else {
        Audio::start()
    }
    .map_err(|e| eprintln!("Audio unavailable: {e}"))
    .ok();
    let socket = if local || !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::observations("tcp://*:5556")?)
    };
    let mut packet = Vec::with_capacity(512 * 1024);
    let lan_control = flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut next_sample = 0;
    let mut previous = Value::Null;
    let mut next_sensor = 0;
    let mut sensor_values = Value::Null;
    while let Ok(snapshot) = rx.recv() {
        let now = mono();
        if now.saturating_sub(snapshot.at) > 100 {
            continue;
        }
        let lan_ready = socket
            .as_ref()
            .map(Socket::writable)
            .transpose()?
            .unwrap_or(false);
        #[cfg(feature = "relay")]
        let cloud_ready = relay.as_ref().and_then(Relay::generation).is_some();
        #[cfg(not(feature = "relay"))]
        let cloud_ready = false;
        let sending = lan_ready || cloud_ready;
        if !sending && now < next_sample && previous == snapshot.status["control"] {
            continue;
        }
        if now >= next_sensor {
            sensor_values = if sending {
                sensors.snapshot()
            } else {
                sensors.status()
            };
            next_sensor = now + 100
        }
        let mut data = sensor_values.clone();
        data["control"] = snapshot.status["control"].clone();
        data["capabilities"] = snapshot.status["capabilities"].clone();
        data["host_time_ms"] = json!(wall());
        let mut motors = json!({});
        for (key, reading) in sourccey_host::networking::COLUMNS[..12]
            .iter()
            .zip(&snapshot.state)
        {
            if reading.is_some() {
                motors[key.trim_end_matches(".pos")] =
                    json!({"connected":true,"age_s":(now-snapshot.at) as f64 / 1000.});
            }
        }
        data["motors"] = motors;
        data["cameras"] = cameras.as_ref().map_or_else(|| json!({}), Cameras::status);
        data["native_host"] =
            json!({"version":env!("CARGO_PKG_VERSION"),"base_velocity":"commanded"});
        if now >= next_sample || previous != data["control"] {
            let mut map = json!({});
            if let Some(items) = data["cameras"].as_object() {
                for (name, state) in items {
                    map[name] = state["healthy"].clone()
                }
            }
            let report = json!({"at":snapshot.at as f64/1000.,"pid":std::process::id(),"native_version":env!("CARGO_PKG_VERSION"),
                "control":data["control"],"capabilities":data["capabilities"],"cameras":map,"motors":data["motors"],
                "events":audio.as_ref().map_or_else(||json!({}),Audio::status),"imu":data["imu"]["healthy"],"lidar":data["lidar"]["healthy"],
                "battery":(data["battery"]["healthy"]==true).then_some(&data["battery"])});
            if sample.try_send(report).is_ok() {
                previous = data["control"].clone();
                next_sample = now + 200
            }
        }
        if !sending {
            continue;
        }
        let frames = cameras.as_ref().unwrap().frames();
        let borrowed: Vec<_> = frames
            .iter()
            .map(|(name, bytes)| (*name, bytes.as_ref()))
            .collect();
        // Request IDs are private to the kiosk. Never send audio session keys.
        data["control"]
            .as_object_mut()
            .unwrap()
            .remove("request_id");
        // An observation-only LAN must never inherit another transport's grant.
        let redact = lan_ready && !lan_control && data["control"]["actions_enabled"] == true;
        if (!redact || cloud_ready)
            && encode_observation(&mut packet, &snapshot.state, &borrowed, &data, false).is_ok()
        {
            #[cfg(feature = "relay")]
            if let Some(r) = &relay {
                r.publish(&packet, &data)
            }
            if let Some(s) = socket.as_ref().filter(|_| lan_ready && !redact) {
                s.send(&packet)?;
            }
        }
        if redact {
            data["control"]["actions_enabled"] = json!(false);
            data["capabilities"]["motion_commands"] = json!(false);
            if encode_observation(&mut packet, &snapshot.state, &borrowed, &data, false).is_ok() {
                if let Some(s) = &socket {
                    s.send(&packet)?;
                }
            }
        }
    }
    Ok(())
}
pub fn run(args: &[String]) -> io::Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(io::Error::other(
            "Use the provisioned unprivileged kiosk account",
        ));
    }
    unsafe {
        libc::signal(libc::SIGTERM, interrupt as *const () as usize);
        libc::signal(libc::SIGINT, interrupt as *const () as usize);
    }
    let home = PathBuf::from(env::var_os("HOME").ok_or_else(|| io::Error::other("HOME not set"))?);
    let mut service = acquire(args, &home)?;
    let calibration = env::var_os("HF_LEROBOT_CALIBRATION")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache/huggingface/lerobot/calibration"));
    let chip = env::var("SOURCCEY_NATIVE_GPIOCHIP")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|n| (0..=64).contains(n));
    let allow_lan = flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut cmd = if service.local || !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::commands("tcp://*:5555")?)
    };
    let (tx, rx) = sync_channel(1);
    let (sample, kiosk_rx) = sync_channel(1);
    let sample = if service.supervised { writer() } else { sample };
    let local = service.local;
    let standalone = !service.supervised;
    #[cfg(feature = "relay")]
    let relay = service.relay.clone();
    let publisher = thread::Builder::new()
        .name("observations".into())
        .spawn(move || {
            publish(
                rx,
                sample,
                local,
                standalone,
                #[cfg(feature = "relay")]
                relay,
            )
        })?;
    let mut c = Controller::new(Hardware::open(&calibration.join("robots"), chip));
    if local
        && (!c.local(br#"{"actions":true,"request_id":"local"}"#, mono(), wall()) || !c.enabled())
    {
        return Err(io::Error::other("Local drive unavailable"));
    }
    let mut buf = [0; MAX_COMMAND_BYTES];
    let (mut next_tick, mut next_obs) = (0, 0);
    let mut blocked_until = 0;
    let mut last_publish = mono();
    while RUN.load(Ordering::Relaxed) {
        if publisher.is_finished() {
            return publisher
                .join()
                .map_err(|_| io::Error::other("Publisher panicked"))?;
        }
        let now = mono();
        #[cfg(feature = "relay")]
        let generation = service.relay.as_ref().and_then(Relay::generation);
        #[cfg(not(feature = "relay"))]
        let generation = None;
        c.tick(now, generation, false);
        let was = c.enabled();
        let mut changed = false;
        for _ in 0..8 {
            let data = match &mut service.input {
                Input::Kiosk(k) => {
                    if let Ok(v) = kiosk_rx.try_recv() {
                        k.sample(&v)
                    }
                    let Some(packet) = k.recv()? else { break };
                    packet
                }
                Input::Supervisor(s) => match s.recv(&mut buf) {
                    Ok(0) => return Err(io::Error::other("Supervisor lost")),
                    Ok(n) => buf[..n].to_vec(),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                },
            };
            changed |= c.local(&data, mono(), wall());
            if !c.enabled() {
                break;
            }
        }
        if !was && c.enabled() {
            blocked_until = mono() + 500
        }
        if let Some(sock) = &mut cmd {
            for _ in 0..4 {
                let Some((n, peer)) = sock.receive(&mut buf)? else {
                    break;
                };
                let time = wall();
                if let Ok(a) = decode_action(&buf[..n], time) {
                    if a.stop || (allow_lan && mono() >= blocked_until) {
                        c.accept(&a, Source::Lan(peer), mono(), time);
                    }
                    if a.stop {
                        break;
                    }
                }
            }
        }
        #[cfg(feature = "relay")]
        if let Some(r) = &service.relay {
            if let Some((id, raw)) = r.recv() {
                let time = wall();
                if let Ok(a) = decode_action(&raw, time) {
                    if a.stop || (mono() >= blocked_until && Some(id) == r.generation()) {
                        c.accept(&a, Source::Cloud(id), mono(), time);
                    }
                }
            }
        }
        let now = mono();
        let periodic = now >= next_tick;
        if periodic {
            next_tick = now + 20
        }
        c.tick(now, generation, periodic);
        if now >= next_obs || changed || was != c.enabled() {
            if tx
                .try_send(Snapshot {
                    state: c.state(),
                    status: c.status(),
                    at: now,
                })
                .is_ok()
            {
                last_publish = now
            }
            next_obs = now + if c.enabled() { 33 } else { 66 };
        }
        if now.saturating_sub(last_publish) > 1000 {
            return Err(io::Error::other("Observation worker stalled"));
        }
        thread::sleep(Duration::from_millis(if c.enabled() { 1 } else { 5 }));
    }
    c.stop();
    Ok(())
}
