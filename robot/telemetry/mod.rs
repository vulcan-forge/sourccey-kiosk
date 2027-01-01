//! Latest-only telemetry. No blocking bus calls in the consumer.
#[cfg(any(target_os = "linux", test))]
pub mod device;
#[cfg(any(target_os = "linux", test))]
pub(crate) mod i2c;

use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(any(target_os = "linux", test))]
pub(crate) fn timestamp_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

/// Reuse the publisher's motor entries while readings remain available.
/// Drop missing readings immediately, including partial arm disconnects.
/// Pass an initially empty object owned exclusively by this function.
pub fn update_motors(
    motors: &mut Value,
    state: &[Option<f32>; 16],
    faults: &crate::control::TravelFaults,
    age_ms: u64,
) {
    if !motors.is_object() {
        *motors = json!({});
    }
    let entries = motors.as_object_mut().expect("publisher motor map");
    let age = age_ms as f64 / 1000.;
    if entries.len() == 12
        && state[..12].iter().all(Option::is_some)
        && faults.iter().all(Option::is_none)
    {
        for item in entries.values_mut() {
            let map = item.as_object_mut().expect("motor entry");
            if map.len() > 2 {
                map.remove("outside_travel");
            }
            *map.get_mut("age_s").expect("motor age") = json!(age);
        }
        return;
    }
    // Keep the common case allocation-free, including a resting joint
    // outside travel. Rebuild an entry only if its diagnostic changes.
    for ((column, reading), fault) in crate::networking::COLUMNS[..12]
        .iter()
        .zip(state)
        .zip(faults)
    {
        let key = column.trim_end_matches(".pos");
        // Preserve raw diagnostics even when the resting shoulder is
        // within the one-count measurement tolerance.
        let fault = *fault;
        if reading.is_none() && fault.is_none() {
            entries.remove(key);
            continue;
        }
        if let Some(item) = entries.get_mut(key) {
            *item.get_mut("age_s").expect("motor age") = json!(age);
            if let Some(fault) = fault {
                let old = &item["outside_travel"];
                if old["ticks"] != fault.ticks || old["min"] != fault.min || old["max"] != fault.max
                {
                    item["outside_travel"] = json!(fault);
                }
            } else if let Some(map) = item.as_object_mut() {
                map.remove("outside_travel");
            }
        } else {
            let mut item = json!({"connected":true,"age_s":age});
            if let Some(fault) = fault {
                item["outside_travel"] = json!(fault);
            }
            entries.insert(key.into(), item);
        }
    }
}

const NAMES: [&str; 3] = ["battery", "imu", "lidar"];
const TTL: [Duration; 3] = [
    Duration::from_secs(15),
    Duration::from_secs(2),
    Duration::from_secs(1),
];
struct Sample {
    at: Instant,
    data: Value,
    #[cfg(any(target_os = "linux", test))]
    laser: Option<crate::drivers::lidar::Scan>,
}
#[derive(Default, Clone)]
struct Cache(Arc<Mutex<[Option<Arc<Sample>>; 3]>>);

impl Cache {
    #[cfg(any(target_os = "linux", test))]
    fn publish(&self, index: usize, result: std::io::Result<Value>) {
        self.store(index, result, None);
    }

    #[cfg(any(target_os = "linux", test))]
    fn store(
        &self,
        index: usize,
        result: std::io::Result<Value>,
        laser: Option<crate::drivers::lidar::Scan>,
    ) {
        let mut data = match result {
            Ok(mut value) => {
                value["error"] = Value::Null;
                value
            }
            Err(e) => json!({"error":e.to_string()}),
        };
        data["sampled_at"] = json!(timestamp_ns() as f64 / 1e9);
        let sample = Arc::new(Sample {
            at: Instant::now(),
            data,
            laser,
        });
        let old = self
            .0
            .lock()
            .unwrap()
            .get_mut(index)
            .unwrap()
            .replace(sample);
        drop(old);
    }

