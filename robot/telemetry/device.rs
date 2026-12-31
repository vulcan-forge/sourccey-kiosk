//! Read-only Linux snapshots shared by the touchscreen and the host CLI.
//! Never called from the robot's control, observation or discovery loops.
use serde_json::{json, Value};
use std::{fs, path::Path};

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

pub fn thermal(root: &Path) -> Value {
    let temp = number(&root.join("sys/class/thermal/thermal_zone0/temp"));
    let fan = fs::read_dir(root.join("sys/class/hwmon"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .find_map(|entry| number(&entry.path().join("fan1_input")));
    json!({
        "temperature_celsius":temp.map(|t| t as f64 / 1000.0),
        "status":"unknown",
        "fan_speed_rpm":fan,
        "fan_running":fan.map(|rpm| rpm > 0)
    })
}

fn critical_temperature(zone: &Path) -> Option<f64> {
    fs::read_dir(zone)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let name = entry.file_name();
            let stem = name.to_str()?.strip_suffix("_type")?;
            if !stem.starts_with("trip_point_")
                || fs::read_to_string(entry.path()).ok()?.trim() != "critical"
            {
                return None;
            }
            number(&zone.join(format!("{stem}_temp")))
                .filter(|t| *t > 0)
                .map(|t| t as f64 / 1000.0)
        })
}

// Sum only the first eight fields. Guest time is already in user/nice.
// Count I/O wait as idle, and reject counter resets and empty intervals.
fn ticks(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split_whitespace().skip(1);
    let mut busy = 0u64;
    let mut idle = 0u64;
    for i in 0..8 {
        let n = parts.next()?.parse::<u64>().ok()?;
        if matches!(i, 3 | 4) {
            idle = idle.checked_add(n)?;
        } else {
            busy = busy.checked_add(n)?;
        }
    }
    Some((busy, idle))
}

fn capacity(total: u64, free: u64) -> Option<Value> {
    Some(json!({"used_bytes":total.checked_sub(free)?, "total_bytes":total}))
}

fn memory(info: &str, total: &str, available: &str) -> Option<Value> {
    let bytes = |field: &str| {
        let mut parts = info
            .lines()
            .find_map(|l| l.strip_prefix(field))?
            .split_whitespace();
        let n = parts.next()?.parse::<u64>().ok()?;
        (parts.next()? == "kB").then_some(n)?.checked_mul(1024)
    };
    capacity(bytes(total)?, bytes(available)?)
}

#[cfg(target_os = "linux")]
fn storage() -> Option<Value> {
    let mut out = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is NUL-terminated and statvfs initializes out on success.
    let v = unsafe {
        if libc::statvfs(c"/".as_ptr(), out.as_mut_ptr()) != 0 {
            return None;
        }
        out.assume_init()
    };
    let mut data = capacity(
        v.f_blocks.checked_mul(v.f_frsize)?,
        v.f_bfree.checked_mul(v.f_frsize)?,
    )?;
    data["available_bytes"] = json!(v.f_bavail.checked_mul(v.f_frsize)?);
    Some(data)
}

fn readings(root: &Path, before: &str, after: &str) -> Value {
    let usage = |name: &str| {
        let find = |s: &str| s.lines().find(|l| l.starts_with(name)).and_then(ticks);
        let (b0, i0) = find(before)?;
        let (b1, i1) = find(after)?;
        let busy = b1.checked_sub(b0)?;
        let total = busy.checked_add(i1.checked_sub(i0)?)?;
        (total > 0).then(|| (1000.0 * busy as f64 / total as f64).round() / 10.0)
    };
    let cores: Vec<_> = after
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.strip_prefix("cpu"))
        .filter_map(|s| s.parse::<u32>().ok())
        .map(|id| json!({"id":id, "percent":usage(&format!("cpu{id} "))}))
        .collect();
    let mem = fs::read_to_string(root.join("proc/meminfo")).unwrap_or_default();
    let freq = root.join("sys/devices/system/cpu/cpufreq/policy0");
    let mhz = |file: &str| number(&freq.join(file)).map(|n| n as f64 / 1000.0);
    let mut cooling = thermal(root);
    cooling["critical_celsius"] = json!(critical_temperature(
        &root.join("sys/class/thermal/thermal_zone0")
    ));
    let load = fs::read_to_string(root.join("proc/loadavg"))
        .ok()
        .and_then(|s| {
            let mut fields = s.split_whitespace();
            let mut next = || {
                fields
                    .next()?
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
            };
            Some([next()?, next()?, next()?])
        });
    json!({
        "schema_version":1,
        "thermal":cooling,
        "cpu":{"percent":usage("cpu "), "cores":cores, "frequency_mhz":mhz("scaling_cur_freq"),
            "max_mhz":mhz("scaling_max_freq"), "load_average":load},
        "ram":memory(&mem,"MemTotal:","MemAvailable:"),
        "swap":memory(&mem,"SwapTotal:","SwapFree:")
    })
}

#[cfg(target_os = "linux")]
pub fn snapshot() -> Value {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    let stat = || fs::read_to_string("/proc/stat").unwrap_or_default();
    let start = Instant::now();
    let before = stat();
    std::thread::sleep(Duration::from_millis(250));
    let after = stat();
    let elapsed = start.elapsed();
    let mut data = readings(Path::new("/"), &before, &after);
    data["sample_ms"] = json!(elapsed.as_millis());
    data["timestamp_ms"] = json!(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_millis()));
    data["storage"] = json!(storage());
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samples_cpu_memory_and_limits_without_assuming_hardware() {
        let root = std::env::temp_dir().join(format!("device-stats-{}", std::process::id()));
        for (file,value) in [
            ("proc/meminfo","MemTotal: 8000 kB\nMemFree: 30 kB\nMemAvailable: 3000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n"),
            ("proc/loadavg","0.4 0.3 0.2 1/75 123"),
            ("sys/class/thermal/thermal_zone0/trip_point_2_type","critical\n"),
            ("sys/class/thermal/thermal_zone0/trip_point_2_temp","95000"),
            ("sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq","2400000"),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path,value).unwrap();
        }
        let before = "cpu  1 0 1 10 0 0 0 0 0\ncpu0 1 0 1 10 0 0 0 0";
        let after = "cpu  2 0 2 15 1 0 0 0 1\ncpu0 1 0 1 12 0 0 0 0\ncpu2 1 1 1 1 1 1 1 1\nintr 4";
        let data = readings(&root, before, after);
        assert_eq!(data["cpu"]["percent"], 25.0);
        assert_eq!(
            data["cpu"]["cores"],
            json!([{"id":0,"percent":0.0},{"id":2,"percent":null}])
        );
        assert_eq!(data["ram"]["used_bytes"], 5000 * 1024);
        assert_eq!(data["swap"]["total_bytes"], 0);
        assert_eq!(data["thermal"]["critical_celsius"], 95.0);
        assert_eq!(data["cpu"]["max_mhz"], 2400.0);
        assert_eq!(data["cpu"]["load_average"], json!([0.4, 0.3, 0.2]));
        fs::remove_dir_all(&root).unwrap();
        for (a, b) in [
            (after, before),
            (before, before),
            ("", after),
            ("cpu  broken", before),
        ] {
            let invalid = readings(&root, a, b);
            assert!(invalid["cpu"]["percent"].is_null());
            assert!(invalid["thermal"]["critical_celsius"].is_null());
            assert!(invalid["ram"].is_null());
        }
        assert!(capacity(3, 4).is_none());
    }
}
