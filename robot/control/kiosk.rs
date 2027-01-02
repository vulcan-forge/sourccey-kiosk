//! Local, opt-in supervisor for a standalone observation host.
//! Only a private Unix socket can request actions, never UDP discovery.
//! The hardware thread has no socket I/O, waits or unbounded command queue.
#[cfg(any(target_os = "linux", test))]
fn installed_host(path: &std::path::Path) -> bool {
    path == std::path::Path::new("/opt/sourccey-host/sourccey-host")
}

pub fn configured_chip() -> Option<i32> {
    std::env::var("SOURCCEY_NATIVE_GPIOCHIP")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|n| (0..=64).contains(n))
}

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

    const SECTIONS: [&str; 9] = [
        "calibration",
        "arms",
        "lift",
        "wheels",
        "imu",
        "battery",
        "audio",
        "lidar",
        "cameras",
    ];
    const PULSE: Duration = Duration::from_millis(1500);
    type Reply = Result<(Value, Option<Value>), &'static str>;

    struct Lease {
        session: String,
        pulse: Instant,
        deadline: Instant,
        sent: bool,
        staggered_arms: bool,
        sound_test: bool,
    }
    impl Lease {
        fn valid(&self, now: Instant) -> bool {
            now < self.pulse && now < self.deadline
        }
    }
    pub(super) type Shared = std::sync::Arc<std::sync::Mutex<Jobs>>;
    // The lock never spans a socket operation, sleep or hardware transaction.
    // Status and preview are separate. Each frame replaces its predecessor.
    #[derive(Default)]
    pub(super) struct Jobs {
        lease: Option<Lease>,
        status: Value,
        results: serde_json::Map<String, Value>,
        preview: Value,
        finished: Option<Instant>,
    }

    impl Jobs {
        #[cfg(test)]
        pub(super) fn expire_for_test(&mut self) {
            self.lease.as_mut().unwrap().pulse = Instant::now();
        }
        pub(super) fn alive(&self, session: &str) -> bool {
            self.lease
                .as_ref()
                .is_some_and(|l| l.session == session && l.sent && l.valid(Instant::now()))
        }
        fn begin(&mut self, r: &Value, session: String, motion_allowed: bool) -> Reply {
            let op = r["op"].as_str().ok_or("Missing operation")?;
            let (job, section) = if op == "qaSection" {
                let s = r["section"]
                    .as_str()
                    .filter(|s| SECTIONS.contains(s))
                    .ok_or("Unknown QA section.")?;
                ("qa", Some(s))
            } else {
                if r.get("section").is_some() {
                    return Err("Use the individual QA operation.");
                }
                (op, None)
            };
            let motion = section.is_none_or(|s| SECTIONS[..4].contains(&s));
            if matches!(job, "homeCalibration" | "homeFull") && r["writeHome"] != true {
                return Err("Explicit local homing request required.");
            }
            if motion && !motion_allowed {
                return Err("Motor maintenance requires the installed Kiosk host.");
            }
            if motion
                && !matches!(
                    job,
                    "untorque" | "captureCalibration" | "inspectCalibration" | "checkHoming"
                )
            {
                if r["poseReady"] != true {
                    return Err("Confirm the calibration pose.");
                }
                if !matches!(job, "calibrate" | "homeCalibration")
                    && (r["motionReady"] != true
                        || (matches!(section, None | Some("calibration"))
                            && r["resetAcknowledged"] != true))
                {
                    return Err("Acknowledge physical movement and range replacement.");
                }
            }
            if job == "qa" {
                if let Some(s) = section {
                    self.results.insert(s.into(), json!({"result":"running"}));
                } else {
                    self.results.clear();
                }
            }
            self.preview = json!({});
            self.status = json!({"job":job,"section":section,"stage":"Preparing hardware","result":"running","error":"","history":[]});
            let now = Instant::now();
            let deadline = now
                + Duration::from_secs(match job {
                    "homeCalibration" | "calibrate" | "captureCalibration"
                    | "inspectCalibration" | "checkHoming" => 120,
                    "untorque" => 10,
                    _ => 600,
                });
            // The torque modal has a single confirmed click, no sustained pulse.
            let once = job == "untorque";
            self.lease = Some(Lease {
                session: session.clone(),
                pulse: if once { deadline } else { now + PULSE },
                deadline,
                sent: once,
                // Only the originally confirmed request may opt in. A later
                // pulse renews consent but cannot change the motion plan.
                sound_test: job == "qa"
                    && matches!(section, None | Some("audio"))
                    && r["soundTest"] == true,
                staggered_arms: job == "homeFull" && r["staggeredArms"] == true,
            });
            let packet =
                once.then(|| json!({"maintenance":job,"section":section,"session":session}));
            Ok((json!({"session":session}), packet))
        }

        fn pulse(&mut self, session: &str, ready: bool) -> Reply {
            let now = Instant::now();
            let lease = self
                .lease
                .as_mut()
                .filter(|l| l.session == session && l.valid(now))
                .ok_or("Maintenance session ended.")?;
            if self.status["job"] == "untorque" {
                return Err("Single operation only.");
            }
            let packet = if !lease.sent {
                if !ready {
                    return Err("Observation session changed.");
                }
                lease.sent = true;
                let mut packet = json!({"maintenance":self.status["job"],"section":self.status["section"],"session":session});
                if lease.sound_test {
                    packet["soundTest"] = json!(true);
                }
                if lease.staggered_arms {
                    packet["staggeredArms"] = json!(true);
                }
                Some(packet)
            } else {
                None
            };
            lease.pulse = now + PULSE;
            Ok((self.preview.clone(), packet))
        }

        fn finish(&mut self, result: &str, error: &str) {
            self.lease = None;
            self.finished = Some(Instant::now());
            self.status["result"] = json!(result);
            if !error.is_empty() {
                self.status["error"] = json!(error);
            }
            self.preview = json!({});
            for (name, entry) in &mut self.results {
                if entry["result"] == "running"
                    || (self.status["job"] == "qa"
                        && self.status["section"] == *name
                        && result != "passed"
                        && entry["result"] == "passed")
                {
                    *entry = json!({"result":if result=="cancelled"{"unknown"}else{result},"reason":self.status["error"]});
                }
            }
        }

        fn cancel(&mut self, reason: &str) -> Option<Value> {
            let cmd = json!({"maintenance":"cancel","session":self.lease.as_ref()?.session});
            self.finish("cancelled", reason);
            Some(cmd)
        }
        pub(super) fn report(&mut self, session: &str, update: Value) {
            // Late progress cannot revive an expired or superseded operation.
            if !self.alive(session) {
                return;
            }
            let short = |key: &str, n: usize| {
                update[key]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(n)
                    .collect::<String>()
            };
            let stage = short("stage", 128);
            let error = short("error", 320);
            if !stage.is_empty() {
                if self.status["stage"] != stage {
                    if let Some(history) = self.status["history"].as_array_mut() {
                        if history.len() >= 128 {
                            history.remove(0);
                        }
                        history.push(json!(stage));
                    }
                }
                self.status["stage"] = json!(stage);
                self.status["detail"] = json!(short("detail", 320));
            }
            if !error.is_empty() {
                self.status["error"] = json!(error);
            }
            self.preview = json!({});
            if self.status["job"] == "qa" {
                if let Some(name) = update["section"].as_str().filter(|s| SECTIONS.contains(s)) {
                    if matches!(
                        update["outcome"].as_str(),
                        Some("running" | "passed" | "failed")
                    ) && (self.status["section"].is_null() || self.status["section"] == name)
                    {
                        self.results.insert(
                            name.into(),
                            json!({"result":update["outcome"],"reason":short("reason",320)}),
                        );
                    }
                }
                if let Some(img) = update["image"].as_str().filter(|x| x.len() <= 96 * 1024) {
                    self.preview = json!({"stage":self.status["stage"],"image":img});
                } else if let Some(points) = update["points"].as_array().filter(|a| {
                    a.len() <= 1024
                        && a.iter().all(|v| {
                            v.as_array()
                                .is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_number))
                        })
                }) {
                    self.preview = json!({"stage":self.status["stage"],"points":points});
                }
            }
            if update["result"] == "inspected" && self.status["job"] == "inspectCalibration" {
                self.finish("inspected", "");
                return;
            }
            if update["result"] == "measured"
                && matches!(
                    self.status["job"].as_str(),
                    Some("captureCalibration" | "inspectCalibration")
                )
            {
                self.finish("measured", "");
                return;
            }
            if let Some(result @ ("passed" | "failed" | "cancelled")) = update["result"].as_str() {
                self.finish(result, &error);
            }
        }
    }
    pub(super) struct State {
        pub(super) jobs: Shared,
        pub(super) motion_allowed: bool,
        pub(super) lift_configured: bool,
        pub(super) paused: bool,
        sample_taken: Instant,
        last_finished: Option<Instant>,
        pub(super) prompt: Option<(String, Instant)>,
        epoch: String,
        session: Option<String>,
        pending: Option<(String, Instant)>,
        sample: Value,
        press: Press,
    }

    impl State {
        pub(super) fn new(epoch: String) -> Self {
            Self {
                jobs: Shared::default(),
                motion_allowed: false,
                lift_configured: false,
                paused: false,
                sample_taken: Instant::now(),
                last_finished: None,
                prompt: None,
                epoch,
                session: None,
                pending: None,
                sample: json!({}),
                press: Press::default(),
            }
        }

        #[cfg(test)]
        pub(super) fn update(&mut self, sample: Value) {
            self.update_at(sample, Instant::now());
        }
        pub(super) fn update_at(&mut self, sample: Value, taken: Instant) {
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
            self.sample_taken = taken;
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

        fn observing(&self, now: f64) -> bool {
            !self.paused
                && self.fresh(now)
                && self.session.is_none()
                && self.pending.is_none()
                && self.sample["control"]["actions_enabled"] == false
                && self.sample["control"]["owner"].is_null()
                && (self.sample["control"]["drivers"].is_null()
                    || self.sample["control"]["drivers"] == json!({}))
        }
        pub(super) fn can_prompt(&self, now: f64) -> bool {
            self.observing(now) && self.jobs.lock().is_ok_and(|j| j.lease.is_none())
        }
        pub(super) fn expire(&mut self, token: impl FnOnce() -> String) -> Option<Value> {
            let mut jobs = self.jobs.lock().expect("maintenance state unavailable");
            if jobs
                .lease
                .as_ref()
                .is_some_and(|l| !l.valid(Instant::now()))
            {
                self.epoch = token();
                return jobs.cancel("Screen disconnected or operation timed out.");
            }
            None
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
            if op == "calibration" {
                let home = std::env::var_os("HOME").ok_or("No kiosk home")?;
                let root =
                    std::path::PathBuf::from(home).join(".local/share/sourccey/calibration/robots");
                return Ok((
                    crate::calibration::profile::Profile::inspect(
                        &root,
                        r["include_values"] == true,
                    ),
                    None,
                ));
            }
            let shared = self.jobs.clone();
            let mut jobs = shared.lock().map_err(|_| "Maintenance state unavailable")?;
            let running = jobs.lease.is_some();
            if self.last_finished != jobs.finished {
                // An epoch visible during maintenance is never an authorization
                // to arm after it. Confirm again against the post-job status.
                self.epoch = token();
                self.last_finished = jobs.finished;
            }
            let fresh = self.fresh(now) && jobs.finished.is_none_or(|t| self.sample_taken > t);
            let ready = self.observing(now) && fresh;
            if running && !matches!(op, "status" | "maintenancePulse" | "stop" | "disarm") {
                return Err("Maintenance is active.");
            }
            if self.paused && !matches!(op, "status" | "stop" | "disarm") {
                return Err("Robot software update in progress.");
            }
            match op {
                "pause_update" => {
                    if !ready || r["epoch"] != self.epoch {
                        return Err("Stop actions and verify current status first.");
                    }
                    self.paused = true;
                    self.epoch = token();
                    self.prompt = None;
                    Ok((json!({"paused":true}), None))
                }
                "maintenancePulse" => {
                    jobs.pulse(r["session"].as_str().ok_or("Missing session")?, ready)
                }
                "qa" | "qaSection" | "calibrate" | "full" | "untorque" | "captureCalibration"
                | "checkHoming" | "inspectCalibration" | "homeCalibration" | "homeFull" => {
                    if !ready || r["confirmed"] != true || r["epoch"] != self.epoch {
                        return Err("Confirm the current session with actions off.");
                    }
                    if !self.lift_configured
                        && (matches!(op, "full" | "homeFull" | "qa")
                            || (op == "qaSection"
                                && matches!(
                                    r["section"].as_str(),
                                    Some("calibration" | "lift" | "wheels")
                                )))
                    {
                        return Err("Verify and configure the lift and wheel GPIO chip first.");
                    }
                    let out = jobs.begin(r, token(), self.motion_allowed)?;
                    self.epoch = token();
                    self.prompt = None;
                    Ok(out)
                }
                "status" => {
                    let stopping =
                        self.paused || (self.pending.is_some() && self.session.is_none());
                    let mode = if running {
                        jobs.status["job"].as_str().unwrap_or("maintenance")
                    } else if stopping && !self.paused {
                        "disarming"
                    } else if self.session.is_some() {
                        "remote"
                    } else {
                        "observe"
                    };
                    let message = if self.paused {
                        "Software update pending."
                    } else if !running
                        && jobs.status["job"] == "untorque"
                        && jobs.status["result"] == "failed"
                    {
                        jobs.status["error"]
                            .as_str()
                            .unwrap_or("Torque release failed.")
                    } else if !fresh {
                        "Waiting for hardware."
                    } else if self.pending.is_some() {
                        ""
                    } else {
                        self.sample["control"]["error"].as_str().unwrap_or("")
                    };
                    Ok((
                        json!({"protocol":1,"epoch":self.epoch,"mode":mode,"stopping":stopping,
                            "message":message,"sample":if fresh{self.sample.clone()}else{json!({})},
                            "homing_calibration":self.motion_allowed,"passive_calibration":true,"lift_configured":self.lift_configured,"maintenance_available":!self.paused,"maintenance_handoff":true,
                            "untorque_available":ready && !running && self.motion_allowed,
                            "maintenance":jobs.status,"qa_sections":SECTIONS,"qa_results":jobs.results,
                            "pair_prompt":self.prompt.as_ref().filter(|(_,until)|ready && !running && Instant::now()<*until).map(|(s,_)|s),
                            "runtime":{"version":env!("CARGO_PKG_VERSION"),"implementation":"native"}
                        }),
                        None,
                    ))
                }
                "disarm" | "stop" => {
                    if let Some(lease) = jobs.lease.as_ref() {
                        if op == "stop"
                            && if let Some(session) = r.get("session") {
                                *session != lease.session
                            } else {
                                r["epoch"] != self.epoch
                            }
                        {
                            return Err("Maintenance session changed.");
                        }
                        self.epoch = token();
                        return Ok((json!({}), jobs.cancel("Cancelled by operator.")));
                    }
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
                    if !ready {
                        return Err("Wait for fresh observations with actions off.");
                    }
                    if op == "observe" {
                        return Ok((json!({}), None));
                    }
                    let mut selected = Vec::<String>::new();
                    if let Some(request) = r.get("studioParts") {
                        let profile = &self.sample["capabilities"]["connector"];
                        if profile["version"] != 1
                            || profile["boot"].as_str().is_none()
                            || profile["boot"] != r["studioBoot"]
                        {
                            return Err("Robot changed. Review Studio access again.");
                        }
                        selected = serde_json::from_value(request.clone())
                            .map_err(|_| "Invalid Studio selection")?;
                        crate::networking::connector::grants(&selected)?;
                        if !selected.is_empty()
                            && (self.sample["control"]["studio_enabled"] != true
                                || selected.iter().any(|part| {
                                    !profile["parts"]
                                        .as_array()
                                        .is_some_and(|all| all.iter().any(|p| p == part))
                                }))
                        {
                            return Err("Studio control disabled or part unavailable.");
                        }
                    }
                    self.prompt = None;
                    jobs.status = Value::Null;
                    let mut packet = self.transition(true, &mut token);
                    if !selected.is_empty() {
                        packet["studio_parts"] = json!(selected);
                    }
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

#[cfg(any(target_os = "linux", test))]
mod pairing {
    use super::*;
    use std::{
        collections::VecDeque,
        net::{IpAddr, Ipv4Addr},
    };
    #[derive(Default)]
    pub(super) struct Prompts {
        offers: VecDeque<(String, IpAddr, Instant)>,
        last: Option<Instant>,
    }
    pub(super) fn matches(api: &str, peer: IpAddr) -> bool {
        let IpAddr::V4(ip) = peer else { return false };
        if !(ip.is_private() || ip.is_loopback() || ip.is_link_local()) {
            return false;
        }
        let url = api
            .strip_prefix("https://")
            .or_else(|| api.strip_prefix("http://"))
            .unwrap_or(api);
        let url = url.strip_suffix('/').unwrap_or(url);
        let host = if let Some((host, port)) = url.split_once(':') {
            if port.parse::<u16>().is_err() {
                return false;
            }
            host
        } else {
            url
        };
        host.parse::<Ipv4Addr>() == Ok(ip)
    }
    impl Prompts {
        pub(super) fn offer(&mut self, peer: IpAddr, nonce: String, now: Instant) -> String {
            self.offers.retain(|(_, _, expiry)| now < *expiry);
            if self.offers.len() >= 12 {
                self.offers.pop_front();
            }
            self.offers
                .push_back((nonce.clone(), peer, now + Duration::from_secs(120)));
            nonce
        }
        pub(super) fn consume(&mut self, peer: IpAddr, nonce: &str, now: Instant) -> bool {
            if self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(15))
                || !self
                    .offers
                    .iter()
                    .any(|(s, p, expiry)| *p == peer && nonce == s && now < *expiry)
            {
                return false;
            }
            self.offers.clear();
            self.last = Some(now);
            true
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn allowed(peer: IpAddr) -> bool {
        use std::{fs::File, io::Read, path::PathBuf};
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return false;
        };
        let settings = home.join(".config/sourccey-kiosk");
        let read = |name: &str| -> Option<Value> {
            let file = File::open(settings.join(name)).ok()?;
            if !file.metadata().ok()?.is_file() {
                return None;
            }
            serde_json::from_reader(file.take(8192)).ok()
        };
        read("environment.json") == Some(json!("local"))
            && read("custom-environment.json")
                .is_some_and(|value| value["api"].as_str().is_some_and(|s| matches(s, peer)))
            && matches!(
                home.join(".local/share/sourccey/pairing/local/vulcan_app_credentials.json")
                    .try_exists(),
                Ok(false)
            )
    }
}
#[cfg(target_os = "linux")]
pub use linux::{Kiosk, Samples};

#[cfg(test)]
mod tests {
    use super::{station::State, *};

    fn watching() -> State {
        let mut s = State::new("first".into());
        s.update(sample(false));
        s
    }
    fn qa(section: &str) -> Value {
        json!({"op":"qaSection","epoch":"first","confirmed":true,"section":section})
    }
    fn pulse() -> Value {
        json!({"op":"maintenancePulse","session":"new"})
    }
    #[test]
    fn qa_starts_once_after_pulse_and_preserves_results_without_status_frames() {
        let mut s = watching();
        assert!(s.can_prompt(10.));
        assert!(s.request(&qa("fake"), 10., 0, token).is_err());
        assert!(s.request(&qa("lidar"), 10., 0, token).unwrap().1.is_none());
        assert!(!s.can_prompt(10.));
        assert!(!s.jobs.lock().unwrap().alive("new"));
        assert!(s.request(&arm(), 10., 0, token).is_err());
        assert!(s
            .request(
                &json!({"op":"maintenancePulse","session":"old"}),
                10.,
                0,
                token
            )
            .is_err());
        let cmd = s.request(&pulse(), 10., 0, token).unwrap().1.unwrap();
        assert_eq!(
            cmd,
            json!({"maintenance":"qa","section":"lidar","session":"new"})
        );
        let points = json!([[12.0, 1.2]]);
        {
            let mut j = s.jobs.lock().unwrap();
            assert!(j.alive("new"));
            j.report("old", json!({"result":"passed"}));
            assert!(j.alive("new"));
            j.report(
                "new",
                json!({"stage":"Scanning","points":points,"section":"lidar","outcome":"running"}),
            );
        }
        let (frame, cmd) = s.request(&pulse(), 10., 0, token).unwrap();
        assert_eq!(frame["points"], points);
        assert!(cmd.is_none());
        let status = json!({"op":"status"});
        let view = s.request(&status, 10., 0, token).unwrap().0;
        assert_eq!(view["mode"], "qa");
        assert!(!view.to_string().contains("points"));
        s.jobs.lock().unwrap().report(
            "new",
            json!({"section":"lidar","outcome":"passed","stage":"Complete","result":"passed"}),
        );
        assert!(s.request(&pulse(), 10., 0, token).is_err());
        let view = s.request(&status, 10., 0, token).unwrap().0;
        assert_eq!(view["qa_results"]["lidar"]["result"], "passed");
        assert_eq!(
            view["maintenance"]["history"],
            json!(["Scanning", "Complete"])
        );
        assert_eq!(view["sample"], json!({}));
        assert!(!s.jobs.lock().unwrap().alive("new"));
    }
    #[test]
    fn homing_check_needs_live_session_but_no_write_or_motion_consent() {
        let mut s = watching();
        s.motion_allowed = true;
        s.lift_configured = true;
        let mut r = json!({"op":"checkHoming","epoch":"stale","confirmed":true});
        assert!(s.request(&r, 10., 0, token).is_err());
        r["epoch"] = json!("first");
        assert!(s.request(&r, 10., 0, token).unwrap().1.is_none());
        assert_eq!(
            s.request(&pulse(), 10., 0, token).unwrap().1.unwrap()["maintenance"],
            "checkHoming"
        );
    }
    #[test]
    fn home_writes_require_explicit_local_request_and_powered_consent_is_separate() {
        for op in ["homeCalibration", "homeFull"] {
            let mut s = watching();
            s.motion_allowed = true;
            s.lift_configured = true;
            let mut r = json!({"op":op,"epoch":"first","confirmed":true,"poseReady":true});
            assert!(s.request(&r, 10., 0, token).is_err());
            r["writeHome"] = json!(true);
            if op == "homeFull" {
                assert!(s.request(&r, 10., 0, token).is_err());
                r["motionReady"] = json!(true);
                r["resetAcknowledged"] = json!(true);
            }
            assert!(s.request(&r, 10., 0, token).unwrap().1.is_none());
            assert_eq!(
                s.request(&pulse(), 10., 0, token).unwrap().1.unwrap()["maintenance"],
                op
            );
        }
    }
    #[test]
    fn staggered_arms_require_initial_home_full_consent() {
        let request = json!({"op":"homeFull","epoch":"first","confirmed":true,"poseReady":true,
            "writeHome":true,"motionReady":true,"resetAcknowledged":true,"staggeredArms":true});
        let ready = || {
            let mut s = watching();
            s.motion_allowed = true;
            s.lift_configured = true;
            s
        };
        for key in [
            "confirmed",
            "poseReady",
            "writeHome",
            "motionReady",
            "resetAcknowledged",
        ] {
            let mut missing = request.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(ready().request(&missing, 10., 0, token).is_err());
        }
        for (op, opt_in) in [
            ("homeFull", true),
            ("homeFull", false),
            ("full", true),
            ("qa", true),
        ] {
            let mut s = ready();
            let mut start = request.clone();
            start["op"] = json!(op);
            if !opt_in {
                start.as_object_mut().unwrap().remove("staggeredArms");
            }
            assert!(s.request(&start, 10., 0, token).unwrap().1.is_none());
            let mut heartbeat = pulse();
            heartbeat["staggeredArms"] = json!(!opt_in);
            let packet = s.request(&heartbeat, 10., 0, token).unwrap().1.unwrap();
            assert_eq!(packet["staggeredArms"] == true, op == "homeFull" && opt_in);
            assert!(s.request(&pulse(), 10., 0, token).unwrap().1.is_none());
        }
    }
    #[test]
    fn audio_capture_requires_initial_consent() {
        for (section, opt_in) in [("audio", true), ("audio", false), ("imu", true)] {
            let mut s = watching();
            let mut start = qa(section);
            start["soundTest"] = json!(opt_in);
            s.request(&start, 10., 0, token).unwrap();
            let mut heartbeat = pulse();
            heartbeat["soundTest"] = json!(!opt_in);
            let packet = s.request(&heartbeat, 10., 0, token).unwrap().1.unwrap();
            assert_eq!(packet["soundTest"] == true, section == "audio" && opt_in);
        }
    }
    #[test]
    fn passive_measurement_never_promotes_to_a_powered_job() {
        for (op, result) in [
            ("captureCalibration", "measured"),
            ("inspectCalibration", "measured"),
            ("inspectCalibration", "inspected"),
        ] {
            let mut s = watching();
            s.motion_allowed = true;
            let req = json!({"op":op,"epoch":"first","confirmed":true});
            assert!(s.request(&req, 10., 0, token).unwrap().1.is_none());
            let packet = s.request(&pulse(), 10., 0, token).unwrap().1.unwrap();
            assert_eq!(packet["maintenance"], op);
            let mut jobs = s.jobs.lock().unwrap();
            jobs.report(
                "new",
                json!({"result":result,"stage":"Inspection complete","detail":"3813 ticks"}),
            );
            jobs.report("new", json!({"result":"passed"}));
            assert!(!jobs.alive("new"));
            drop(jobs);
            let status = s.request(&json!({"op":"status"}), 10., 0, token).unwrap().0;
            assert_eq!(status["maintenance"]["result"], result);
            assert_eq!(status["maintenance"]["detail"], "3813 ticks");
        }
    }

    #[test]
    fn installed_host_can_calibrate_without_powered_gpio() {
        assert!(!installed_host(std::path::Path::new(
            "/opt/sourccey-host/sourccey-host-trial"
        )));
        let mut s = watching();
        s.motion_allowed = installed_host(std::path::Path::new("/opt/sourccey-host/sourccey-host"));
        let mut req = json!({"op":"full","epoch":"first","confirmed":true,"poseReady":true,"motionReady":true,"resetAcknowledged":true});
        assert!(s.request(&req, 10., 0, token).is_err());
        req["op"] = json!("calibrate");
        assert!(s.request(&req, 10., 0, token).unwrap().1.is_none());
        assert!(s.request(&pulse(), 10., 0, token).unwrap().1.is_some());
    }

    #[test]
    fn motion_acknowledgements_and_cancel_fences() {
        let mut s = watching();
        let mut q = qa("calibration");
        q["poseReady"] = json!(true);
        q["motionReady"] = json!(true);
        q["resetAcknowledged"] = json!(true);
        assert!(s.request(&q, 10., 0, token).is_err());
        s.motion_allowed = true;
        s.lift_configured = true;
        for key in [
            "poseReady",
            "motionReady",
            "resetAcknowledged",
            "confirmed",
            "epoch",
        ] {
            let mut invalid = q.clone();
            invalid[key] = json!(false);
            assert!(s.request(&invalid, 10., 0, token).is_err());
        }
        assert!(s.request(&q, 10., 0, token).unwrap().1.is_none());
        assert!(s.request(&pulse(), 10., 0, token).unwrap().1.is_some());
        assert!(s
            .request(&json!({"op":"stop","session":"old"}), 10., 0, token)
            .is_err());
        assert_eq!(
            s.request(&json!({"op":"stop","session":"new"}), 10., 0, token)
                .unwrap()
                .1,
            Some(json!({"maintenance":"cancel","session":"new"}))
        );
        s.jobs
            .lock()
            .unwrap()
            .report("new", json!({"result":"passed"}));
        assert_eq!(
            s.request(&json!({"op":"status"}), 10., 0, token).unwrap().0["maintenance"]["result"],
            "cancelled"
        );
    }
    #[test]
    fn expiry_never_restarts_mutating_job() {
        let mut s = watching();
        s.motion_allowed = true;
        let release = json!({"op":"untorque","epoch":"first","confirmed":true});
        let m = s.request(&release, 10., 0, token).unwrap().1.unwrap();
        assert_eq!(m["maintenance"], "untorque");
        assert!(s.jobs.lock().unwrap().alive("new"));
        assert!(s.request(&pulse(), 10., 0, token).is_err());
        s.jobs.lock().unwrap().expire_for_test();
        assert!(!s.jobs.lock().unwrap().alive("new"));
        assert_eq!(s.expire(token).unwrap()["maintenance"], "cancel");
        assert!(s.expire(token).is_none());
        assert!(s.request(&release, 10., 0, token).is_err());
        let mut s = watching();
        s.request(&qa("imu"), 10., 0, token).unwrap();
        s.jobs.lock().unwrap().expire_for_test();
        assert!(s.request(&pulse(), 10., 0, token).is_err());
        assert_eq!(s.expire(token).unwrap()["maintenance"], "cancel");
    }
    #[test]
    fn update_pause_requires_observation_and_prevents_rearm() {
        let mut s = watching();
        let req = json!({"op":"pause_update","epoch":"first"});
        assert!(armed().request(&req, 10., 0, token).is_err());
        assert!(s.request(&req, 13., 0, token).is_err());
        assert_eq!(
            s.request(&req, 10., 0, token).unwrap().0,
            json!({"paused":true})
        );
        assert!(s
            .request(
                &json!({"op":"remote","epoch":"new","confirmed":true}),
                10.,
                0,
                token
            )
            .is_err());
        assert!(s.request(&qa("imu"), 10., 0, token).is_err());
    }
    #[test]
    fn udp_pair_prompts_are_one_use_for_the_selected_local_api_only() {
        let ip = "192.168.2.5".parse().unwrap();
        let other = "192.168.2.6".parse().unwrap();
        assert!(pairing::matches("http://192.168.2.5:81/", ip));
        assert!(!pairing::matches("https://192.168.2.5", other));
        assert!(!pairing::matches("http://192.168.2.5@host", ip));
        assert!(!pairing::matches(
            "https://8.8.8.8",
            "8.8.8.8".parse().unwrap()
        ));
        let mut p = pairing::Prompts::default();
        let now = Instant::now();
        let nonce = p.offer(ip, "a".into(), now);
        assert!(!p.consume(other, &nonce, now));
        assert!(p.consume(ip, &nonce, now));
        assert!(!p.consume(ip, &nonce, now + Duration::from_secs(16)));
        let nonce = p.offer(ip, "b".into(), now);
        assert!(!p.consume(ip, &nonce, now));
        assert!(!p.consume(ip, &nonce, now + Duration::from_secs(120)));
    }
    #[test]
    fn handoff_rechecks_ownership_and_rejects_missing_or_stale_observations() {
        for control in [
            json!({}),
            json!({"actions_enabled":true}),
            json!({"actions_enabled":false,"owner":"lan"}),
            json!({"actions_enabled":false,"drivers":{"base":"cloud"}}),
        ] {
            let mut s = watching();
            let mut busy = sample(false);
            busy["control"] = control;
            s.update(busy.clone());
            assert!(s.request(&qa("imu"), 10., 0, token).is_err());
            assert!(!s.can_prompt(10.));
            s.update(sample(false));
            assert!(s.request(&qa("imu"), 13., 0, token).is_err());
            s.request(&qa("imu"), 10., 0, token).unwrap();
            s.update(busy);
            assert!(s.request(&pulse(), 10., 0, token).is_err());
            assert!(!s.jobs.lock().unwrap().alive("new"));
        }
    }

    #[test]
    fn camera_frames_stay_private_and_late_completion_cannot_override_cancel() {
        let mut s = watching();
        s.request(&qa("cameras"), 10., 0, token).unwrap();
        s.request(&pulse(), 10., 0, token).unwrap();
        s.jobs.lock().unwrap().report(
            "new",
            json!({"image":"frame-private","stage":"Camera preview"}),
        );
        let invalid = json!({"op":"maintenancePulse","session":"old"});
        assert!(s.request(&invalid, 10., 0, token).is_err());
        let status = json!({"op":"status"});
        assert!(!s
            .request(&status, 10., 0, token)
            .unwrap()
            .0
            .to_string()
            .contains("frame-private"));
        assert_eq!(
            s.request(&pulse(), 10., 0, token).unwrap().0["image"],
            "frame-private"
        );
        s.jobs.lock().unwrap().expire_for_test();
        s.jobs
            .lock()
            .unwrap()
            .report("new", json!({"result":"passed"}));
        assert!(s.expire(token).is_some());
        assert!(s.request(&pulse(), 10., 0, token).is_err());
        let status = s.request(&status, 10., 0, token).unwrap().0;
        assert_eq!(status["maintenance"]["result"], "cancelled");
        assert_eq!(status["qa_results"]["cameras"]["result"], "unknown");
    }

    #[test]
    fn individual_qa_preserves_other_results_but_requires_new_disarmed_sample() {
        let mut s = watching();
        s.request(&qa("imu"), 10., 0, token).unwrap();
        s.request(&pulse(), 10., 0, token).unwrap();
        let stale = Instant::now();
        s.jobs
            .lock()
            .unwrap()
            .report("new", json!({"stage":"Complete","result":"passed"}));
        let mut req = qa("battery");
        req["epoch"] = json!("new");
        s.update_at(sample(false), stale);
        assert!(s.request(&req, 10., 0, token).is_err());
        s.update(sample(false));
        s.request(&req, 10., 0, token).unwrap();
        let status = s.request(&json!({"op":"status"}), 10., 0, token).unwrap().0;
        assert_eq!(status["qa_results"]["imu"]["result"], "passed");
        assert_eq!(status["qa_results"]["battery"]["result"], "running");
    }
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
    fn grants_require_current_boot_and_an_enabled_transport() {
        let mut s = State::new("first".into());
        let mut frame = sample(false);
        frame["capabilities"] =
            json!({"connector":{"version":1,"boot":"b","parts":["base","lift"]}});
        let mut req = arm();
        req["studioParts"] = json!(["base"]);
        req["studioBoot"] = json!("b");
        s.update(frame.clone());
        assert!(s.request(&req, 10., 0, token).is_err());
        frame["control"]["studio_enabled"] = json!(true);
        s.update(frame);
        for bad in [
            json!(["base", "base"]),
            json!(["left"]),
            json!(["other"]),
            json!(1),
        ] {
            req["studioParts"] = bad;
            assert!(s.request(&req, 10., 0, token).is_err());
        }
        req["studioParts"] = json!(["base"]);
        req["studioBoot"] = json!("old");
        assert!(s.request(&req, 10., 0, token).is_err());
        req["studioBoot"] = json!("b");
        let packet = s.request(&req, 10., 0, token).unwrap().1.unwrap();
        assert_eq!(packet["studio_parts"], json!(["base"]));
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
    use super::{
        station::{Shared, State},
        *,
    };
    use crate::lan::wake::Wake;
    use crate::networking::{discovery_reply_versioned, DISCOVERY_PORT};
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
    pub struct Samples(SyncSender<(Value, Instant)>);
    impl Samples {
        pub fn submit(&self, sample: Value) -> bool {
            // Preserve sample age across the observation publisher's bounded
            // queue. A pre-job snapshot arriving late cannot admit a new job.
            let (Ok(now), Some(at)) = (monotonic(), sample["at"].as_f64()) else {
                return false;
            };
            if !(0.0..2.0).contains(&(now - at)) {
                return false;
            }
            let taken = Instant::now() - Duration::from_secs_f64(now - at);
            self.0.try_send((sample, taken)).is_ok()
        }
    }
    struct Queue {
        pending: Mutex<VecDeque<Command>>,
        wake: Wake,
    }
    impl Queue {
        fn open() -> io::Result<Arc<Self>> {
            Ok(Arc::new(Self {
                pending: Mutex::new(VecDeque::with_capacity(4)),
                wake: Wake::new()?,
            }))
        }
    }
    type Slot = Arc<Queue>;
    pub struct Kiosk {
        worker: JoinHandle<io::Result<()>>,
        samples: SyncSender<(Value, Instant)>,
        jobs: Shared,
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
            let commands = Queue::open()?;
            let tx = commands.clone();
            let jobs = Shared::default();
            let ui_jobs = jobs.clone();
            let worker = thread::Builder::new()
                .name("kiosk".into())
                .spawn(move || serve(id, listener, udp, random, rx, tx, ui_jobs))?;
            Ok(Self {
                worker,
                samples,
                jobs,
                commands,
            })
        }
        pub fn publisher(&self) -> Samples {
            Samples(self.samples.clone())
        }
        pub fn wake(&self) -> Wake {
            self.commands.wake.clone()
        }
        pub fn maintenance_alive(&self, session: &str) -> bool {
            !self.worker.is_finished() && self.jobs.lock().is_ok_and(|j| j.alive(session))
        }
        pub fn report(&self, session: &str, update: Value) {
            if let Ok(mut j) = self.jobs.lock() {
                j.report(session, update)
            }
        }
        /// On supervisor failure the host must disarm and terminate.
        pub fn recv(&mut self) -> io::Result<Option<Vec<u8>>> {
            if self.worker.is_finished() {
                return Err(io::Error::other("Kiosk supervisor exited"));
            }
            let command = match self.commands.pending.try_lock() {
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
        let stop = v["actions"] == false
            || v["maintenance"] == "cancel"
            || v.get(0).is_some_and(|key| key == "");
        let message = Command {
            data: serde_json::to_vec(&v)?,
            issued: Instant::now(),
            stop,
        };
        let mut command = slot
            .pending
            .lock()
            .map_err(|_| io::Error::other("Kiosk channel failed"))?;
        if stop {
            command.clear();
        } else if command.len() >= 4 {
            return Err(io::Error::other("Kiosk overloaded"));
        }
        command.push_back(message);
        drop(command);
        slot.wake.notify();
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
        rx: Receiver<(Value, Instant)>,
        commands: Slot,
        jobs: Shared,
    ) -> io::Result<()> {
        // The firmware belongs to the installed package, not this independently
        // cached host binary. A missing package must never imply a release.
        let firmware =
            fs::read_to_string("/usr/lib/sourccey-kiosk/firmware-version").unwrap_or_default();
        let firmware = firmware.trim();
        let firmware = if firmware.len() <= 40
            && firmware
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            firmware
        } else {
            ""
        };
        let mut token = || {
            let mut bytes = [0; 16];
            random
                .read_exact(&mut bytes)
                .expect("session entropy unavailable");
            format!("{:032x}", u128::from_ne_bytes(bytes))
        };
        let mut state = State::new(token());
        let mut prompts = super::pairing::Prompts::default();
        state.jobs = jobs;
        // Only the provisioned host serves local motor jobs. Trial binaries remain passive.
        state.motion_allowed =
            std::env::current_exe().is_ok_and(|path| super::installed_host(&path));
        state.lift_configured = super::configured_chip().is_some();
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
                    Ok((sample, taken)) => state.update_at(sample, taken),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            if let Some(cancel) = state.expire(&mut token) {
                enqueue(&commands, cancel)?;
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
                        if writeln!(stream, "{reply}").is_err()
                            && reply.get("data").is_some()
                            && matches!(
                                r["op"].as_str(),
                                Some(
                                    "remote"
                                        | "untorque"
                                        | "calibrate"
                                        | "captureCalibration"
                                        | "inspectCalibration"
                                        | "checkHoming"
                                        | "homeCalibration"
                                        | "homeFull"
                                        | "full"
                                        | "qa"
                                        | "qaSection"
                                        | "maintenancePulse"
                                )
                            )
                        {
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
                    if let Some(request) = buf[..n].strip_prefix(b"SOURCCEY_SHOW_PAIR_CODE_V1 ") {
                        if let Ok(nonce) = std::str::from_utf8(request) {
                            if state.can_prompt(now)
                                && super::pairing::allowed(peer.ip())
                                && prompts.consume(peer.ip(), nonce, Instant::now())
                            {
                                state.prompt =
                                    Some((token(), Instant::now() + Duration::from_secs(5)));
                            }
                        }
                        continue;
                    }
                    if let Some(mut reply) = discovery_reply_versioned(
                        &buf[..n],
                        &id,
                        firmware,
                        env!("CARGO_PKG_VERSION"),
                        state.fresh(now),
                        state.battery(now),
                        state.enabled(now)
                            && std::env::var("SOURCCEY_NATIVE_LAN_CONTROL").as_deref() == Ok("1"),
                    ) {
                        if state.can_prompt(now) && super::pairing::allowed(peer.ip()) {
                            let mut discovery: Value = serde_json::from_slice(&reply)?;
                            discovery["pair_prompt_token"] =
                                json!(prompts.offer(peer.ip(), token(), Instant::now()));
                            let candidate = serde_json::to_vec(&discovery)?;
                            if candidate.len() <= 1400 {
                                reply = candidate;
                            }
                        }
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
            let q = Queue::open().unwrap();
            for i in 1..=4 {
                enqueue(&q, json!(["w", 15.3, i, 1, true])).unwrap();
            }
            assert!(enqueue(&q, json!(["w", 15.3, 5, 1, true])).is_err());
            enqueue(&q, json!({"actions":false,"request_id":"stop"})).unwrap();
            let data = q.pending.lock().unwrap();
            assert_eq!(data.len(), 1);
            assert!(data[0].stop);
            assert_eq!(
                serde_json::from_slice::<Value>(&data[0].data).unwrap()["actions"],
                false
            );
        }

        #[test]
        fn accepts_kiosk_unix_framing_and_rejects_oversized_or_incomplete_requests() {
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
