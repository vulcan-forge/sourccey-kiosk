//! Linux service entry points. Only the owning thread may dispatch movement.
use serde_json::{json, Value};
#[cfg(feature = "relay")]
use sourccey_host::relay::Relay;
use sourccey_host::{
    control::{
        hardware::Hardware,
        kiosk::{Kiosk, Samples},
        ControlSnapshot, Controller,
    },
    drivers::{audio::Audio, cameras::Cameras},
    lan::Socket,
    networking::{
        connector::Connector, control_channel::ControlChannel, encode_with_lidar,
        native_camera::NativeCamera, preview::Preview, COMMAND_PORT, MAX_COMMAND_BYTES,
        NATIVE_CAMERA_PORT, NATIVE_CONTROL_PORT, OBSERVATION_PORT, PREVIEW_PORT,
    },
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
        mpsc::{sync_channel, Receiver},
        Arc,
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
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
    sampled: std::time::Instant,
    state: [Option<f32>; 16],
    travel_faults: sourccey_host::control::TravelFaults,
    status: ControlSnapshot,
    native_control: bool,
    at: u64,
}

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
fn hardware_lock() -> io::Result<File> {
    let lock = File::open(LOCK)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other("Another host owns the hardware"));
    }
    if Path::new("/run/sourccey-kiosk-updater/maintenance.json").try_exists()? {
        return Err(io::Error::other("Update maintenance active"));
    }
    Ok(lock)
}
fn acquire(args: &[String], home: &Path) -> io::Result<Service> {
    if args != ["--standalone"] {
        return Err(io::Error::other("Expected --standalone"));
    }
    let lock = hardware_lock()?;
    let id: String = serde_json::from_slice(&fs::read(
        home.join(".config/sourccey-kiosk/device-id.json"),
    )?)?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let connector = Connector::new(&id, boot.trim()).map_err(io::Error::other)?;
    let kiosk = Kiosk::start(id)?;
    #[cfg(feature = "relay")]
    let relay = if flag("SOURCCEY_NATIVE_RELAY") {
        let wake = kiosk.wake();
        Some(Relay::start_with_wake(move || wake.notify())?)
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
    sample: Samples,
    sensors: Arc<Sensors>,
    cameras: Arc<Cameras>,
    audio: Option<Arc<Audio>>,
    #[cfg(feature = "relay")] relay: Option<Relay>,
) -> io::Result<()> {
    let mut socket = if !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::observations(&format!(
            "tcp://*:{OBSERVATION_PORT}"
        ))?)
    };
    // This optional socket is dedicated to read-only connector preview rates.
    // A bind failure leaves the standard observation stream available.
    let mut preview = socket
        .as_ref()
        .and_then(|_| Preview::new(&format!("tcp://*:{PREVIEW_PORT}"), &profile).ok());
    let native = socket.as_ref().and_then(|_| {
        NativeCamera::bind_cameras(
            ([0, 0, 0, 0], NATIVE_CAMERA_PORT).into(),
            &profile,
            cameras.clone(),
        )
        .ok()
    });
    let mut packet = Vec::new();
    let lan_control = socket.is_some() && flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut next_sample = 0;
    let mut previous = None;
    let mut cached = None;
    let mut next_sensor = 0;
    let mut data = json!({"motors":{}, "native_host":{"version":env!("CARGO_PKG_VERSION"),"base_velocity":"commanded"}});
    let mut full_sample = false;
    let mut lidar = None;
    let mut idle_since = None;
    while let Ok(snapshot) = rx.recv() {
        let now = mono();
        if now.saturating_sub(snapshot.at) > 100 {
            continue;
        }

        #[cfg(feature = "relay")]
        let cloud_generation = relay.as_ref().and_then(Relay::ready);
        #[cfg(feature = "relay")]
        let cloud_ready = cloud_generation.is_some();
        #[cfg(not(feature = "relay"))]
        let cloud_ready = false;
        let changed = previous.as_ref() != Some(&snapshot.status);
        let lan_ready = match &socket {
            None => false,
            Some(s) if !changed && !cloud_ready && !snapshot.status.enabled => {
                let wait = 64u64.saturating_sub(now.saturating_sub(snapshot.at));
                s.wait_writable(wait as u16)?
            }
            Some(s) => s.writable()?,
        };
        let now = mono();
        if now.saturating_sub(snapshot.at) > 100 {
            continue;
        }
        let paced = preview.as_mut().is_some_and(|p| p.poll(now, lan_ready)) && lan_ready;
        let sending = lan_ready || cloud_ready;
        if sending {
            idle_since = None;
        } else {
            if now.saturating_sub(*idle_since.get_or_insert(now)) >= 2000 {
                packet = Vec::new();
                if let Some(s) = socket.as_mut() {
                    s.release_spare();
                }
            }
            if now < next_sample && !changed {
                continue;
            }
        }
        // Replace only the sensor fields. In particular, never clone the
        // entire LiDAR JSON tree between sensor updates or into kiosk IPC.
        if now >= next_sensor || sending != full_sample {
            let readings = if sending {
                sensors.wire(&mut lidar)
            } else {
                lidar = None;
                sensors.status()
            };
            if let Value::Object(items) = readings {
                data.as_object_mut().unwrap().extend(items);
            }
            full_sample = sending;
            next_sensor = now + 100;
        }
        if cached.as_ref() != Some(&snapshot.status) {
            let mut status = snapshot.status.status();
            // A private request ID never belongs on the network.
            status["control"]
                .as_object_mut()
                .unwrap()
                .remove("request_id");
            data["control"] = status["control"].take();
            data["capabilities"] = status["capabilities"].take();
            data["capabilities"]["connector"] = profile.clone();
            cached = Some(snapshot.status.clone());
        }
        data["host_time_ms"] = json!(wall());
        sourccey_host::telemetry::update_motors(
            data.get_mut("motors").expect("publisher motor map"),
            &snapshot.state,
            &snapshot.travel_faults,
            now - snapshot.at,
        );

        if now >= next_sample || changed {
            let map = cameras.health();
            let mut report = json!({"at":snapshot.at as f64/1000.,"pid":std::process::id(),"native_version":env!("CARGO_PKG_VERSION"),
                "control":data["control"],"capabilities":data["capabilities"],"cameras":map,"motors":data["motors"],
                "events":audio.as_deref().map_or_else(||json!({}),Audio::status),"imu":data["imu"]["healthy"],"lidar":data["lidar"]["healthy"],
                "battery":(data["battery"]["healthy"]==true).then_some(&data["battery"])});
            report["control"]["start_blocker"] = json!(snapshot.status.start_blocker);
            report["control"]["studio_enabled"] = json!(lan_control);
            report["control"]["request_id"] = json!(snapshot.status.request_id());
            if sample.submit(report) {
                previous = Some(snapshot.status.clone());
                next_sample = now + 200
            }
        }
        if !sending {
            continue;
        }
        // The native reader wakes directly on requested UVC captures.
        // Observations grant a short LAN lease but never enqueue an image.
        // Keep the relay's packet free of LAN-only capability fields.
        let routed =
            !cloud_ready && lan_ready && native.as_ref().is_some_and(|c| c.advertise(&mut data));
        let (camera_status, captured) = cameras.snapshot(!routed);
        data["cameras"] = camera_status;
        let mut borrowed = [("", &[][..]); 5];
        for (slot, ((name, bytes), _)) in borrowed.iter_mut().zip(&captured) {
            *slot = (*name, bytes.as_slice());
        }
        let borrowed = &borrowed[..captured.len().min(borrowed.len())];
        // An observation-only LAN must never inherit another transport's grant.
        let redact = lan_ready && !lan_control && data["control"]["actions_enabled"] == true;
        // When the cloud also needs a packet, serialize originals before
        // applying LAN-only fields. Keep the normal single-reader path direct.
        if cloud_ready
            && encode_with_lidar(
                &mut packet,
                &snapshot.state,
                borrowed,
                &data,
                false,
                lidar.as_deref(),
            )
            .is_ok()
        {
            #[cfg(feature = "relay")]
            if let (Some(r), Some(g)) = (&relay, cloud_generation) {
                r.publish(&mut packet, &data, g);
            }
        }
        if let Some(s) = socket.as_mut().filter(|_| lan_ready) {
            if redact {
                data["control"]["actions_enabled"] = json!(false);
                data["capabilities"]["motion_commands"] = json!(false);
            }
            if snapshot.native_control {
                data["capabilities"]["native_control_v1"] = json!(true);
            }
            if preview.as_ref().is_some_and(Preview::available) {
                data["capabilities"]["preview_v1"] = json!(true);
            }
            // With a verified camera reader, only JPEGs leave protocol 3.
            // Keep health, motors, grants and sensor telemetry on the observation socket.
            let routed =
                routed || (cloud_ready && native.as_ref().is_some_and(|c| c.advertise(&mut data)));
            if let Some(camera) = native.as_ref() {
                data["motor_snapshot_ms"] = json!(camera.snapshot_ms(snapshot.sampled));
            }
            let paced = paced && !routed;
            let selected = preview
                .as_mut()
                .filter(|_| paced)
                .map(|p| p.select_iter(now, captured.iter().map(|(frame, _)| frame), &mut data));
            let mut partial = [("", &[][..]); 5];
            let lan_frames = if routed {
                &borrowed[..0]
            } else if let Some(items) = &selected {
                for (slot, (name, bytes)) in partial.iter_mut().zip(items) {
                    *slot = (*name, bytes.as_slice());
                }
                &partial[..items.len()]
            } else {
                borrowed
            };
            let encoded = encode_with_lidar(
                &mut packet,
                &snapshot.state,
                lan_frames,
                &data,
                paced,
                lidar.as_deref(),
            )
            .is_ok();
            let bytes = packet.len();
            let sent = if !encoded {
                false
            } else if lan_frames.is_empty() {
                s.send(&packet)?
            } else {
                s.send_camera(&mut packet)?
            };
            if let Some(p) = preview.as_mut().filter(|_| paced) {
                p.record(now, bytes, sent);
                data.as_object_mut().unwrap().remove("video");
                data.as_object_mut().unwrap().remove("preview_level");
            }
            let caps = data["capabilities"].as_object_mut().unwrap();
            caps.remove("native_control_v1");
            caps.remove("preview_v1");
            caps.remove("native_camera_v1");
            data.as_object_mut().unwrap().remove("native_camera_active");
            data.as_object_mut().unwrap().remove("motor_snapshot_ms");
            if redact {
                data["control"]["actions_enabled"] = json!(true);
                data["capabilities"]["motion_commands"] = json!(true);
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
    if args.first().is_some_and(|a| a == "--feetech-ids") {
        let _lock = hardware_lock()?;
        let check = || {
            if !RUN.load(Ordering::Relaxed) {
                return Err(io::Error::other("ID setup cancelled"));
            }
            Ok(())
        };
        if args.get(2).is_none_or(|op| op != "scan")
            && home
                .join(".local/share/sourccey/calibration/robots/homing-pending.json")
                .try_exists()?
        {
            return Err(io::Error::other(
                "Homing recovery required before ID changes",
            ));
        }
        let result = sourccey_host::drivers::motors::commissioning::run(&args[1..], &check)?;
        println!("{result}");
        return Ok(());
    }
    let mut service = acquire(args, &home)?;
    let calibration = home.join(".local/share/sourccey/calibration/robots");
    let chip = sourccey_host::control::kiosk::configured_chip();
    let allow_lan = flag("SOURCCEY_NATIVE_LAN_CONTROL");
    let mut cmd = if !flag("SOURCCEY_NATIVE_LAN") {
        None
    } else {
        Some(Socket::commands(&format!("tcp://*:{COMMAND_PORT}"))?)
    };
    let (tx, rx) = sync_channel(1);
    let sample = service.kiosk.publisher();
    let wake = service.kiosk.wake();
    let control = if allow_lan && cmd.is_some() {
        let signal = wake.clone();
        ControlChannel::bind(
            ([0, 0, 0, 0], NATIVE_CONTROL_PORT).into(),
            &service.connector,
            move || signal.notify(),
        )
        .ok()
    } else {
        None
    };
    let sensors = Arc::new(Sensors::start());
    let cameras = Arc::new(Cameras::start());
    let audio = Audio::standalone()
        .map(Arc::new)
        .map_err(|e| eprintln!("Audio unavailable: {e}"))
        .ok();
    let publishers = (sensors.clone(), cameras.clone(), audio.clone());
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
                publishers.2,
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
            let Some(data) = service.kiosk.recv()? else {
                break;
            };
            if let Some(msg) = data
                .first()
                .filter(|b| **b == b'{')
                .and_then(|_| serde_json::from_slice::<Value>(&data).ok())
            {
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
                    let mut last_stage = String::from("starting");
                    let started = std::time::Instant::now();
                    let section = msg["section"].as_str();
                    if job == "qa" {
                        eprintln!(
                            "Maintenance qa START {} sound_test={}",
                            section.unwrap_or("full"),
                            msg["soundTest"] == true
                        );
                    }
                    let mut report = |update: Value| {
                        if !RUN.load(Ordering::Relaxed)
                            || publisher.is_finished()
                            || !service.kiosk.maintenance_alive(id)
                        {
                            return Err(io::Error::other("Operator confirmation expired"));
                        }
                        if let Some(stage) = update["stage"].as_str() {
                            if stage != last_stage {
                                // Never dump a report: it may contain a camera preview.
                                if job == "qa" && update["outcome"].is_null() {
                                    let detail = update["detail"].as_str().unwrap_or("");
                                    eprintln!(
                                        "Maintenance qa +{}ms {stage} {detail}",
                                        started.elapsed().as_millis()
                                    );
                                }
                                last_stage = stage.to_owned();
                            }
                        }
                        if job == "qa" {
                            if let (Some(name), Some(outcome)) =
                                (update["section"].as_str(), update["outcome"].as_str())
                            {
                                let reason = update["reason"].as_str().unwrap_or("");
                                eprintln!(
                                    "Maintenance qa +{}ms {name} {outcome} {reason}",
                                    started.elapsed().as_millis()
                                );
                            }
                        }
                        if !update.is_null() {
                            service.kiosk.report(id, update)
                        }
                        Ok(())
                    };
                    let result = bench.run_with_options(
                        job,
                        msg["section"].as_str(),
                        &mut report,
                        msg["staggeredArms"] == true,
                        if msg["soundTest"] == true {
                            sourccey_host::maintenance::AudioCheck::Tones(audio.as_deref())
                        } else {
                            sourccey_host::maintenance::AudioCheck::Connections
                        },
                    );
                    let summary = match result {
                        Ok(()) => json!({"stage":"Complete","result":"passed"}),
                        Err(e) => {
                            // A cancelled lease discards late kiosk reports. Preserve cleanup failures.
                            // QA can continue after a sensor failure. The last
                            // stage may have passed, so keep it as context only.
                            eprintln!("Maintenance {job} failed: {e} (last stage: {last_stage})");
                            json!({"stage":"Stopped","error":e.to_string(),"result":"failed"})
                        }
                    };
                    if job == "qa" {
                        eprintln!(
                            "Maintenance qa END {} {} after {}ms",
                            section.unwrap_or("full"),
                            if summary["result"] == "passed" {
                                "passed"
                            } else {
                                "failed"
                            },
                            started.elapsed().as_millis()
                        );
                    }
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
        if let Some(channel) = &control {
            channel.dispatch(&mut service.connector, |a, peer, time| {
                (a.stop || (allow_lan && mono() >= blocked_until))
                    && c.accept(a, Source::Lan(peer), mono(), time)
            });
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
        let periodic = now >= next_tick || was != c.enabled();
        if periodic {
            next_tick = now + if c.enabled() { 20 } else { 200 }
        }
        c.tick(now, generation, periodic);
        if now >= next_obs || changed || was != c.enabled() {
            if tx
                .try_send(Snapshot {
                    sampled: std::time::Instant::now(),
                    state: c.state(),
                    travel_faults: c.travel_faults(),
                    status: c.snapshot(),
                    native_control: control.as_ref().is_some_and(ControlChannel::available),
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
        // Account for time spent on I/O. Overdue leases never wait for
        // another periodic tick. Input and disconnects wake us immediately.
        wake.wait(cmd.as_ref(), c.wait_ms(mono(), next_tick, next_obs))?;
    }
    c.stop();
    Ok(())
}
