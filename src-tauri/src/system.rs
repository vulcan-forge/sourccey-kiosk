//! Passive touchscreen inventory. A status refresh must never start a Python
//! interpreter, launch a network tool or open the robot's device nodes.
use serde_json::{json, Value};
use std::{fs, path::Path};

const DEVICES: [&str; 8] = [
    "robotLeftArm",
    "robotRightArm",
    "cameraFrontLeft",
    "cameraFrontRight",
    "cameraWristLeft",
    "cameraWristRight",
    "cameraFrontBottom",
    "lidarFront",
];

fn number(path: &Path) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn audio_present(pcm: &str, direction: &str) -> bool {
    pcm.lines().any(|line| {
        line.split_once(direction).is_some_and(|(_, suffix)| {
            suffix.starts_with(char::is_whitespace)
                && matches!(suffix.trim_start().as_bytes().first(), Some(b'1'..=b'9'))
        })
    })
}

fn inventory(root: &Path) -> Value {
    let temp = number(&root.join("sys/class/thermal/thermal_zone0/temp"));
    let fan = fs::read_dir(root.join("sys/class/hwmon"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .find_map(|entry| number(&entry.path().join("fan1_input")));
    let mut devices = json!({});
    let dev = root.join("dev");
    for name in DEVICES {
        devices[name] = json!(dev.join(name).exists());
    }
    let pcm = fs::read_to_string(root.join("proc/asound/pcm")).unwrap_or_default();
    devices["audio"] = json!(audio_present(&pcm, "playback"));
    devices["microphone"] = json!(audio_present(&pcm, "capture"));
    let runtime = fs::read(root.join("etc/sourccey-kiosk/runtime.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    json!({
        "thermal":{
            "temperature_celsius":temp.map(|t| t as f64 / 1000.0),
            "status":"unknown",
            "fan_speed_rpm":fan,
            "fan_running":fan.map(|rpm| rpm > 0)
        },
        "devices":devices,
        "runtime":runtime,
    })
}

// Match hostname -I on the Pi. NetworkManager scans are only needed when
// opening the network settings, never for a header or home tile.
#[cfg(target_os = "linux")]
fn addresses() -> String {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let mut result = Vec::new();
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs produces a linked list owned until freeifaddrs.
    // Check for null pointers and use the reported address family before
    // each cast. Only copied address bytes outlive the allocation.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 || list.is_null() {
            return String::new();
        }
        let mut entry = list;
        while let Some(item) = entry.as_ref() {
            entry = item.ifa_next;
            if item.ifa_flags & (libc::IFF_UP | libc::IFF_LOOPBACK) as u32 != libc::IFF_UP as u32 {
                continue;
            }
            let Some(addr) = item.ifa_addr.as_ref() else {
                continue;
            };
            match i32::from(addr.sa_family) {
                libc::AF_INET => {
                    let sin = &*item.ifa_addr.cast::<libc::sockaddr_in>();
                    result.push(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes()).to_string());
                }
                libc::AF_INET6 => {
                    let sin = &*item.ifa_addr.cast::<libc::sockaddr_in6>();
                    let ip = Ipv6Addr::from(sin.sin6_addr.s6_addr);
                    if !ip.is_unicast_link_local() {
                        result.push(ip.to_string());
                    }
                }
                _ => {}
            }
        }
        libc::freeifaddrs(list);
    }
    result.join(" ")
}

#[cfg(target_os = "linux")]
pub(crate) fn snapshot() -> Value {
    let mut data = inventory(Path::new("/"));
    data["ip"] = json!(addresses());
    // The kiosk runs inside the login user's systemd session. This display
    // label grants no access. Password changes still authenticate server-side.
    data["username"] = json!(std::env::var("USER").ok());
    data["passwordChanged"] = json!(std::env::var_os("HOME").is_some_and(|home| Path::new(&home)
        .join(".config/sourccey-kiosk/password-set")
        .exists()));
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_needs_a_real_stream_count() {
        let pcm = "00-00: USB Audio : playback 0 : capture 1\n01-00: playback 12";
        assert!(audio_present(pcm, "capture"));
        assert!(audio_present(pcm, "playback"));
        assert!(!audio_present("capture 0 : playback 1", "capture"));
        assert!(!audio_present("", "playback"));
    }

    #[test]
    fn missing_or_changing_devices_do_not_leave_cached_readings() {
        let root = std::env::temp_dir().join(format!("sourccey-inventory-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let first = inventory(&root);
        assert!(first["thermal"]["temperature_celsius"].is_null());
        assert!(first["thermal"]["fan_running"].is_null());
        assert_eq!(first["devices"]["cameraFrontLeft"], false);
        for (file, value) in [
            ("sys/class/thermal/thermal_zone0/temp", "42500\n"),
            ("sys/class/hwmon/hwmon0/fan1_input", "0\n"),
            ("proc/asound/pcm", "USB playback 1 : capture 0"),
            ("dev/cameraFrontLeft", ""),
            (
                "etc/sourccey-kiosk/runtime.json",
                r#"{"implementation":"native"}"#,
            ),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value).unwrap();
        }
        let present = inventory(&root);
        assert_eq!(present["devices"]["cameraFrontLeft"], true);
        assert_eq!(present["devices"]["audio"], true);
        assert_eq!(present["devices"]["microphone"], false);
        assert_eq!(present["thermal"]["temperature_celsius"], 42.5);
        assert_eq!(present["thermal"]["fan_running"], false);
        assert_eq!(present["runtime"]["implementation"], "native");
        fs::remove_file(root.join("dev/cameraFrontLeft")).unwrap();
        assert_eq!(inventory(&root)["devices"]["cameraFrontLeft"], false);
        fs::remove_dir_all(root).unwrap();
    }
}