    fn snapshot(&self, now: Instant, scan: bool) -> Value {
        self.read(now, scan, None)
    }
    fn read(
        &self,
        now: Instant,
        scan: bool,
        mut wire: Option<&mut Option<Box<serde_json::value::RawValue>>>,
    ) -> Value {
        if let Some(out) = wire.as_mut() {
            **out = None;
        }

        // Copy only handles under the lock. Slow readers never stall producers.
        let entries = self.0.lock().unwrap().clone();
        let mut result = json!({"schema_version":1});
        for (index, entry) in entries.iter().enumerate() {
            let age = entry.as_ref().map(|s| now.saturating_duration_since(s.at));
            let fresh = age.is_some_and(|a| a < TTL[index]);
            let mut item = match entry {
                Some(s) if !fresh => {
                    json!({"sampled_at":s.data["sampled_at"],"error":"stale telemetry"})
                }
                Some(s) if index == 2 => Self::laser_status(s, scan),
                Some(s) => s.data.clone(),
                None => json!({"error":"no sample"}),
            };
            item["age_s"] = json!(age.map(|a| a.as_secs_f64()));
            item["healthy"] = json!(fresh && item["error"].is_null());
            item["enabled"] = json!(cfg!(target_os = "linux"));
            if index == 2 && !fresh {
                item["scan"] = Value::Null;
            }
            #[cfg(any(target_os = "linux", test))]
            if index == 2 && fresh {
                if let (Some(out), Some(points)) = (
                    wire.as_deref_mut(),
                    entry.as_ref().and_then(|s| s.laser.as_ref()),
                ) {
                    #[derive(serde::Serialize)]
                    struct Lidar<'a> {
                        #[serde(flatten)]
                        fields: &'a Value,
                        scan: &'a crate::drivers::lidar::Scan,
                    }
                    item.as_object_mut().unwrap().remove("scan");
                    *out = Some(
                        serde_json::value::to_raw_value(&Lidar {
                            fields: &item,
                            scan: points,
                        })
                        .expect("numeric LiDAR fields"),
                    );
                }
            }
            result[NAMES[index]] = item;
        }
        result
    }
    fn laser_status(sample: &Sample, scan: bool) -> Value {
        let mut result =
            json!({"sampled_at":sample.data["sampled_at"],"error":sample.data["error"]});
        #[cfg(any(target_os = "linux", test))]
        let points = sample.laser.as_ref().filter(|_| scan).map(|s| s.json());
        #[cfg(not(any(target_os = "linux", test)))]
        let points: Option<Value> = {
            let _ = scan;
            None
        };
        result["scan"] = points.unwrap_or(Value::Null);
        result
    }
}

pub struct Sensors {
    cache: Cache,
    #[cfg(target_os = "linux")]
    workers: workers::Group,
}
impl Sensors {
    pub fn start() -> Self {
        let cache = Cache::default();
        Self {
            #[cfg(target_os = "linux")]
            workers: workers::Group::start(&cache),
            cache,
        }
    }
    /// Serialize one bounded scan per sensor refresh. The publisher retains
    /// just these bytes and reuses them across all intervening video frames.
    pub fn wire(&self, lidar: &mut Option<Box<serde_json::value::RawValue>>) -> Value {
        self.cache.read(Instant::now(), false, Some(lidar))
    }
    pub fn snapshot(&self) -> Value {
        self.cache.snapshot(Instant::now(), true)
    }
    /// Compact status suitable for kiosk IPC, without copying LiDAR returns.
    pub fn status(&self) -> Value {
        self.cache.snapshot(Instant::now(), false)
    }
}
#[cfg(target_os = "linux")]
impl Drop for Sensors {
    fn drop(&mut self) {
        self.workers.stop();
    }
}

