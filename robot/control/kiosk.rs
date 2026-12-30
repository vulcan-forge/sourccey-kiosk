//! Local, opt-in supervisor for a standalone observation host.
//! Only a private Unix socket can request actions, never UDP discovery.
//! The hardware thread has no socket I/O, waits or unbounded command queue.
#[cfg(any(target_os = "linux", test))]
use serde_json::{json, Value};
#[cfg(any(target_os = "linux", test))]
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", test))]
mod station {
    use super::*;

    #[derive(Default)]
    struct Press {
        seq: Option<u64>,
        number: u64,
        key: String,
        until: f64,
    }

    impl Press {
        fn accept(&mut self, r: &Value, now: f64, wall_ms: i64) -> Result<Value, &'static str> {
            let key = r["key"].as_str().ok_or("Missing key")?;
            let seq = r["seq"].as_u64().ok_or("Missing sequence")?;
            let press = r["press"].as_u64().ok_or("Missing press")?;
            let speed = r["speed"].as_u64().ok_or("Missing speed")?;
            let age = wall_ms.saturating_sub(r["time"].as_i64().ok_or("Missing timestamp")?);
            let begin = match r.get("begin") {
                Some(Value::Bool(b)) => *b,
                None => false,
                _ => return Err("Invalid begin"),
            };
            if self.seq.is_some_and(|prior| seq <= prior)
                || press == 0
                || speed > 2
                || !(-50..300).contains(&age)
                || !matches!(
                    key,
                    "" | "w" | "a" | "s" | "d" | "q" | "e" | "z" | "x" | "wa" | "wd" | "sa" | "sd"
                )
            {
                return Err("Expired or invalid drive input.");
            }
            if !key.is_empty()
                && !(if begin {
                    press > self.number
                } else {
                    press == self.number && key == self.key && now < self.until
                })
            {
                return Err("Expired press. Release and press again.");
            }
            self.seq = Some(seq);
            self.number = self.number.max(press);
            self.key = key.to_owned();
            self.until = now + (300 - age) as f64 / 1000.0;
            Ok(json!([key, self.until, press, speed, begin]))
        }
    }

    pub(super) struct State {
        epoch: String,
        session: Option<String>,
        pending: Option<(String, Instant)>,
        sample: Value,
        press: Press,
    }

    impl State {
        pub(super) fn new(epoch: String) -> Self {
            Self {
                epoch,
                session: None,
                pending: None,
                sample: json!({}),
                press: Press::default(),
            }
        }

        pub(super) fn update(&mut self, sample: Value) {
            let c = &sample["control"];
            if let Some((id, _)) = &self.pending {
                if c["request_id"] != *id {
                    return;
                }
                self.pending = None;
            }
            if c["actions_enabled"] != true {
                // A physical fault or LAN stop invalidates all previously issued sessions.
                if let Some(old) = self.session.take() {
                    self.epoch = old;
                }
            }
            self.sample = sample;
        }

        pub(super) fn fresh(&self, now: f64) -> bool {
            self.sample["at"]
                .as_f64()
                .is_some_and(|at| (0.0..2.0).contains(&(now - at)))
        }

        pub(super) fn enabled(&self, now: f64) -> bool {
            self.session.is_some()
                && self.pending.is_none()
                && self.fresh(now)
                && self.sample["control"]["actions_enabled"] == true
        }

        pub(super) fn needs_stop(&self, now: f64) -> bool {
            if let Some((_, since)) = self.pending.as_ref() {
                return since.elapsed() >= Duration::from_secs(2);
            }
            (self.session.is_some() && !self.enabled(now))
                || (self.session.is_none() && self.sample["control"]["actions_enabled"] == true)
        }

        pub(super) fn battery(&self, now: f64) -> Option<&Value> {
            if self.fresh(now) {
                self.sample.get("battery")
            } else {
                None
            }
        }

        fn transition(&mut self, enabled: bool, token: &mut impl FnMut() -> String) -> Value {
            self.epoch = token();
            self.session = enabled.then(&mut *token);
            self.press = Press::default();
            let id = token();
            self.pending = Some((id.clone(), Instant::now()));
            json!({"actions":enabled,"request_id":id})
        }

        pub(super) fn request(
            &mut self,
            r: &Value,
            now: f64,
            wall_ms: i64,
            mut token: impl FnMut() -> String,
        ) -> Result<(Value, Option<Value>), &'static str> {
            let op = r["op"].as_str().ok_or("Missing operation")?;
            match op {
                "status" => {
                    let stopping = self.pending.is_some() && self.session.is_none();
                    let mode = if stopping {
                        "disarming"
                    } else if self.session.is_some() {
                        "remote"
                    } else {
                        "observe"
                    };
                    let fresh = self.fresh(now);
                    let message = if !fresh {
                        "Waiting for hardware."
                    } else if self.pending.is_some() {
                        ""
                    } else {
                        self.sample["control"]["error"].as_str().unwrap_or("")
                    };
                    Ok((
                        json!({"protocol":1,"epoch":self.epoch,"mode":mode,"stopping":stopping,
                            "message":message,"sample":if fresh{self.sample.clone()}else{json!({})},
                            "maintenance_available":false,"maintenance_handoff":false,
                            "maintenance":null,"qa_sections":[],"qa_results":{},"pair_prompt":null,
                            "runtime":{"version":env!("CARGO_PKG_VERSION"),"implementation":"native"}
                        }),
                        None,
                    ))
                }
                "disarm" | "stop" => {
                    if op == "stop"
                        && (r.get("session").is_some()
                            || (r.get("epoch").is_some() && r["epoch"] != self.epoch))
                    {
                        return Err("Session changed. Confirm again.");
                    }
                    let packet = self.transition(false, &mut token);
                    Ok((json!({}), Some(packet)))
                }
                "observe" | "remote" => {
                    if r["confirmed"] != true || r["epoch"] != self.epoch {
                        return Err("Confirm the current session first.");
                    }
                    if self.session.is_some()
                        || self.pending.is_some()
                        || self.sample["control"]["actions_enabled"] != false
                        || !self.fresh(now)
                    {
                        return Err("Wait for fresh observations with actions off.");
                    }
                    if op == "observe" {
                        return Ok((json!({}), None));
                    }
                    let packet = self.transition(true, &mut token);
                    Ok((json!({"session":self.session}), Some(packet)))
                }
                "drive" => {
                    if !self.enabled(now) || r["session"].as_str() != self.session.as_deref() {
                        return Err("Stop and start actions again to use touchscreen control.");
                    }
                    let c = &self.sample["control"];
                    if (!c["owner"].is_null() && c["owner"] != "kiosk")
                        || (r["key"] != "" && !c["drivers"].is_null() && c["drivers"] != json!({}))
                    {
                        return Err("Another controller is using the robot.");
                    }
                    Ok((json!({}), Some(self.press.accept(r, now, wall_ms)?)))
                }
                _ => Err("Unavailable in the native standalone host."),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::Kiosk;

#[cfg(test)]
mod tests {
    use super::{station::State, *};

    fn token() -> String {
        "new".into()
    }
    fn sample(on: bool) -> Value {
        json!({"at":10.0,"control":{"actions_enabled":on,"request_id":"new","drivers":{}},"battery":{"state_of_charge":70}})
    }
    fn arm() -> Value {
        json!({"op":"remote","confirmed":true,"epoch":"first"})
    }
    fn drive(seq: u64, press: u64, begin: bool, key: &str) -> Value {
        json!({"op":"drive","session":"new","seq":seq,"press":press,"speed":1,"begin":begin,"key":key,"time":2020})
    }
    fn armed() -> State {
        let mut s = State::new("first".into());
        s.update(sample(false));
        s.request(&arm(), 10., 0, token).unwrap();
        s.update(sample(true));
        s
    }
    #[test]
    fn requires_explicit_epoch_and_matching_ack() {
        let mut s = State::new("first".into());
        assert!(s.request(&arm(), 10., 0, token).is_err());
        s.update(sample(false));
        assert!(s
            .request(&json!({"op":"remote","epoch":"first"}), 10., 0, token)
            .is_err());
        assert!(s
            .request(
                &json!({"op":"remote","epoch":"old","confirmed":true}),
                10.,
                0,
                token
            )
            .is_err());
        let mut n = 0;
        let (reply, packet) = s
            .request(&arm(), 10., 0, || {
                n += 1;
                n.to_string()
            })
            .unwrap();
        assert_eq!(reply, json!({"session":"2"}));
        assert_eq!(packet.unwrap(), json!({"actions":true,"request_id":"3"}));
        s.update(sample(true));
        assert!(!s.enabled(10.));
        let mut matching = sample(true);
        matching["control"]["request_id"] = json!("3");
        s.update(matching);
        assert!(s.enabled(10.));
        assert!(s
            .request(&drive(1, 1, true, "w"), 10., 2020, token)
            .is_err());
        let status = s.request(&json!({"op":"status"}), 10., 0, token).unwrap().0;
        assert_eq!(status["mode"], "remote");
        assert!(status.get("session").is_none());
        assert_eq!(status["epoch"], "1");
    }

    #[test]
    fn session_freshness_and_owner_fencing() {
        let mut s = armed();
        assert!(s.battery(10.).is_some());
        assert!(s.battery(12.).is_none());
        assert!(s.needs_stop(12.));
        assert!(s
            .request(&drive(1, 1, true, "w"), 12., 2020, token)
            .is_err());
        let mut other = sample(true);
        other["control"]["drivers"] = json!({"base":"lan"});
        s.update(other);
        assert!(s
            .request(&drive(1, 1, true, "w"), 10., 2020, token)
            .is_err());
        s.update(sample(false));
        assert!(!s.enabled(10.));
        s.update(sample(true));
        assert!(s.needs_stop(10.));
        assert!(!s.enabled(10.));
    }

    #[test]
    fn stale_renewal_cannot_revive_a_released_or_expired_press() {
        let mut s = armed();
        let req = drive(1, 1, true, "w");
        assert!(s.request(&req, 10., 2320, token).is_err());
        assert!(s.request(&req, 10., 1969, token).is_err());
        let p = s.request(&req, 10., 2120, token).unwrap().1.unwrap();
        assert_eq!(p, json!(["w", 10.2, 1, 1, true]));
        assert!(s.request(&req, 10., 2120, token).is_err());
        assert!(s
            .request(&drive(2, 1, false, "w"), 10.21, 2020, token)
            .is_err());
        assert!(s
            .request(&drive(3, 2, true, "w"), 10.21, 2020, token)
            .is_ok());
        assert!(s
            .request(&drive(4, 2, false, ""), 10.22, 2020, token)
            .is_ok());
        assert!(s
            .request(&drive(5, 2, false, "w"), 10.23, 2020, token)
            .is_err());
        let packet = s
            .request(&json!({"op":"disarm"}), 10.24, 0, token)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(packet["actions"], false);
        assert!(s
            .request(&drive(6, 3, true, "w"), 10.25, 2020, token)
            .is_err());
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{station::State, *};
    use crate::networking::{discovery_reply_with_actions, DISCOVERY_PORT};
    use std::{
        collections::VecDeque,
        fs::{self, File},
        io::{self, Read, Write},
        net::UdpSocket,
        os::{
            fd::AsRawFd,
            unix::{
                fs::PermissionsExt,
                net::{UnixListener, UnixStream},
            },
        },
        sync::{
            mpsc::{self, Receiver, SyncSender},
            Arc, Mutex, TryLockError,
        },
        thread::{self, JoinHandle},
        time::{SystemTime, UNIX_EPOCH},
    };

    const PATH: &str = "/run/sourccey-host/control";
    struct Command {
        data: Vec<u8>,
        issued: Instant,
        stop: bool,
    }
    type Slot = Arc<Mutex<VecDeque<Command>>>;
    pub struct Kiosk {
        worker: JoinHandle<io::Result<()>>,
        samples: SyncSender<Value>,
        commands: Slot,
    }
    impl Kiosk {
        /// Start after the service acquires the robot lock. Both the host and
        /// touchscreen run as the provisioned account in a private runtime dir.
        pub fn start(id: String) -> io::Result<Self> {
            if id.trim().is_empty() || id.len() > 128 {
                return Err(io::Error::other("Invalid robot ID"));
            }
            let dir = fs::symlink_metadata("/run/sourccey-host")?;
            if !dir.is_dir() || dir.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other("Private runtime directory required"));
            }
            let listener = UnixListener::bind(PATH)?;
            fs::set_permissions(PATH, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            let udp = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT))?;
            udp.set_nonblocking(true)?;
            let random = File::open("/dev/urandom")?;
            let (samples, rx) = mpsc::sync_channel(2);
            let commands = Slot::default();
            let tx = commands.clone();
            let worker = thread::Builder::new()
                .name("kiosk".into())
                .spawn(move || serve(id, listener, udp, random, rx, tx))?;
            Ok(Self {
                worker,
                samples,
                commands,
            })
        }
        pub fn sample(&mut self, sample: &Value) {
            let _ = self.samples.try_send(sample.clone());
        }
        /// On supervisor failure the host must disarm and terminate.
        pub fn recv(&mut self) -> io::Result<Option<Vec<u8>>> {
            if self.worker.is_finished() {
                return Err(io::Error::other("Kiosk supervisor exited"));
            }
            let command = match self.commands.try_lock() {
                Ok(mut slot) => slot.pop_front(),
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(_) => return Err(io::Error::other("Kiosk channel failed")),
            };
            match command {
                Some(c) if !c.stop && c.issued.elapsed() >= Duration::from_millis(300) => {
                    Err(io::Error::other("Stale supervisor command"))
                }
                Some(c) => Ok(Some(c.data)),
                None => Ok(None),
            }
        }
    }
    fn enqueue(slot: &Slot, v: Value) -> io::Result<()> {
        let stop = v["actions"] == false || v.get(0).is_some_and(|key| key == "");
        let message = Command {
            data: serde_json::to_vec(&v)?,
            issued: Instant::now(),
            stop,
        };
        let mut command = slot
            .lock()
            .map_err(|_| io::Error::other("Kiosk channel failed"))?;
        if stop {
            command.clear();
        } else if command.len() >= 4 {
            return Err(io::Error::other("Kiosk overloaded"));
        }
        command.push_back(message);
        Ok(())
    }
    fn monotonic() -> io::Result<f64> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writable timespec on the stack.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9)
    }
    fn read_request(mut stream: &UnixStream) -> io::Result<Value> {
        let deadline = Instant::now() + Duration::from_millis(50);
        stream.set_write_timeout(Some(Duration::from_millis(50)))?;
        let mut bytes = [0u8; 4001];
        let mut end = 0;
        while end < bytes.len() && Instant::now() < deadline {
            stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
            let n = stream.read(&mut bytes[end..])?;
            if n == 0 {
                break;
            }
            end += n;
            if bytes[end - 1] == b'\n' {
                return Ok(serde_json::from_slice(&bytes[..end])?);
            }
        }
        Err(io::Error::other("Request too large or incomplete"))
    }
    fn serve(
        id: String,
        listener: UnixListener,
        udp: UdpSocket,
        mut random: File,
        rx: Receiver<Value>,
        commands: Slot,
    ) -> io::Result<()> {
        let mut token = || {
            let mut bytes = [0; 16];
            random
                .read_exact(&mut bytes)
                .expect("session entropy unavailable");
            format!("{:032x}", u128::from_ne_bytes(bytes))
        };
        let mut state = State::new(token());
        let lan = std::env::var("SOURCCEY_NATIVE_LAN").as_deref() == Ok("1");
        let mut poll =
            [listener.as_raw_fd(), if lan { udp.as_raw_fd() } else { -1 }].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        loop {
            // SAFETY: both fds remain open for this thread's lifetime.
            if unsafe { libc::poll(poll.as_mut_ptr(), 2, 50) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            loop {
                match rx.try_recv() {
                    Ok(sample) => state.update(sample),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            if state.needs_stop(monotonic()?) {
                if let Ok((_, Some(stop))) =
                    state.request(&json!({"op":"disarm"}), 0., 0, &mut token)
                {
                    enqueue(&commands, stop)?;
                }
            }
            if poll[0].revents & libc::POLLIN != 0 {
                if let Ok((mut stream, _)) = listener.accept() {
                    if let Ok(r) = read_request(&stream) {
                        let millis = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_err(io::Error::other)?
                            .as_millis() as i64;
                        let reply = match state.request(&r, monotonic()?, millis, &mut token) {
                            Ok((data, packet)) => {
                                if let Some(packet) = packet {
                                    enqueue(&commands, packet)?;
                                }
                                json!({"data":data})
                            }
                            Err(error) => json!({"error":error}),
                        };
                        if writeln!(stream, "{reply}").is_err() && r["op"] == "remote" {
                            // An abandoned start must not leave a robot armed.
                            if let Ok((_, Some(stop))) =
                                state.request(&json!({"op":"disarm"}), 0., 0, &mut token)
                            {
                                enqueue(&commands, stop)?;
                            }
                        }
                    }
                }
            }
            if poll[1].revents & libc::POLLIN != 0 {
                let mut buf = [0; 128];
                if let Ok((n, peer)) = udp.recv_from(&mut buf) {
                    let now = monotonic()?;
                    if let Some(reply) = discovery_reply_with_actions(
                        &buf[..n],
                        &id,
                        env!("CARGO_PKG_VERSION"),
                        state.fresh(now),
                        state.battery(now),
                        state.enabled(now)
                            && std::env::var("SOURCCEY_NATIVE_LAN_CONTROL").as_deref() == Ok("1"),
                    ) {
                        let _ = udp.send_to(&reply, peer);
                    }
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn stop_replaces_pending_presses_even_at_capacity() {
            let q = Slot::default();
            for i in 1..=4 {
                enqueue(&q, json!(["w", 15.3, i, 1, true])).unwrap();
            }
            assert!(enqueue(&q, json!(["w", 15.3, 5, 1, true])).is_err());
            enqueue(&q, json!({"actions":false,"request_id":"stop"})).unwrap();
            let data = q.lock().unwrap();
            assert_eq!(data.len(), 1);
            assert!(data[0].stop);
            assert_eq!(
                serde_json::from_slice::<Value>(&data[0].data).unwrap()["actions"],
                false
            );
        }

        #[test]
        fn accepts_tauri_unix_framing_and_rejects_oversized_or_incomplete_requests() {
            for (data, expected) in [
                (b"{\"op\":\"status\"}\n".to_vec(), true),
                (b"{\"op\":\"remote\"}".to_vec(), false),
                (vec![b'x'; 4002], false),
            ] {
                let (mut writer, reader) = UnixStream::pair().unwrap();
                writer.write_all(&data).unwrap();
                drop(writer);
                assert_eq!(read_request(&reader).is_ok(), expected);
            }
        }
    }
}
