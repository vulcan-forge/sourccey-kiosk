//! Linux service entry points. Only the owning thread may dispatch movement.
use serde_json::{json, Value};
#[cfg(feature = "relay")]
use sourccey_host::relay::Relay;
use sourccey_host::{
    control::{hardware::Hardware, kiosk::Kiosk, Controller},
    drivers::{audio::Audio, cameras::Cameras},
    lan::Socket,
    networking::{connector::Connector, encode_observation, MAX_COMMAND_BYTES},
    safety::Source,
    telemetry::Sensors,
};
use std::{
    env,
    fs::{self, File},
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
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
struct Snapshot {
    state: [Option<f32>; 16],
    status: Value,
    at: u64,
}
type Sample = SyncSender<Value>;
struct Service {
    kiosk: Kiosk,
    connector: Connector,
    _lock: File,
    #[cfg(feature = "relay")]
    relay: Option<Relay>,
}
fn flag(key: &str) -> bool {
    env::var(key).as_deref() == Ok("1")
}
fn acquire(args: &[String], home: &Path) -> io::Result<Service> {
    if args != ["--standalone"] {
        return Err(io::Error::other("Expected --standalone"));
    }
    let lock = File::open(LOCK)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other("Another host owns the hardware"));
    }
    if Path::new("/run/sourccey-kiosk-updater/maintenance.json").try_exists()? {
        return Err(io::Error::other("Update maintenance active"));
    }
    let id: String = serde_json::from_slice(&fs::read(
        home.join(".config/sourccey-kiosk/device-id.json"),
    )?)?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let connector = Connector::new(&id, boot.trim()).map_err(io::Error::other)?;
    let kiosk = Kiosk::start(id)?;
    #[cfg(feature = "relay")]
    let relay = if flag("SOURCCEY_NATIVE_RELAY") {
        Some(Relay::start()?)
    } else {
        None
    };
    #[cfg(not(feature = "relay"))]
    if flag("SOURCCEY_NATIVE_RELAY") {
        return Err(io::Error::other("Build with --features relay"));
    }
    Ok(Service {
        kiosk,
        connector,
        _lock: lock,
        #[cfg(feature = "relay")]
        relay,
    })
}
fn publish(
    rx: Receiver<Snapshot>,
    profile: Value,
    sample: Sample,
    sensors: Arc<Sensors>,
    cameras: Arc<Cameras>,
    #[cfg(feature = "relay")] relay: Option<Relay>,
) -> io::Result<()> {
    let audio = Audio::standalone()
        .map_err(|e| eprintln!("Audio unavailable: {e}"))
        .ok();
    let socket = if !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::observations("tcp://*:5556")?)
    };
    let mut packet = Vec::with_capacity(512 * 1024);
    let lan_control = socket.is_some() && flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut next_sample = 0;
    let mut previous = Value::Null;
    let mut next_sensor = 0;
    let mut sensor_values = Value::Null;
    while let Ok(mut snapshot) = rx.recv() {
        let now = mono();
        if now.saturating_sub(snapshot.at) > 100 {
            continue;
        }

        #[cfg(feature = "relay")]
        let cloud_ready = relay.as_ref().and_then(Relay::generation).is_some();
        #[cfg(not(feature = "relay"))]
        let cloud_ready = false;
        let changed = previous != snapshot.status["control"];
        let lan_ready = match &socket {
            None => false,
            Some(s)
                if !changed
                    && !cloud_ready
                    && snapshot.status["control"]["actions_enabled"] == false =>
            {
                let wait = 64u64.saturating_sub(now.saturating_sub(snapshot.at));
                s.wait_writable(wait as u16)?
            }
            Some(s) => s.writable()?,
        };
        let now = mono();
        if now.saturating_sub(snapshot.at) > 100 {
            continue;
        }
        let sending = lan_ready || cloud_ready;
        if !sending && now < next_sample && !changed {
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
        data["control"] = snapshot.status["control"].take();
        data["capabilities"] = snapshot.status["capabilities"].take();
        data["capabilities"]["connector"] = profile.clone();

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
        data["cameras"] = cameras.status();
        data["native_host"] =
            json!({"version":env!("CARGO_PKG_VERSION"),"base_velocity":"commanded"});
        if now >= next_sample || changed {
            let mut map = json!({});
            if let Some(items) = data["cameras"].as_object() {
                for (name, state) in items {
                    map[name] = state["healthy"].clone()
                }
            }
            let mut report = json!({"at":snapshot.at as f64/1000.,"pid":std::process::id(),"native_version":env!("CARGO_PKG_VERSION"),
                "control":data["control"],"capabilities":data["capabilities"],"cameras":map,"motors":data["motors"],
                "events":audio.as_ref().map_or_else(||json!({}),Audio::status),"imu":data["imu"]["healthy"],"lidar":data["lidar"]["healthy"],
                "battery":(data["battery"]["healthy"]==true).then_some(&data["battery"])});
            report["control"]["studio_enabled"] = json!(lan_control);
            if sample.try_send(report).is_ok() {
                previous = data["control"].clone();
                next_sample = now + 200
            }
        }
        if !sending {
            continue;
        }
        let frames = cameras.frames();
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
    let calibration = home.join(".local/share/sourccey/calibration/robots");
    let chip = env::var("SOURCCEY_NATIVE_GPIOCHIP")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|n| (0..=64).contains(n));
    let allow_lan = flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut cmd = if !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::commands("tcp://*:5555")?)
    };
    let (tx, rx) = sync_channel(1);
    let (sample, kiosk_rx) = sync_channel(1);
    let sensors = Arc::new(Sensors::start());
    let cameras = Arc::new(Cameras::start());
    let publishers = (sensors.clone(), cameras.clone());
    #[cfg(feature = "relay")]
    let relay = service.relay.clone();
    let profile = service.connector.profile().clone();
    let publisher = thread::Builder::new()
        .name("observations".into())
        .spawn(move || {
            publish(
                rx,
                profile,
                sample,
                publishers.0,
                publishers.1,
                #[cfg(feature = "relay")]
                relay,
            )
        })?;
    let mut c = Controller::new(Hardware::open(&calibration, chip));
    let bench = sourccey_host::maintenance::Bench {
        root: &calibration,
        chip,
        sensors: &sensors,
        cameras: &cameras,
    };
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
            if let Ok(v) = kiosk_rx.try_recv() {
                service.kiosk.sample(&v)
            }
            let Some(data) = service.kiosk.recv()? else {
                break;
            };
            if let Ok(msg) = serde_json::from_slice::<Value>(&data) {
                if let (Some(job), Some(id)) =
                    (msg["maintenance"].as_str(), msg["session"].as_str())
                {
                    if job == "cancel" || !service.kiosk.maintenance_alive(id) {
                        continue;
                    }
                    if c.enabled() {
                        c.stop();
                        service.kiosk.report(
                            id,
                            json!({"result":"failed","error":"Control state changed"}),
                        );
                        break;
                    }
                    // Drop all motor descriptors while retaining the exclusive host lock.
                    drop(c);
                    let mut report = |update: Value| {
                        if !RUN.load(Ordering::Relaxed)
                            || publisher.is_finished()
                            || !service.kiosk.maintenance_alive(id)
                        {
                            return Err(io::Error::other("Operator confirmation expired"));
                        }
                        if !update.is_null() {
                            service.kiosk.report(id, update)
                        }
                        Ok(())
                    };
                    let result = bench.run(job, msg["section"].as_str(), &mut report);
                    let summary = match result {
                        Ok(()) => json!({"stage":"Complete","result":"passed"}),
                        Err(e) => {
                            json!({"stage":"Stopped","error":e.to_string(),"result":"failed"})
                        }
                    };
                    service.kiosk.report(id, summary);
                    c = Controller::new(Hardware::open(&calibration, chip));
                    last_publish = mono();
                    next_obs = 0;
                    next_tick = 0;
                    blocked_until = mono() + 500;
                    break;
                }
            }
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
                if let Ok(a) = service.connector.receive(&buf[..n], time) {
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
                if let Ok(a) = sourccey_host::networking::decode_action(&raw, time) {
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