#[cfg(target_os = "linux")]
mod workers {
    use super::*;
    use crate::drivers::{battery, imu, lidar};
    use std::{
        io,
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };
    pub(super) struct Group {
        stopped: Arc<AtomicBool>,
        threads: Vec<thread::JoinHandle<()>>,
    }
    type Worker = fn(&Cache, &AtomicBool) -> io::Result<()>;
    impl Group {
        pub(super) fn start(cache: &Cache) -> Self {
            let mut group = Self {
                stopped: Arc::default(),
                threads: Vec::with_capacity(3),
            };
            let jobs: [Worker; 3] = [gauge, inertial, laser];
            for (index, job) in jobs.into_iter().enumerate() {
                let stop = group.stopped.clone();
                let output = cache.clone();
                let task = thread::Builder::new()
                    .name(NAMES[index].into())
                    .spawn(move || {
                        while !stop.load(Ordering::Acquire) {
                            if let Err(e) = job(&output, &stop) {
                                output.publish(index, Err(e));
                                thread::park_timeout(Duration::from_secs(5));
                            }
                        }
                    });
                match task {
                    Ok(t) => group.threads.push(t),
                    Err(e) => cache.publish(index, Err(e)),
                }
            }
            group
        }
        pub(super) fn stop(&mut self) {
            self.stopped.store(true, Ordering::Release);
            for worker in &self.threads {
                worker.thread().unpark();
            }
            // A wedged kernel I2C transaction must never hold up shutdown.
            // The blocked worker retains its own fd and closes it on exit.
            let deadline = Instant::now() + Duration::from_millis(250);
            for worker in self.threads.drain(..) {
                while !worker.is_finished() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(2));
                }
                if worker.is_finished() {
                    let _ = worker.join();
                }
            }
        }
    }
    fn gauge(out: &Cache, stop: &AtomicBool) -> io::Result<()> {
        let bus = i2c::Device::open()?;
        while !stop.load(Ordering::Acquire) {
            out.publish(0, Ok(battery::read(&bus)?));
            thread::park_timeout(Duration::from_secs(5));
        }
        Ok(())
    }
    fn inertial(out: &Cache, stop: &AtomicBool) -> io::Result<()> {
        let bus = i2c::Device::open()?;
        imu::configure(&bus)?;
        let mut success = Instant::now();
        while !stop.load(Ordering::Acquire) {
            thread::park_timeout(Duration::from_millis(100));
            if stop.load(Ordering::Acquire) {
                break;
            }
            match imu::read(&bus, timestamp_ns()) {
                Ok(data) => {
                    out.publish(1, Ok(data));
                    success = Instant::now()
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && success.elapsed() < TTL[1] => {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn laser(out: &Cache, stop: &AtomicBool) -> io::Result<()> {
        let mut serial = lidar::serial::open()?;
        let mut rx = lidar::Receiver::default();
        let mut buffer = [0; 4096];
        let mut last = Instant::now();
        while !stop.load(Ordering::Acquire) {
            let n = lidar::serial::read(&mut serial, &mut buffer)?;
            if let Some(scan) = rx.feed(&buffer[..n]) {
                out.store(2, Ok(json!({})), Some(scan));
                last = Instant::now();
            } else if last.elapsed() >= Duration::from_secs(2) {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bus_reply_survives_invalid_pose_but_not_a_failed_read() {
        let mut map = json!({});
        let mut state = [Some(0.); 16];
        let mut faults = [None; 12];
        let key = "left_shoulder_lift";
        state[1] = None;
        faults[1] = Some(crate::calibration::TravelFault {
            ticks: 3809,
            min: 53,
            max: 3800,
        });
        update_motors(&mut map, &state, &faults, 5);
        assert_eq!(map[key]["connected"], true);
        assert_eq!(map[key]["outside_travel"]["ticks"], 3809);
        assert_eq!(state[1], None);
        faults[1].as_mut().unwrap().ticks = 3801;
        update_motors(&mut map, &[Some(-100.); 16], &faults, 5);
        assert_eq!(map[key]["outside_travel"]["ticks"], 3801);
        update_motors(&mut map, &[Some(1.); 16], &[None; 12], 6);
        assert!(map[key].get("outside_travel").is_none());
        update_motors(&mut map, &state, &faults, 7);
        update_motors(&mut map, &state, &[None; 12], 8);
        assert!(map.get(key).is_none());
    }
    #[test]
    fn motor_status_tracks_partial_disconnect_and_recovery() {
        let mut data = json!({});
        let mut state = [Some(0.); 16];
        update_motors(&mut data["motors"], &state, &[None; 12], 3);
        assert_eq!(data["motors"].as_object().unwrap().len(), 12);
        update_motors(&mut data["motors"], &state, &[None; 12], 20);
        assert!(data["motors"]
            .as_object()
            .unwrap()
            .values()
            .all(|item| item["age_s"] == 0.02));
        state[0] = None;
        update_motors(&mut data["motors"], &state, &[None; 12], 10);
        assert!(data["motors"].get("left_shoulder_pan").is_none());
        assert_eq!(data["motors"]["right_gripper"]["age_s"], 0.01);
        update_motors(&mut data["motors"], &[None; 16], &[None; 12], 4);
        assert_eq!(data["motors"], json!({}));
        update_motors(&mut data["motors"], &[Some(1.); 16], &[None; 12], 1);
        assert_eq!(
            data["motors"]["left_shoulder_pan"],
            json!({"connected": true, "age_s": 0.001})
        );
    }
    #[test]
    fn age_out_preserves_error_and_omits_stale_points() {
        let cache = Cache::default();
        assert_eq!(
            cache.snapshot(Instant::now(), true)["battery"]["healthy"],
            false
        );
        cache.store(2, Ok(json!({})), Some(crate::drivers::lidar::fixture()));
        cache.publish(1, Err(std::io::ErrorKind::BrokenPipe.into()));
        cache.publish(0, Ok(json!({"voltage":23.0})));
        let now = Instant::now();
        let full = cache.snapshot(now, true);
        assert_eq!(full["lidar"]["healthy"], true);
        assert!(full["lidar"]["scan"]["points"].is_array());
        assert_eq!(full["imu"]["healthy"], false);
        assert!(full["imu"]["error"].is_string());
        assert_eq!(cache.snapshot(now, false)["lidar"]["scan"], Value::Null);
        let mut raw = None;
        let mut compact = cache.read(now, false, Some(&mut raw));
        assert!(compact["lidar"].get("scan").is_none());
        compact["host_time_ms"] = json!(1000);
        let mut packet = Vec::new();
        crate::networking::encode_with_lidar(
            &mut packet,
            &[Some(0.); 16],
            &[],
            &compact,
            false,
            raw.as_deref(),
        )
        .unwrap();
        let decoded: Value =
            serde_json::from_str(crate::networking::encoded_telemetry(&packet).unwrap()).unwrap();
        // Compare both after the same wire round trip (decimal timestamps).
        let full: Value = serde_json::from_slice(&serde_json::to_vec(&full).unwrap()).unwrap();
        assert_eq!(decoded["lidar"], full["lidar"]);
        assert_eq!(decoded["battery"], full["battery"]);
        cache.read(now + TTL[2], false, Some(&mut raw));
        assert!(raw.is_none());
        let expired = cache.snapshot(now + TTL[2], true);
        assert_eq!(expired["battery"]["healthy"], true);
        assert_eq!(expired["lidar"]["healthy"], false);
        assert_eq!(expired["lidar"]["scan"], Value::Null);
        cache.publish(2, Err(std::io::ErrorKind::TimedOut.into()));
        let lost = cache.snapshot(Instant::now(), true);
        assert_eq!(lost["lidar"]["healthy"], false);
        assert_eq!(lost["lidar"]["scan"], Value::Null);
        assert_eq!(
            cache.snapshot(now + TTL[0], true)["battery"]["voltage"],
            Value::Null
        );
    }
}
