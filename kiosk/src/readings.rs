//! Poll only the two fixed, read-only host operations. Sampling is bounded,
//! happens off the UI thread and cannot acquire a robot control lease.
use crate::{home, system, telemetry, ui::*};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{
        mpsc::{Receiver, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant},
};

pub struct Snapshot {
    info: Arc<Value>,
    device: Option<Value>,
    state: Value,
    audio: Arc<Value>,
}
fn status(audio: bool) -> Option<Value> {
    let (path, line) = if audio {
        (
            "/run/sourccey-host/audio-control",
            b"{\"op\":\"audioStatus\"}\n".as_slice(),
        )
    } else {
        (
            "/run/sourccey-host/control",
            b"{\"op\":\"status\"}\n".as_slice(),
        )
    };
    let mut socket = UnixStream::connect(path).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_millis(250)))
        .ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    socket.write_all(line).ok()?;
    let mut bytes = Vec::new();
    socket.take(131072).read_to_end(&mut bytes).ok()?;
    let mut response: Value = serde_json::from_slice(&bytes).ok()?;
    response.get_mut("data").map(Value::take)
}

// Only dashboard work backs off. Control, QA and maintenance keep their
// independent deadlines. While awake keep checking pairing and stop events.
fn cadence(sleeping: bool, quiet: bool, detail: bool) -> (Duration, Duration, Duration) {
    let secs = Duration::from_secs;
    match (sleeping, quiet, detail) {
        (true, _, _) => (secs(5), secs(5), secs(10)),
        (_, _, true) => (secs(1), secs(2), secs(2)),
        (_, true, _) => (secs(1), secs(5), secs(10)),
        _ => (secs(1), secs(2), secs(5)),
    }
}

#[test]
fn idle_cadence_preserves_live_status_and_device_detail() {
    let active = cadence(false, false, false);
    let quiet = cadence(false, true, false);
    assert_eq!(active.0, quiet.0);
    assert!(quiet.1 > active.1 && quiet.2 > active.2);
    assert_eq!(cadence(false, true, true), cadence(false, false, true));
    assert!(cadence(true, false, true).0 > active.0);
}

