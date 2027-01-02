//! Validate host observations before exposing controls. The connector may
//! narrow our fixed hardware catalog but can never add a new command.
use super::{json, text, Value};

pub(super) const PARTS: [(&str, &str); 4] = [
    ("base", "Base"),
    ("lift", "Lift"),
    ("left", "Left arm"),
    ("right", "Right arm"),
];

pub(super) fn current(s: &Value) -> bool {
    s["protocol"] == 1 && !text(&s["epoch"]).is_empty()
}

pub(super) fn caps(s: &Value) -> &Value {
    &s["sample"]["capabilities"]
}
pub(super) fn control(s: &Value) -> &Value {
    &s["sample"]["control"]
}
pub(super) fn native(s: &Value) -> bool {
    s["runtime"]["implementation"] == "native"
}
pub(super) fn running(s: &Value) -> bool {
    s["maintenance"]["result"] == "running"
}

pub(super) fn drivers(s: &Value) -> bool {
    let d = &control(s)["drivers"];
    !(d.is_null() || d.as_object().is_some_and(|m| m.is_empty()))
}

fn observing(s: &Value) -> bool {
    let c = control(s);
    s["mode"] == "observe" && c["actions_enabled"] == false && c["owner"].is_null() && !drivers(s)
}

pub(super) fn actions(s: &Value) -> bool {
    s["mode"] == "remote" && control(s)["actions_enabled"] == true
}

pub(super) fn parts(s: &Value) -> Option<Vec<&'static str>> {
    let Some(p) = caps(s).get("connector") else {
        return Some(PARTS.iter().map(|&(k, _)| k).collect());
    };
    if p.as_object()?.len() != 5 || p["version"] != 1 {
        return None;
    }
    for id in ["device", "boot", "revision"] {
        let id = p[id].as_str()?;
        if !(1..=96).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
    }
    let mut list = Vec::new();
    for key in p["parts"].as_array()? {
        let &(known, _) = PARTS.iter().find(|(k, _)| *k == key)?;
        if list.contains(&known) {
            return None;
        }
        list.push(known);
    }
    Some(list)
}

pub(super) fn studio_state(s: &Value, key: &str) -> &'static str {
    let c = control(s);
    let cap = caps(s);
    if s["sample"]["pid"].as_u64().unwrap_or_default() == 0
        || !(s["mode"] == "observe" || s["mode"] == "remote")
    {
        return "Offline";
    }
    let owner = c["drivers"][key]
        .as_str()
        .unwrap_or_else(|| text(&c["owner"]));
    match owner {
        "kiosk" => return "Kiosk",
        "cloud" => return "Cloud",
        "" | "lan" => (),
        _ => return "In use",
    }
    if c["actions_enabled"] != true
        || (cap.get("connector").is_some()
            && (cap["command_expiry"] != true
                || cap["stop_motion"] != true
                || c.get("studio_parts").is_some_and(|v| !contains(v, key))))
    {
        return "Observe only";
    }
    let ready = match key {
        "base" => cap["base_ready"] == true,
        "lift" => cap["lift_ready"] == true,
        _ => cap["arms"][key]["ready"] == true && cap["joint_units"] == "normalized",
    };
    if !ready {
        "Unavailable"
    } else if owner == "lan" {
        "Studio"
    } else {
        "Ready"
    }
}

