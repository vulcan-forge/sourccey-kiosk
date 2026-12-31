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

fn cpu_ids(stat: &str) -> Vec<u32> {
    stat.lines()
        .filter_map(|line| {
            line.split_whitespace()
                .next()?
                .strip_prefix("cpu")?
                .parse()
                .ok()
        })
        .collect()
}

// On the Pi's tick-accounting kernel, periodic USB work can line up with
// scheduler ticks. Busy ticks then spike even at steady hardware cycle
// counts. NO_HZ idle time tracks elapsed idle intervals independently.
fn utilization(before: (u64, u64), after: (u64, u64), budget: f64) -> Option<f64> {
    let busy = after.0.checked_sub(before.0)?;
    let idle = after.1.checked_sub(before.1)?;
    // Idle and I/O wait can each round up by one exported clock tick.
    if !budget.is_finite()
        || budget <= 0.0
        || (busy == 0 && idle == 0)
        || idle as f64 > budget + 2.0
    {
        return None;
    }
    Some((1000.0 * (1.0 - idle as f64 / budget).max(0.0)).round() / 10.0)
}

fn readings(root: &Path, before: &str, after: &str, ticks_per_cpu: f64) -> Value {
    let usage = |name: &str, count: usize| {
        let find = |s: &str| s.lines().find(|l| l.starts_with(name)).and_then(ticks);
        utilization(find(before)?, find(after)?, ticks_per_cpu * count as f64)
    };
    let ids = cpu_ids(after);
    let total = if ids == cpu_ids(before) {
        usage("cpu ", ids.len())
    } else {
        None // CPU hotplug changes the available capacity mid-sample.
    };
    let cores: Vec<_> = ids
        .iter()
        .map(|id| json!({"id":id, "percent":usage(&format!("cpu{id} "),1)}))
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
        "cpu":{"percent":total, "cores":cores, "frequency_mhz":mhz("scaling_cur_freq"),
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
    // /proc/stat uses USER_HZ, distinct from the kernel's CONFIG_HZ.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let mut data = readings(
        Path::new("/"),
        &before,
        &after,
        elapsed.as_secs_f64() * hz as f64,
    );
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
    fn distinguishes_timer_alignment_from_real_load() {
        // Same idle time during a 500 ms four-core sample, with and without
        // the timer landing in softirq work. Then load one additional core.
        for busy in [0, 1, 41] {
            assert_eq!(utilization((0, 0), (busy, 193), 200.0), Some(3.5));
        }
        assert_eq!(utilization((0, 0), (51, 143), 200.0), Some(28.5));
        assert_eq!(utilization((0, 0), (50, 0), 50.0), Some(100.0));
        assert_eq!(utilization((0, 0), (0, 26), 25.1), Some(0.0));
        assert_eq!(utilization((0, 0), (1, 40), 25.0), None);
        assert_eq!(utilization((0, 0), (1, 0), -1.0), None);
    }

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
        let before = "cpu  1 0 1 10 0 0 0 0 0\ncpu0 1 0 1 10 0 0 0 0\ncpu2 0 0 0 0 0 0 0 0";
        let after = "cpu  2 0 2 15 1 0 0 0 1\ncpu0 1 0 1 14 0 0 0 0\ncpu2 1 0 1 1 1 0 0 0\nintr 4";
        let data = readings(&root, before, after, 4.0);
        assert_eq!(data["cpu"]["percent"], 25.0);
        assert_eq!(
            data["cpu"]["cores"],
            json!([{"id":0,"percent":0.0},{"id":2,"percent":50.0}])
        );
        let hotplug = readings(&root, before.split("\ncpu2").next().unwrap(), after, 4.0);
        assert!(hotplug["cpu"]["percent"].is_null());
        assert!(hotplug["cpu"]["cores"][1]["percent"].is_null());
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
            let invalid = readings(&root, a, b, 4.0);
            assert!(invalid["cpu"]["percent"].is_null());
            assert!(invalid["thermal"]["critical_celsius"].is_null());
            assert!(invalid["ram"].is_null());
        }
        assert!(capacity(3, 4).is_none());
    }
}
