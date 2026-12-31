//! Poll only the two fixed, read-only host operations. Sampling is bounded,
//! happens off the UI thread and cannot acquire a robot control lease.
use crate::{home, system, ui::*};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};

pub struct Snapshot {
    info: Value,
    device: Option<Value>,
    state: Value,
    audio: Value,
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

pub fn watch(rx: Receiver<bool>, tx: SyncSender<Snapshot>) {
    let mut fast = false;
    let mut next = Instant::now();
    let mut info = Value::Null;
    let mut network = next;
    let mut audio = Value::Null;
    let mut sound = next;
    loop {
        let start = Instant::now();
        if start >= network {
            info = system::snapshot();
            network = start + Duration::from_secs(10);
        }
        if start >= sound {
            audio = status(true).unwrap_or_default();
            sound = start + Duration::from_secs(2);
        }
        let device = if start >= next {
            next = start + Duration::from_secs(if fast { 2 } else { 5 });
            Some(system::device::snapshot())
        } else {
            None
        };
        let state = status(false)
            .filter(|v| v["protocol"] == 1)
            .unwrap_or_default();
        if tx
            .send(Snapshot {
                state,
                info: info.clone(),
                device,
                audio: audio.clone(),
            })
            .is_err()
        {
            return;
        }
        match rx.recv_timeout(Duration::from_secs(1).saturating_sub(start.elapsed())) {
            Ok(detail) => {
                fast = rx.try_iter().last().unwrap_or(detail);
                if fast {
                    next = Instant::now()
                } else {
                    network = Instant::now();
                    sound = network;
                }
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
    update("temperature", &degrees);
    update("home-tile-temp", &degrees);
    update(
        "home-temp",
        &temp.map(|n| format!(" · {n:.0}°C")).unwrap_or_default(),
    );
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
    let cpu = &v["cpu"];
    let usage = cpu["percent"].as_f64();
    update("cpu", &format_or(usage, |n| format!("{n:.1}% / 100%")));
    fraction("cpu", usage.map(|p| p / 100.));
    let pct = |v: Option<f64>| v.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "—".into());
    let mem = capacity(&v["ram"]).and_then(ratio).map(|v| v * 100.);
    update(
        "home-usage",
        &format!("CPU {} · RAM {}", pct(usage), pct(mem)),
    );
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

// As in the web kiosk, disregard stale, invalid or implausible gauge data.
// A conflict never becomes an assertion that charging is in progress.
fn valid_pack(b: &Value) -> bool {
    b["healthy"] != false
        && b["enabled"] != false
        && (b["error"].is_null() || b["error"] == false || b["error"] == "")
        && b["age_s"].as_f64().is_some_and(|n| (0.0..15.).contains(&n))
        && b["voltage"]
            .as_f64()
            .is_some_and(|n| (6.0..=18.).contains(&n))
        && (b["chem_id"].is_null() || b["chem_id"] == 0x4203)
        && (b["max_error"].is_null()
            || b["max_error"]
                .as_f64()
                .is_some_and(|n| (0.0..90.).contains(&n)))
}
fn percent(b: &Value) -> Option<u8> {
    b["state_of_charge"]
        .as_f64()
        .filter(|n| valid_pack(b) && (0.0..=100.).contains(n))
        .map(|n| n.round() as u8)
}
fn battery(b: &Value) {
    let valid = valid_pack(b);
    let value = percent(b);
    let current = b["current_a"].as_f64().filter(|_| valid);
    let conflict = b["charge_conflict"] == true;
    let charging = current.is_some_and(|v| v > 0.) && !conflict;
    let level = value.map(|v| format!("{v}%")).unwrap_or_else(|| NA.into());
    let state = match current {
        _ if conflict => "Check gauge",
        Some(_) if charging => "Charging",
        Some(n) if n < 0. => "Discharging",
        Some(_) => "Idle",
        _ => "Unknown",
    };
    update("battery_status", state);
    visible(get("voltage").unwrap(), valid);
    visible(get("current").unwrap(), current.is_some());
    let note = if !valid {
        "Waiting for fresh battery readings."
    } else if conflict {
        "Gauge readings conflict. Charging status is unknown."
    } else if value.is_none() {
        "No valid charge percentage from the gauge."
    } else {
        ""
    };
    update("battery-note", note);
    visible(get("battery-note").unwrap(), !note.is_empty());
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
    update(
        "voltage",
        &format_or(b["voltage"].as_f64().filter(|_| valid), |v| {
            format!("{v:.2} V")
        }),
    );
    update(
        "current",
        &format_or(current, |v| format!("{:.3} A", v.abs())),
    );
    let color = match value {
        None => "#a6afbd",
        Some(0..=9) => "#f87171",
        Some(10..=25) => "#facc15",
        Some(76..) => "#34d399",
        _ => "#f3ecdf",
    };
    thread_local! {static PREV:std::cell::Cell<Option<(Option<u8>,bool)>>=const{std::cell::Cell::new(None)};}
    let key = Some((value, charging));
    if PREV.with(|p| p.replace(key)) == key {
        return;
    }
    update("battery", &level);
    update("home-battery", &level);
    for key in [
        "home-battery-level",
        "home-tile-battery-level",
        "panel-battery-level",
    ] {
        markup(
            get(key).unwrap(),
            &format!("<span foreground='{color}'>{level}</span>"),
        )
    }
    let svg = home::battery_svg(value, charging, color);
    for (id, w, h) in [
        ("battery-icon", 24, 20),
        ("tile-battery-icon", 24, 20),
        ("panel-battery-icon", 42, 34),
    ] {
        change_image(get(id).unwrap(), svg.as_bytes(), w, h)
    }
}
fn connections(s: &Value, info: &Value, audio: &Value) {
    let mut connected = 0;
    let mut known = 0;
    for (name, _, _) in home::HARDWARE {
        let motor = &s["motors"][name];
        let state = match name {
            "battery" => s["battery"].is_object().then(|| valid_pack(&s["battery"])),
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
            _ => s["cameras"][name].as_bool(),
        };
        if state.is_some() {
            known += 1;
        }
        if state == Some(true) {
            connected += 1
        }
        if let Some(dot) = get(&format!("hw-{name}")) {
            let color = match state {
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
    connections(sample, &v.info, &v.audio);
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