pub(super) fn travel_report(s: &Value) -> String {
    s["sample"]["motors"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, motor)| {
            let fault = &motor["outside_travel"];
            Some(format!(
                "{} · {} ticks (saved {}–{})",
                name.replace('_', " "),
                fault["ticks"].as_u64()?,
                fault["min"].as_u64()?,
                fault["max"].as_u64()?
            ))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn calibration_needed(s: &Value) -> bool {
    observing(s)
        && !control(s)["start_blocker"].is_null()
        && Job::Standard.allowed(s)
        && s["sample"]["motors"]
            .as_object()
            .is_some_and(|motors| motors.values().any(|m| m["outside_travel"].is_object()))
}

pub(super) fn can_start(s: &Value) -> bool {
    current(s)
        && control(s)["start_blocker"].is_null()
        && s["stopping"] != true
        && !running(s)
        && parts(s).is_some()
        && (observing(s) || (!native(s) && matches!(text(&s["mode"]), "idle" | "observe")))
}

// The displayed selection only becomes a grant on an explicit Start.
// Never include a hidden part or carry a grant into a new session.
pub(super) fn studio_parts(s: &Value) -> Vec<&'static str> {
    if control(s)["studio_enabled"] != true || caps(s).get("connector").is_none() {
        return Vec::new();
    }
    parts(s).unwrap_or_default()
}

pub(super) fn arm(s: &Value, selected: &[&str]) -> Option<Value> {
    if !can_start(s) {
        return None;
    }
    let mut request = json!({"op":"remote","epoch":s["epoch"],"confirmed":true});
    if let Some(profile) = caps(s).get("connector") {
        let allowed = parts(s)?;
        if !selected.is_empty()
            && (control(s)["studio_enabled"] != true
                || selected.iter().any(|k| !allowed.contains(k)))
        {
            return None;
        }
        request["studioBoot"] = profile["boot"].clone();
        request["studioParts"] = json!(selected);
    }
    Some(request)
}

pub(super) fn can_drive(s: &Value, epoch: &str, key: &str) -> bool {
    if !current(s)
        || !actions(s)
        || s["epoch"] != epoch
        || s["stopping"] == true
        || running(s)
        || drivers(s)
        || !(control(s)["owner"].is_null() || control(s)["owner"] == "kiosk")
    {
        return false;
    }
    let (part, ready) = match key {
        "q" | "e" => ("lift", "lift_ready"),
        "w" | "a" | "s" | "d" | "wa" | "wd" | "sa" | "sd" | "z" | "x" => ("base", "base_ready"),
        _ => return false,
    };
    caps(s)[ready] == true && parts(s).is_some_and(|list| list.contains(&part))
}

pub(super) fn chord(keys: &[&'static str]) -> &'static str {
    match keys {
        [key] => key,
        ["w", "a"] | ["a", "w"] => "wa",
        ["w", "d"] | ["d", "w"] => "wd",
        ["s", "a"] | ["a", "s"] => "sa",
        ["s", "d"] | ["d", "s"] => "sd",
        _ => "",
    }
}

pub(super) fn supported(s: &Value) -> bool {
    current(s)
        && s["maintenance_available"] == true
        && (s["mode"] != "observe" || s["maintenance_handoff"] == true)
}
pub(super) fn available(s: &Value) -> bool {
    s["mode"] == "idle" || observing(s)
}
pub(super) fn motion_allowed(s: &Value) -> bool {
    !native(s) || s["untorque_available"] == true
}

fn contains(v: &Value, key: &str) -> bool {
    v.as_array()
        .is_some_and(|list| list.iter().any(|entry| entry == key))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Job {
    Standard,
    Full,
    Qa,
    Section(&'static str),
}

impl Job {
    pub(super) fn moving(self) -> bool {
        matches!(
            self,
            Self::Full | Self::Qa | Self::Section("calibration" | "arms" | "wheels" | "lift")
        )
    }

    pub(super) fn allowed(self, s: &Value) -> bool {
        supported(s)
            && available(s)
            && !running(s)
            && s["stopping"] != true
            && (motion_allowed(s) || (!self.moving() && self != Self::Standard))
            && (s["lift_configured"] != false
                || !matches!(
                    self,
                    Self::Full | Self::Qa | Self::Section("calibration" | "lift" | "wheels")
                ))
            && match self {
                Self::Section(key) => {
                    matches!(
                        key,
                        "calibration"
                            | "arms"
                            | "wheels"
                            | "lift"
                            | "imu"
                            | "battery"
                            | "audio"
                            | "cameras"
                            | "lidar"
                    ) && contains(&s["qa_sections"], key)
                }
                _ => true,
            }
    }

    pub(super) fn request(self, s: &Value, epoch: &str, confirmed: bool) -> Option<Value> {
        if !self.allowed(s)
            || s["epoch"] != epoch
            || ((self.moving() || matches!(self, Self::Standard | Self::Section("audio")))
                && !confirmed)
        {
            return None;
        }
        let op = match self {
            Self::Standard => "calibrate",
            Self::Full => "full",
            Self::Qa => "qa",
            Self::Section(_) => "qaSection",
        };
        let reset = matches!(self, Self::Full | Self::Qa | Self::Section("calibration"));
        let mut request = json!({"op":op,"epoch":epoch,"confirmed":true,
            "motionReady":self.moving(),"poseReady":self.moving()||self==Self::Standard,
            "resetAcknowledged":reset});
        if self == Self::Full && s["homing_calibration"] == true {
            request["op"] = json!("homeFull");
            request["writeHome"] = json!(true);
            request["staggeredArms"] = json!(true);
        }
        if matches!(self, Self::Qa | Self::Section("audio")) {
            request["soundTest"] = json!(true);
        }
        if let Self::Section(id) = self {
            request["section"] = json!(id);
        }
        Some(request)
    }
}

// A first tap cannot authorize torque release or a powered sweep.
pub(super) fn capture_request(job: Job, s: &Value) -> Option<Value> {
    if s["passive_calibration"] != true || !Job::Standard.allowed(s) {
        return None;
    }
    if job == Job::Standard && s["homing_calibration"] == true {
        return Some(
            json!({"op":"homeCalibration","confirmed":true,"epoch":s["epoch"],"poseReady":true,"writeHome":true}),
        );
    }
    let op = match job {
        Job::Standard => "captureCalibration",
        Job::Full => "inspectCalibration",
        _ => return None,
    };
    Some(json!({"op":op,"confirmed":true,"epoch":s["epoch"]}))
}

pub(super) fn measured_job(s: &Value) -> Option<Job> {
    let report = &s["maintenance"];
    if report["result"] != "measured" || s["passive_calibration"] != true {
        return None;
    }
    let job = match text(&report["job"]) {
        "captureCalibration" => Job::Standard,
        "inspectCalibration" => Job::Full,
        _ => return None,
    };
    job.allowed(s).then_some(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> Value {
        json!({"protocol":1,"epoch":"A","mode":"observe","runtime":{"implementation":"native"},
            "sample":{"control":{"actions_enabled":false},"capabilities":{"base_ready":true,"lift_ready":true,
            "connector":{"version":1,"device":"unit","boot":"B","revision":"r","parts":["base"]}}},
            "maintenance_available":true,"maintenance_handoff":true,"untorque_available":true,
            "qa_sections":["wheels","calibration","lidar","audio"]})
    }
    #[test]
    fn start_requires_host_clearance_even_with_a_valid_connector() {
        let mut s = host();
        s["sample"]["control"]["start_blocker"] = json!("Observation only");
        assert!(!can_start(&s));
        assert!(arm(&s, &[]).is_none());
        s["sample"]["control"]["start_blocker"] = Value::Null;
        assert!(arm(&s, &[]).is_some());
    }

    #[test]
    fn blocked_shoulders_offer_inspection_without_authorizing_motion() {
        let mut s = host();
        s["sample"]["control"]["start_blocker"] = json!("Arm checks failed");
        s["sample"]["motors"] =
            json!({"left_shoulder_lift":{"outside_travel":{"ticks":3806,"min":53,"max":3595}}});
        s["passive_calibration"] = json!(true);
        s["lift_configured"] = json!(false);
        assert_eq!(
            travel_report(&s),
            "left shoulder lift · 3806 ticks (saved 53–3595)"
        );
        assert!(calibration_needed(&s));
        assert!(arm(&s, &[]).is_none());
        assert_eq!(
            capture_request(Job::Full, &s).unwrap()["op"],
            "inspectCalibration"
        );
        assert!(!Job::Full.allowed(&s));
        s["stopping"] = json!(true);
        assert!(!calibration_needed(&s));
    }

    #[test]
    fn start_defaults_to_installed_parts_only_on_lan_enabled_hosts() {
        let mut s = host();
        assert!(studio_parts(&s).is_empty());
        assert!(arm(&s, &["base"]).is_none());
        s["sample"]["control"]["studio_enabled"] = json!(true);
        assert_eq!(studio_parts(&s), ["base"]);
        assert_eq!(
            arm(&s, &studio_parts(&s)).unwrap()["studioParts"],
            json!(["base"])
        );
        s["sample"]["control"]["start_blocker"] = json!("fault");
        assert!(arm(&s, &studio_parts(&s)).is_none());
        s["sample"]["control"]["studio_enabled"] = json!(false);
        assert!(studio_parts(&s).is_empty());
    }

    #[test]
    fn selected_parts_still_require_a_live_host_grant() {
        let mut s = host();
        s["sample"]["pid"] = json!(12);
        s["mode"] = json!("remote");
        s["sample"]["capabilities"]["command_expiry"] = json!(true);
        s["sample"]["capabilities"]["stop_motion"] = json!(true);
        s["sample"]["control"] =
            json!({"actions_enabled":true,"studio_enabled":true,"studio_parts":[]});
        assert_eq!(studio_state(&s, "base"), "Observe only");
        s["sample"]["control"]["studio_parts"] = json!(["base"]);
        assert_eq!(studio_state(&s, "base"), "Ready");
        s["sample"]["control"]["drivers"] = json!({"base":"cloud"});
        assert_eq!(studio_state(&s, "base"), "Cloud");
    }

    #[test]
    fn grants_are_explicit_and_profile_scoped() {
        let mut s = host();
        let r = arm(&s, &[]).unwrap();
        assert_eq!(r["studioBoot"], "B");
        assert_eq!(r["studioParts"], json!([]));
        assert!(arm(&s, &["lift"]).is_none());
        s["sample"]["control"]["studio_enabled"] = json!(false);
        assert!(arm(&s, &["base"]).is_none());
        s["sample"]["capabilities"]["connector"]["parts"] = json!(["base", "base"]);
        assert!(!can_start(&s));
        s["sample"]["capabilities"]["connector"] = Value::Null;
        assert!(!can_start(&s));
    }

    #[test]
    fn movement_needs_the_current_session_capabilities_and_no_other_driver() {
        let mut s = host();
        assert!(!can_drive(&s, "A", "w"));
        s["mode"] = json!("remote");
        s["sample"]["control"]["actions_enabled"] = json!(true);
        assert!(can_drive(&s, "A", "w"));
        assert!(!can_drive(&s, "A", "e"));
        assert!(!can_drive(&s, "B", "w"));
        s["sample"]["control"]["drivers"] = json!({"right":"cloud"});
        assert!(!can_drive(&s, "A", "w"));
        assert_eq!(chord(&["a", "w"]), "wa");
        assert_eq!(chord(&["a", "d"]), "");
        assert_eq!(chord(&["w", "a", "s"]), "");
    }

    #[test]
    fn first_tap_never_authorizes_movement_or_promotes_a_failed_scan() {
        let mut s = host();
        assert!(capture_request(Job::Standard, &s).is_none());
        s["passive_calibration"] = json!(true);
        s["lift_configured"] = json!(false);
        for (job, op) in [
            (Job::Standard, "captureCalibration"),
            (Job::Full, "inspectCalibration"),
        ] {
            let req = capture_request(job, &s).unwrap();
            assert_eq!(req, json!({"op":op,"epoch":"A","confirmed":true}));
            s["maintenance"] = json!({"job":op,"result":"failed"});
            assert!(measured_job(&s).is_none());
            s["maintenance"]["result"] = json!("inspected");
            s["lift_configured"] = json!(true);
            assert!(measured_job(&s).is_none());
            s["lift_configured"] = json!(false);
            s["maintenance"]["result"] = json!("measured");
            assert_eq!(measured_job(&s).is_some(), job == Job::Standard);
            s["lift_configured"] = json!(true);
            assert!(measured_job(&s) == Some(job));
            assert!(job.request(&s, "A", false).is_none());
            s["lift_configured"] = json!(false);
        }
        s["stopping"] = json!(true);
        assert!(capture_request(Job::Full, &s).is_none());
    }

    #[test]
    fn homing_is_explicit_and_inspection_remains_read_only() {
        let mut s = host();
        s["passive_calibration"] = json!(true);
        s["homing_calibration"] = json!(true);
        let set = capture_request(Job::Standard, &s).unwrap();
        assert_eq!(set["op"], "homeCalibration");
        assert_eq!(set["writeHome"], true);
        assert_ne!(set["motionReady"], true);
        let inspect = capture_request(Job::Full, &s).unwrap();
        assert_eq!(inspect["op"], "inspectCalibration");
        assert!(inspect["writeHome"].is_null());
        assert!(Job::Full.request(&s, "A", false).is_none());
        let full = Job::Full.request(&s, "A", true).unwrap();
        assert_eq!(full["op"], "homeFull");
        assert_eq!(full["staggeredArms"], true);
        assert!(inspect.get("staggeredArms").is_none());
        assert!(set.get("staggeredArms").is_none());
        s["homing_calibration"] = json!(false);
        for job in [Job::Full, Job::Qa, Job::Section("calibration")] {
            let legacy = job.request(&s, "A", true).unwrap();
            assert!(legacy.get("staggeredArms").is_none());
        }
    }
    #[test]
    fn standard_requires_confirmation_but_no_lift_gpio() {
        let mut s = host();
        s["lift_configured"] = json!(false);
        assert!(Job::Standard.request(&s, "A", false).is_none());
        assert!(Job::Standard.request(&s, "A", true).is_some());
        assert!(!Job::Full.allowed(&s));
        assert!(!Job::Qa.allowed(&s));
        assert!(!Job::Section("wheels").allowed(&s));
        assert!(Job::Section("lidar").allowed(&s));
    }

    #[test]
    fn confirmations_cannot_cross_epochs_or_promote_sensor_tests() {
        let mut s = host();
        assert!(Job::Qa.request(&s, "A", false).is_none());
        assert!(Job::Section("audio").request(&s, "A", false).is_none());
        assert_eq!(
            Job::Section("audio").request(&s, "A", true).unwrap()["soundTest"],
            true
        );
        assert!(Job::Full.request(&s, "B", true).is_none());
        let req = Job::Section("wheels").request(&s, "A", true).unwrap();
        assert_eq!(req["motionReady"], true);
        assert_eq!(req["resetAcknowledged"], false);
        assert_eq!(
            Job::Section("calibration").request(&s, "A", true).unwrap()["resetAcknowledged"],
            true
        );
        s["untorque_available"] = json!(false);
        assert!(!Job::Section("wheels").allowed(&s));
        assert!(!Job::Standard.allowed(&s));
        let req = Job::Section("lidar").request(&s, "A", false).unwrap();
        assert_eq!(req["op"], "qaSection");
        assert_eq!(req["motionReady"], false);
        assert_eq!(req["poseReady"], false);
        assert_eq!(req["resetAcknowledged"], false);
        s["qa_sections"] = Value::Null;
        assert!(!Job::Section("lidar").allowed(&s));
    }
}