pub fn watch(rx: Receiver<bool>, tx: async_channel::Sender<Snapshot>) {
    let mut fast = false;
    let mut force = false;
    let mut next = Instant::now();
    let mut info = Arc::new(Value::Null);
    let mut network = next;
    let mut audio = Arc::new(Value::Null);
    let mut sound = next;
    loop {
        let start = Instant::now();
        let sleeping = crate::idle::sleeping();
        let (tick, audio_period, device_period) = cadence(sleeping, crate::idle::quiet(), fast);
        if !sleeping {
            if let Some(v) = telemetry::SYSTEM.read(
                Duration::from_secs(10),
                force && !fast,
                &mut network,
                system::snapshot,
            ) {
                info = Arc::new(v);
            }
            if let Some(v) = telemetry::AUDIO.read(audio_period, force && !fast, &mut sound, || {
                status(true).unwrap_or_default()
            }) {
                audio = Arc::new(v);
            }
        }
        let device = if !sleeping && (force || start >= next) {
            next = start + device_period;
            Some(system::device::snapshot())
        } else {
            None
        };
        // Status is due on every tick, including while the display sleeps.
        let mut due = start;
        let state = telemetry::STATUS
            .read(Duration::from_secs(1), force, &mut due, || {
                status(false).unwrap_or_default()
            })
            .filter(|v| v["protocol"] == 1)
            .unwrap_or_default();
        force = false;
        if tx
            .send_blocking(Snapshot {
                state,
                info: info.clone(),
                device,
                audio: audio.clone(),
            })
            .is_err()
        {
            return;
        }
        match rx.recv_timeout(tick.saturating_sub(start.elapsed())) {
            Ok(detail) => {
                force = true;
                fast = rx.try_iter().last().unwrap_or(detail);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}
const NA: &str = "Unavailable";
fn format_or(v: Option<f64>, f: impl FnOnce(f64) -> String) -> String {
    v.map(f).unwrap_or_else(|| NA.into())
}
fn capacity(data: &Value) -> Option<(f64, f64)> {
    Some((data["used_bytes"].as_f64()?, data["total_bytes"].as_f64()?))
}
fn ratio((used, total): (f64, f64)) -> Option<f64> {
    (total > 0.).then_some(used / total)
}
fn device(v: &Value) {
    let t = &v["thermal"];
    let temp = t["temperature_celsius"].as_f64();
    let degrees = format_or(temp, |n| format!("{n:.1} °C"));

    update("home-tile-temp", &degrees);
    update(
        "home-temp",
        &temp.map(|n| format!(" · {n:.0}°C")).unwrap_or_default(),
    );
    let cpu = &v["cpu"];
    let usage = cpu["percent"].as_f64();
    let pct = |v: Option<f64>| v.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "—".into());
    let mem = capacity(&v["ram"]).and_then(ratio).map(|v| v * 100.);
    update(
        "home-usage",
        &format!("CPU {} · RAM {}", pct(usage), pct(mem)),
    );
    if get("device").is_none() {
        return;
    }
    update("temperature", &degrees);
    update(
        "critical",
        &t["critical_celsius"]
            .as_f64()
            .map(|n| format!("Critical at {n:.0} °C"))
            .unwrap_or_default(),
    );
    update(
        "fan",
        &format_or(t["fan_speed_rpm"].as_f64(), |n| format!("{n:.0} RPM")),
    );
    update("cpu", &format_or(usage, |n| format!("{n:.1}% / 100%")));
    fraction("cpu", usage.map(|p| p / 100.));
    let cores = &cpu["cores"];
    visible(get("device-cores").unwrap(), cores[0].is_object());
    for i in 0..4 {
        update(
            &format!("core{i}"),
            &format_or(cores[i]["percent"].as_f64(), |p| format!("{p:.1}%")),
        )
    }
    let mhz = cpu["frequency_mhz"].as_f64();
    let max = cpu["max_mhz"].as_f64();
    fraction("clock", mhz.zip(max).and_then(ratio));
    update(
        "clock",
        &format_or(mhz, |n| match max {
            Some(m) => format!("{n:.0} / {m:.0} MHz"),
            None => format!("{n:.0} MHz"),
        }),
    );
    for key in ["ram", "swap", "storage"] {
        let data = capacity(&v[key]);
        fraction(key, data.and_then(ratio));
        let unit = 1073741824.;
        let text = match data {
            None => NA.into(),
            Some((_, 0.)) => "Off".into(),
            Some((used, total)) => format!("{:.2} / {:.2} GiB", used / unit, total / unit),
        };
        update(key, &text);
    }
    let load = cpu["load_average"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| format_or(v.as_f64(), |n| format!("{n:.2}")))
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .unwrap_or_else(|| NA.into());
    update("load", &load);
}

// Device presence, usable electrical measurements and a reliable charge
// estimate are separate. Never infer a percentage from pack voltage.
fn connected_pack(b: &Value) -> bool {
    b["healthy"] != false
        && b["enabled"] != false
        && (b["error"].is_null() || b["error"] == false || b["error"] == "")
        && (b.get("age_s").is_none()
            || b["age_s"].as_f64().is_some_and(|n| (0.0..15.).contains(&n)))
        && b["voltage"]
            .as_f64()
            .is_some_and(|n| (6.0..=18.).contains(&n))
}
fn valid_pack(b: &Value) -> bool {
    connected_pack(b)
        && (b["chem_id"].is_null() || b["chem_id"] == 0x4203)
        && (b["max_error"].is_null()
            || b["max_error"]
                .as_f64()
                .is_some_and(|n| (0.0..90.).contains(&n)))
}
// One raw counter can be unusable even when the gauge's percentage,
// filtered capacities and both full-capacity readings agree. Keep raw
// diagnostics intact and never derive a percentage from voltage.
fn corroborated_charge(b: &Value) -> Option<u8> {
    let raw = b["unfiltered_remaining_mah"].as_u64()?;
    let full = b["unfiltered_full_charge_mah"].as_u64()?;
    let soc = b["filtered_state_of_charge"].as_u64()?;
    let capacity = b["filtered_max_capacity_ah"].as_f64()? * 1000.;
    let remaining = b["filtered_remaining_capacity_ah"].as_f64()? * 1000.;
    if !(1..65535).contains(&full)
        || raw <= full
        || raw >= 65535
        || soc > 100
        || !(1.0..65535.).contains(&capacity)
        || !(0.0..=capacity).contains(&remaining)
        || (100. * remaining / capacity).round() != soc as f64
        || (capacity - full as f64).abs() * 200. >= capacity
    {
        return None;
    }
    let rounding = soc == 100 && (raw - full) * 200 < full;
    // A grossly impossible raw remaining value (e.g. 60965/12571 mAh)
    // cannot represent a plausible competing estimate. For this fallback
    // require explicit, fresh, healthy telemetry from the expected pack.
    let invalid_counter = raw > 2 * full
        && b["healthy"] == true
        && b["chem_id"] == 0x4203
        && b["age_s"].is_number()
        && b["max_error"].as_u64().is_some_and(|e| e <= 5);
    (rounding || invalid_counter).then_some(soc as u8)
}

fn percent(b: &Value) -> Option<u8> {
    if b["charge_conflict"] == true {
        return valid_pack(b).then(|| corroborated_charge(b)).flatten();
    }
    b["state_of_charge"]
        .as_f64()
        .filter(|n| valid_pack(b) && (0.0..=100.).contains(n))
        .map(|n| n.round() as u8)
}
fn battery_level(b: &Value, approximate: bool) -> String {
    if let Some(v) = percent(b) {
        let prefix = if approximate { "\u{2248}" } else { "" };
        format!("{prefix}{v}%")
    } else if connected_pack(b) {
        format!("{:.1} V", b["voltage"].as_f64().unwrap())
    } else {
        NA.into()
    }
}

fn battery(b: &Value) {
    let connected = connected_pack(b);
    let valid = valid_pack(b);
    let value = percent(b);
    let current = b["current_a"].as_f64().filter(|_| valid);
    let conflict = b["charge_conflict"] == true && value.is_none();
    let charging = current.is_some_and(|v| v > 0.) && !conflict;
    let left = b["remaining_capacity_ah"].as_f64();
    let full = b["max_capacity_ah"].as_f64();
    let approximate = valid
        && (full.is_some_and(|v| v <= 0. || v > 12.)
            || left.is_some_and(|v| v < 0. || v > full.unwrap_or(12.)));
    let filtered = b["charge_conflict"] == true && value.is_some();
    let level = battery_level(b, approximate && !filtered);
    update(
        "home-battery-title",
        if charging { "Charging" } else { "Battery" },
    );
    update(
        "home-battery-tile-title",
        if conflict {
            "Check gauge"
        } else if charging {
            "Charging"
        } else {
            "Battery Life"
        },
    );
    let mounted = get("battery").is_some();
    if mounted {
        let estimate = left
            .zip(full)
            .filter(|_| valid && !approximate && !conflict)
            .map(|(l, f)| format!("{l:.2} / {f:.2} Ah"));
        let err = b["max_error"]
            .as_f64()
            .filter(|m| (0.0..=100.).contains(m))
            .map(|n| format!("{n}%"));
        let chem = b["chem_id"].as_u64().filter(|n| *n <= 65535).map(|id| {
            format!(
                "0x{id:04x}{}",
                if id == 0x4203 {
                    ""
                } else {
                    " · 4S default is 0x4203"
                }
            )
        });
        visible(get("gauge").unwrap(), err.is_some() || chem.is_some());
        if !valid {
            visible(get("diagnostics").unwrap(), true)
        }
        for (id, data) in [
            ("estimate", estimate),
            ("max-error", err),
            ("chem-id", chem),
        ] {
            visible(get(id).unwrap(), data.is_some());
            update(id, data.as_deref().unwrap_or(""));
        }
        let state = match current {
            _ if connected && (conflict || !valid) => "Connected",
            Some(_) if charging => "Charging",
            Some(n) if n < 0. => "Discharging",
            Some(_) => "Idle",
            _ => "Unknown",
        };
        update("battery_status", state);
        visible(get("voltage").unwrap(), connected);
        visible(get("current").unwrap(), current.is_some());
        let reported;
        let note = if !connected {
            "Waiting for fresh battery readings."
        } else if !valid {
            "Gauge connected. Check chemistry and gauge accuracy."
        } else if conflict {
            if let Some(soc) = b["filtered_state_of_charge"].as_u64().filter(|n| *n <= 100) {
                reported = format!(
                    "Gauge reports {soc}%. Capacity readings disagree. Charge is uncertain."
                );
                &reported
            } else {
                "Gauge readings conflict. Charge is uncertain."
            }
        } else if filtered {
            "Using filtered charge. Raw capacity readings disagree."
        } else if value.is_none() {
            "No valid charge percentage from the gauge."
        } else {
            ""
        };
        update("battery-note", note);
        visible(get("battery-note").unwrap(), !note.is_empty());
        update(
            "voltage",
            &format_or(b["voltage"].as_f64().filter(|_| connected), |v| {
                format!("{v:.2} V")
            }),
        );
        update(
            "current",
            &format_or(current, |v| format!("{:.3} A", v.abs())),
        );
    }
    let color = home::battery_color(value);
    // Voltage can change while the estimated percentage remains unavailable.
    thread_local! {static PREV:std::cell::RefCell<Option<(String,bool,bool)>>=const{std::cell::RefCell::new(None)};}
    if PREV.with_borrow_mut(|prev| {
        if prev
            .as_ref()
            .is_some_and(|(s, c, shown)| s == &level && *c == charging && *shown == mounted)
        {
            return true;
        }
        *prev = Some((level.clone(), charging, mounted));
        false
    }) {
        return;
    }
    update("battery", &level);
    update("home-battery", &level);
    for key in [
        "home-battery-level",
        "home-tile-battery-level",
        "panel-battery-level",
        "idle-battery-level",
    ] {
        if let Some(widget) = get(key) {
            markup(
                widget,
                &format!("<span foreground='{color}'>{level}</span>"),
            );
        }
    }
    // Voltage-only changes update the labels but leave the icon identical.
    thread_local! {static ICON:std::cell::Cell<Option<(Option<u8>, bool, bool)>> = const {std::cell::Cell::new(None)};}
    let icon = Some((value, charging, mounted));
    if ICON.with(|prev| prev.replace(icon)) == icon {
        return;
    }
    let svg = home::battery_svg(value, charging);
    for (id, w, h) in [
        ("battery-icon", 24, 20),
        ("tile-battery-icon", 24, 20),
        ("panel-battery-icon", 42, 34),
        ("hardware-battery-icon", 16, 14),
    ] {
        if let Some(image) = get(id) {
            change_image(image, svg.as_bytes(), w, h);
        }
    }
}
thread_local! {
    static DETAILS:std::cell::RefCell<std::collections::HashMap<String,String>>=std::cell::RefCell::default();
    static SELECTED:std::cell::RefCell<Option<(String,gtk::glib::WeakRef<gtk::Label>)>>=const{std::cell::RefCell::new(None)};
}
pub fn details(id: &str) {
    use gtk::prelude::*;
    if id == "battery" {
        crate::navigate("battery");
        return;
    }
    let Some((_, title, _)) = home::HARDWARE.iter().find(|(key, _, _)| *key == id) else {
        return;
    };
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 16);
    let text = gtk::Label::builder()
        .wrap(true)
        .xalign(0.)
        .max_width_chars(50)
        .build();
    DETAILS.with_borrow(|map| text.set_text(map.get(id).map_or("Not checked", String::as_str)));
    SELECTED.with_borrow_mut(|s| *s = Some((id.to_owned(), text.downgrade())));
    panel.append(&text);
    if matches!(id, "speaker" | "microphone") {
        let btn = gtk::Button::with_label("Open Audio settings  →");
        btn.add_css_class("primary");
        btn.connect_clicked(|_| crate::navigate("audio"));
        panel.append(&btn);
    }
    crate::modal(title, 520, panel.upcast());
}

fn connections(s: &Value, info: &Value, audio: &Value, idle: bool) {
    let mut connected = 0;
    let mut known = 0;
    for (name, _, icon) in home::HARDWARE {
        let alias = match name {
            "front_left" => "cameraFrontLeft",
            "front_right" => "cameraFrontRight",
            "front_bottom" => "cameraFrontBottom",
            "wrist_left" => "cameraWristLeft",
            "wrist_right" => "cameraWristRight",
            _ => "",
        };
        let usb = info["devices"][alias].as_bool();
        let reporting = s["cameras"][name].as_bool();
        let off = idle && usb == Some(true) && reporting.is_none();
        let disabled = match name {
            "speaker" => audio["playback_enabled"] == false,
            "microphone" => audio["microphone_enabled"] == false,
            _ => off,
        };
        let motor = &s["motors"][name];
        let state = match name {
            "battery" => s["battery"]
                .is_object()
                .then(|| connected_pack(&s["battery"])),
            "speaker" | "microphone" => {
                let detected =
                    info["devices"][if name == "speaker" { "audio" } else { name }].as_bool();
                if detected == Some(false) {
                    detected
                } else {
                    audio[format!("{name}_connected")].as_bool().or(detected)
                }
            }
            "imu" | "lidar" => s[name].as_bool(),
            _ if motor.is_object() => motor["connected"].as_bool().filter(|_| {
                motor["age_s"]
                    .as_f64()
                    .is_some_and(|n| (0.0..10.).contains(&n))
            }),
            _ if icon == "camera" => {
                reporting.or_else(|| if off { Some(true) } else { usb.filter(|b| !*b) })
            }
            _ => None,
        };
        if state.is_some() {
            known += 1;
        }
        if state == Some(true) {
            connected += 1
        }
        let label = match state {
            Some(true) if disabled => "Off",
            Some(true) => "Connected",
            Some(false) if usb == Some(true) || name == "imu" => "No data",
            Some(false) => "Not connected",
            None => "Not checked",
        };
        let mut detail = format!("Connection    {label}");
        let travel = &motor["outside_travel"];
        let outside = state == Some(true) && travel.is_object();
        if outside {
            if let (Some(ticks), Some(min), Some(max)) = (
                travel["ticks"].as_u64(),
                travel["min"].as_u64(),
                travel["max"].as_u64(),
            ) {
                detail.push_str(&format!("\n\nEncoder    {ticks} ticks\nCalibrated range    {min} to {max}\n\nPosition outside calibration. Check alignment before enabling motion."));
            }
        }
        if icon == "camera" {
            let detection = match usb {
                Some(true) => "Detected",
                Some(false) => "Not detected",
                None => "Not checked",
            };
            let feed = match reporting {
                Some(true) => "Receiving frames",
                Some(false) => "No frames",
                None if off => "Off",
                None => "Not checked",
            };
            detail.push_str(&format!(
                "\n\nUSB device    {detection}\n\nCamera feed    {feed}"
            ));
            if usb == Some(false) {
                detail.push_str(
                    "\n\nCheck the cable and assigned USB port, then refresh Hardware connections.",
                )
            }
        }
        if matches!(name, "speaker" | "microphone") {
            let mic = name == "microphone";
            let switch = if mic { "Microphone" } else { "Playback" };
            let enabled = match audio[if mic {
                "microphone_enabled"
            } else {
                "playback_enabled"
            }]
            .as_bool()
            {
                Some(true) => "On",
                Some(false) => "Off",
                None => "Unknown",
            };
            let activity = match audio[if mic { "capturing" } else { "playing" }].as_bool() {
                Some(true) if mic => "Recording",
                Some(true) => "Playing",
                Some(false) => "Idle",
                None => "Unknown",
            };
            detail.push_str(&format!(
                "\n\n{switch} switch    {enabled}\n\nActivity    {activity}"
            ));
            if !mic && audio["volume_supported"] == true && audio["volume_percent"].is_number() {
                detail.push_str(&format!("\n\nVolume    {}%", audio["volume_percent"]))
            }
            if let Some(problem) = audio[format!("{name}_error")].as_str() {
                detail.push_str(&format!("\n\n{problem}"))
            }
        } else if idle && (off || state.is_none()) {
            detail.push_str("\n\nObservations are off. Open Developer Settings → Robot maintenance and select “Start observations only”.")
        } else if state == Some(false) {
            detail.push_str("\n\nCheck the device connection, then refresh Hardware connections.")
        }
        SELECTED.with_borrow(|selection| {
            if let Some((key, weak)) = selection {
                if key == name {
                    if let Some(l) = weak.upgrade() {
                        if l.text() != detail {
                            l.set_text(&detail)
                        }
                    }
                }
            }
        });
        DETAILS.with_borrow_mut(|map| map.insert(name.into(), detail));
        if let Some(dot) = get(&format!("hw-{name}")) {
            let color = match state {
                Some(true) if disabled || outside => "#facc15",
                Some(true) => "#6ee7b7",
                Some(false) => "#f87171",
                None => "#748093",
            };
            let text = format!("<span foreground='{color}'>●</span>");
            if dot.as_type::<gtk::Label>().label().as_str() != text {
                markup(dot, &text)
            }
        }
    }
    let count = if known > 0 {
        format!("{connected}/22 connected")
    } else {
        "Status unavailable".into()
    };
    update("home-connections", &count);
}
pub fn apply(v: Snapshot) {
    if let Some(data) = v.device {
        device(&data)
    }
    let sample = &v.state["sample"];
    battery(&sample["battery"]);
    if crate::idle::sleeping() {
        return;
    }
    connections(
        sample,
        &v.info,
        &v.audio,
        v.state["mode"] == "idle" && v.state["stopping"] != true,
    );
    visible(
        get("password-warning").unwrap(),
        v.info["passwordChanged"] == false,
    );
    if crate::bridge::enabled()
        && crate::shell::route() == "home"
        && !crate::shell::blocked()
        && crate::connect::prompt(&v.state)
    {
        crate::navigate("pair")
    }
    toast(&v.state);
    let address = v.info["ip"]
        .as_str()
        .and_then(|s| s.split_whitespace().next());
    update(
        "network",
        if address.is_some() {
            "Local network"
        } else {
            "No local address"
        },
    );
    update("ip", address.unwrap_or(NA));
    update("home-network", address.unwrap_or(NA));
}
fn toast(state: &Value) {
    use gtk::prelude::*;
    thread_local! {static PREVIOUS:std::cell::Cell<Option<bool>>=const{std::cell::Cell::new(None)};}
    if state["stopping"] == true {
        return;
    }
    let enabled = match (
        state["mode"].as_str(),
        state["sample"]["control"]["actions_enabled"].as_bool(),
    ) {
        (Some("idle"), _) | (Some("observe"), Some(false)) => false,
        (Some("remote"), Some(true)) => true,
        _ => return,
    };
    if PREVIOUS
        .with(|prev| prev.replace(Some(enabled)))
        .is_some_and(|old| old != enabled)
    {
        let notice = gtk::Label::new(Some(if enabled {
            "Robot started"
        } else {
            "Robot stopped"
        }));
        notice.set_valign(gtk::Align::End);
        notice.set_halign(gtk::Align::Center);
        notice.add_css_class("update-badge");
        notice.set_can_target(false);
        crate::shell::root().add_overlay(&notice);
        gtk::glib::timeout_add_local_once(Duration::from_millis(3400), move || {
            crate::shell::root().remove_overlay(&notice)
        });
    }
}

#[cfg(test)]
pub fn check_hardware_widgets() {
    use serde_json::json;
    let mut sample = json!({
        "motors":{"left_shoulder_lift":{"connected":true,"age_s":0.02,
            "outside_travel":{"ticks":3809,"min":53,"max":3800}}},
        "battery":{"age_s":1,"voltage":13.9,"charge_conflict":true,
            "state_of_charge":-1,"filtered_state_of_charge":100,"chem_id":0x4203}
    });
    connections(&sample, &Value::Null, &Value::Null, false);
    DETAILS.with_borrow(|items| {
        assert!(items["left_shoulder_lift"].contains("3809 ticks"));
        assert!(items["battery"].contains("Connected"));
    });
    for (v, text) in [(13.9, "13.9 V"), (13.7, "13.7 V")] {
        sample["battery"]["voltage"] = json!(v);
        battery(&sample["battery"]);
        assert_eq!(
            get("home-battery-level")
                .unwrap()
                .as_type::<gtk::Label>()
                .text(),
            text
        );
    }
    let overrun = full_pack_fixture();
    battery(&overrun);
    let gauge = get("home-battery-level").unwrap().as_type::<gtk::Label>();
    assert_eq!(gauge.text(), "100%");
    assert!(gauge.label().contains("#34d399"));
    // First open must populate a previously cached level and icon even
    // when the next sample is identical.
    assert!(get("battery").is_none());
    let full = json!({"age_s":1,"voltage":13.1,"state_of_charge":100});
    battery(&full);
    crate::navigate("battery");
    battery(&full);
    assert_eq!(
        get("panel-battery-level")
            .unwrap()
            .as_type::<gtk::Label>()
            .text(),
        "100%"
    );
    crate::navigate("close");
    for level in [100, 60, 20, 10, 0] {
        battery(&json!({"age_s":1, "voltage":13.1, "state_of_charge":level}));
        for id in [
            "home-battery-level",
            "home-tile-battery-level",
            "panel-battery-level",
        ] {
            let label = get(id).unwrap().as_type::<gtk::Label>();
            assert_eq!(label.text().as_str(), format!("{level}%"));
            assert!(label.label().contains(home::battery_color(Some(level))));
        }
    }
    sample["motors"]["left_shoulder_lift"]["age_s"] = json!(11);
    connections(&sample, &Value::Null, &Value::Null, false);
    DETAILS.with_borrow(|items| assert!(!items["left_shoulder_lift"].contains("3809")));
}

#[cfg(test)]
fn full_pack_fixture() -> Value {
    serde_json::json!({"age_s":2.4,"healthy":true,"voltage":13.928,"state_of_charge":-1,
        "charge_conflict":true,"max_error":3,"chem_id":0x4203,
        "remaining_capacity_ah":-1,"max_capacity_ah":-1,
        "filtered_state_of_charge":100,"filtered_remaining_capacity_ah":12.572,
        "filtered_max_capacity_ah":12.572,"unfiltered_remaining_mah":12573,
        "unfiltered_full_charge_mah":12560})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn unknown_capacity_has_no_fraction() {
        assert_eq!(capacity(&Value::Null), None);
        assert_eq!(ratio((0., 0.)), None)
    }
    #[test]
    fn connected_gauge_keeps_voltage_when_charge_is_unreliable() {
        let mut b = json!({"age_s":1,"healthy":true,"voltage":13.902,"state_of_charge":-1,
            "filtered_state_of_charge":100,"charge_conflict":true,"chem_id":0x4203,"max_error":3});
        assert!(connected_pack(&b));
        assert_eq!(battery_level(&b, false), "13.9 V");
        b["state_of_charge"] = json!(100);
        assert_eq!(percent(&b), None);
        b["voltage"] = json!(13.7);
        assert_eq!(battery_level(&b, true), "13.7 V");
        b["age_s"] = json!(15);
        assert!(!connected_pack(&b));
        assert_eq!(battery_level(&b, true), NA);
    }
    #[test]
    fn full_charge_recovery_requires_fresh_consistent_counters() {
        let b = full_pack_fixture();
        assert_eq!(percent(&b), Some(100));
        for (key, n) in [
            ("age_s", 15),
            ("unfiltered_remaining_mah", 12623),
            ("filtered_state_of_charge", 99),
            ("filtered_remaining_capacity_ah", 11),
            ("unfiltered_full_charge_mah", 0),
            ("chem_id", 0),
            ("max_error", 90),
        ] {
            let mut invalid = b.clone();
            invalid[key] = json!(n);
            assert_eq!(percent(&invalid), None, "{key}");
        }
    }
    #[test]
    fn rc55_impossible_raw_counter_requires_matching_filtered_gauge() {
        let mut b = full_pack_fixture();
        b["unfiltered_remaining_mah"] = json!(60965);
        b["unfiltered_full_charge_mah"] = json!(12571);
        b["filtered_max_capacity_ah"] = json!(12.566);
        b["filtered_remaining_capacity_ah"] = json!(12.565);
        assert_eq!(percent(&b), Some(100));
        assert_eq!(home::battery_color(percent(&b)), "#34d399");
        for (key, bad) in [
            ("healthy", json!(false)),
            ("age_s", json!(15)),
            ("age_s", Value::Null),
            ("max_error", json!(90)),
            ("chem_id", json!(0)),
            ("filtered_state_of_charge", json!(99)),
            ("filtered_remaining_capacity_ah", json!(8)),
            ("unfiltered_full_charge_mah", json!(9000)),
            ("unfiltered_remaining_mah", json!(65535)),
        ] {
            let mut invalid = b.clone();
            invalid[key] = bad;
            assert_eq!(percent(&invalid), None, "{key}");
        }
        b["filtered_state_of_charge"] = json!(50);
        b["filtered_remaining_capacity_ah"] = json!(12.566 / 2.0);
        assert_eq!(percent(&b), Some(50));
    }

    #[test]
    fn invalid_or_stale_gauge_never_displays_a_percent() {
        let base = json!({"voltage":13.1,"state_of_charge":60,"age_s":1});
        assert_eq!(percent(&base), Some(60));
        for (k, n) in [
            ("age_s", 15),
            ("voltage", 30),
            ("state_of_charge", -1),
            ("max_error", 90),
            ("chem_id", 0),
        ] {
            let mut b = base.clone();
            b[k] = json!(n);
            assert_eq!(percent(&b), None)
        }
    }
}
