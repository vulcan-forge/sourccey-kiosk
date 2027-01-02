//! Factory QA reads the active host's snapshots. No camera, motor, I²C or
//! serial device is reopened. Only the requesting kiosk receives the previews.
use crate::{
    drivers::{
        audio,
        cameras::{Cameras, Frame},
    },
    telemetry::Sensors,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{io, sync::Arc, time::Duration};

pub fn check(
    section: &str,
    sensors: &Sensors,
    cameras: &Cameras,
    sound_test: super::AudioCheck<'_>,
    report: &mut dyn FnMut(Value) -> io::Result<()>,
) -> io::Result<()> {
    let mut ui = Ui {
        report,
        sleep: std::thread::sleep,
    };
    match section {
        "battery" | "imu" | "lidar" => check_stream(
            section,
            || {
                if section == "lidar" {
                    sensors.snapshot()
                } else {
                    sensors.status()
                }
            },
            &mut ui,
        ),
        "audio" => {
            (ui.report)(json!({"stage":"Audio · checking connections"}))?;
            let connected = audio::presence()
                .map_err(|err| io::Error::other(format!("Cannot check audio profile: {err}")))?;
            check_audio(connected, &mut ui)?;
            match sound_test {
                super::AudioCheck::Connections => Ok(()), // Legacy clients only requested connection checks.
                super::AudioCheck::Tones(None) => {
                    Err(io::Error::other("Audio service unavailable"))
                }
                super::AudioCheck::Tones(Some(audio)) => audio.qa(ui.report),
            }
        }
        "cameras" => check_cameras(|| cameras.frames(), &mut ui),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unknown sensor QA section",
        )),
    }
}

// Every frame is also a cancellation/lease checkpoint. Always propagate a
// rejected report immediately, even while continuing past a broken camera.
struct Ui<'a> {
    report: &'a mut dyn FnMut(Value) -> io::Result<()>,
    sleep: fn(Duration),
}
impl Ui<'_> {
    fn show(&mut self, frame: Value) -> io::Result<()> {
        (self.report)(frame)?;
        (self.sleep)(Duration::from_millis(100));
        Ok(())
    }
    fn label(&mut self, stage: &str, detail: &str) -> io::Result<()> {
        for _ in 0..10 {
            self.show(json!({"stage":stage,"detail":detail}))?;
        }
        Ok(())
    }
}

fn check_audio(connected: [bool; 2], ui: &mut Ui<'_>) -> io::Result<()> {
    for (name, found) in ["speaker", "microphone"].into_iter().zip(connected) {
        if !found {
            return Err(io::Error::other(format!(
                "Missing or ambiguous {name} device"
            )));
        }
        (ui.report)(json!({"stage":format!("Checking {name}")}))?;
    }
    Ok(())
}

fn check_stream(section: &str, mut read: impl FnMut() -> Value, ui: &mut Ui<'_>) -> io::Result<()> {
    let (intro, required, ticks) = match section {
        "battery" => ("Battery · reading gauge", 1, 60),
        "imu" => ("Verifying IMU", 3, 30),
        "lidar" => ("LiDAR · reading front scanner", 10, 50),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let mut progress = json!({"stage":intro});
    let mut last = None;
    let mut count = 0;
    for _ in 0..ticks {
        ui.show(progress.clone())?;
        let snapshot = read();
        let item = &snapshot[section];
        if item["healthy"] != true {
            if item["error"] == "no sample" && count == 0 {
                continue;
            }
            return Err(io::Error::other(format!(
                "{section} unavailable: {}",
                item["error"].as_str().unwrap_or("invalid sample")
            )));
        }
        if section == "battery" {
            let v = item["voltage"]
                .as_f64()
                .filter(|v| (6.0..=18.0).contains(v))
                .ok_or_else(|| io::Error::other("Invalid pack voltage"))?;
            return ui.label("Battery · pack voltage", &format!("{v:.2} V"));
        }
        let data = if section == "imu" {
            item
        } else {
            &item["scan"]
        };
        // Polling the same cached value twice does not count as two readings.
        let stamp = data["timestamp_ns"]
            .as_u64()
            .filter(|t| *t > 0)
            .ok_or_else(|| io::Error::other("Missing sensor timestamp"))?;
        if last.is_some_and(|previous| stamp <= previous) {
            continue;
        }
        last = Some(stamp);
        count += 1;
        if section == "imu" {
            let detail = inertial(data)?;
            if count == required {
                return ui.label("IMU · acceleration", &detail);
            }
        } else {
            progress = lidar(data)?;
            if count == required {
                return ui.show(progress);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("Insufficient fresh {section} readings ({count}/{required})"),
    ))
}
fn inertial(item: &Value) -> io::Result<String> {
    for field in ["accel_m_s2", "gyro_rad_s", "mag_uT"] {
        if !item[field]
            .as_array()
            .is_some_and(|v| v.len() == 3 && v.iter().all(Value::is_number))
        {
            return Err(io::Error::other(format!("Invalid IMU {field} sample")));
        }
    }
    let axes = item["accel_m_s2"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| format!("{:.2}", v.as_f64().unwrap()))
        .collect::<Vec<_>>();
    Ok(format!("{} m/s²", axes.join(" · ")))
}
fn lidar(scan: &Value) -> io::Result<Value> {
    let hz = scan["rotation_hz"]
        .as_f64()
        .filter(|h| *h > 0.)
        .ok_or_else(|| io::Error::other("Invalid LiDAR speed"))?;
    let points = scan["points"]
        .as_array()
        .ok_or_else(|| io::Error::other("No LiDAR scan"))?;
    let valid: Vec<_> = points
        .iter()
        .filter_map(|p| {
            let (angle, metres) = (p[0].as_f64()?, p[1].as_f64()?);
            ((0.0..360.0).contains(&angle) && metres > 0.)
                .then_some([(angle * 10.).round() / 10., metres])
        })
        .collect();
    if valid.is_empty() {
        return Err(io::Error::other("No valid LiDAR returns"));
    }
    let count = valid.len();
    let preview: Vec<_> = valid.into_iter().step_by(count.div_ceil(150)).collect();
    Ok(
        json!({"stage":"LiDAR · front scanner","detail":format!("{count} returns · {hz:.1} Hz"),"points":preview}),
    )
}

const CAMERAS: [(&str, &str); 5] = [
    ("front_left", "Front Left"),
    ("front_right", "Front Right"),
    ("front_bottom", "Front Bottom"),
    ("wrist_left", "Wrist Left"),
    ("wrist_right", "Wrist Right"),
];
fn check_cameras(mut read: impl FnMut() -> Vec<Frame>, ui: &mut Ui<'_>) -> io::Result<()> {
    let mut failures = Vec::new();
    for (name, label) in CAMERAS {
        let stage = format!("Camera · {label}");
        let mut previous = None;
        let mut received = 0;
        let mut error = "No fresh frame";
        let mut live = false;
        for _ in 0..30 {
            let mut frame = json!({"stage":stage});
            live = false;
            if let Some((_, bytes)) = read().into_iter().find(|(id, _)| *id == name) {
                // Keep the base64 preview under the existing 64 KiB kiosk
                // message budget. Never truncate a compressed JPEG.
                if bytes.len() > 42_000 {
                    error = "JPEG exceeds preview limit";
                } else if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
                    error = "Invalid JPEG";
                } else {
                    live = true;
                    if !previous
                        .as_ref()
                        .is_some_and(|prev| Arc::ptr_eq(prev, &bytes))
                    {
                        received += 1;
                    }
                    frame["image"] = Value::String(STANDARD.encode(bytes.as_slice()));
                    previous = Some(bytes);
                    error = "Insufficient fresh frames";
                }
            }
            ui.show(frame)?;
        }
        eprintln!("Maintenance qa camera {name} fresh_frames={received} live={live}");
        if received < 3 || !live {
            failures.push(format!("{label} · {error}"));
            ui.label(&format!("{stage} · failed"), error)?;
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(failures.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ui(report: &mut dyn FnMut(Value) -> io::Result<()>) -> Ui<'_> {
        Ui {
            report,
            sleep: |delay| assert!(delay <= Duration::from_millis(200)),
        }
    }
    fn discard(_: Value) -> io::Result<()> {
        Ok(())
    }
    #[test]
    fn pack_voltage_and_device_presence_fail_closed() {
        for (v, valid) in [
            (6., true),
            (12.8, true),
            (18., true),
            (5.99, false),
            (18.1, false),
        ] {
            assert_eq!(
                check_stream(
                    "battery",
                    || json!({"battery":{"healthy":true,"voltage":v}}),
                    &mut ui(&mut discard)
                )
                .is_ok(),
                valid
            );
        }
        assert!(check_stream(
            "battery",
            || json!({"battery":{"healthy":false,"voltage":12.8}}),
            &mut ui(&mut discard)
        )
        .is_err());
        assert!(check_audio([true, true], &mut ui(&mut discard)).is_ok());
        assert!(check_audio([false, true], &mut ui(&mut discard)).is_err());
        assert!(check_audio([true, false], &mut ui(&mut discard)).is_err());
    }
    #[test]
    fn imu_requires_three_distinct_complete_samples() {
        let sample = |ts: u64| json!({"imu":{"healthy":true,"timestamp_ns":ts,"accel_m_s2":[0,1,9.8],"gyro_rad_s":[0,0,0],"mag_uT":[5,6,7]}});
        let mut n = 0;
        check_stream(
            "imu",
            || {
                n += 1;
                sample(n)
            },
            &mut ui(&mut discard),
        )
        .unwrap();
        assert_eq!(n, 3);
        let stale = check_stream("imu", || sample(1), &mut ui(&mut discard)).unwrap_err();
        assert_eq!(stale.kind(), io::ErrorKind::TimedOut);
        let mut broken = sample(1);
        broken["imu"]["gyro_rad_s"] = json!([1, 2]);
        assert!(check_stream("imu", || broken.clone(), &mut ui(&mut discard)).is_err());
    }
    #[test]
    fn lidar_skips_zero_returns_and_bounds_preview() {
        let points: Vec<_> = (0..720).map(|n| [n as f64 / 2., 2.5, 7.]).collect();
        let scan = json!({"timestamp_ns":1,"rotation_hz":10.,"points":points});
        let preview = lidar(&scan).unwrap();
        assert_eq!(preview["points"][0], json!([0., 2.5]));
        assert!(preview["points"].as_array().unwrap().len() <= 150);
        assert!(lidar(&json!({"rotation_hz":10.,"points":[[21,0,1],[23,0,4]]})).is_err());
        let mut n = 0;
        check_stream("lidar",||{
            n+=1;
            json!({"lidar":{"healthy":true,"scan":{"timestamp_ns":n,"rotation_hz":10.,"points":[[21,1,1]]}}})
        },&mut ui(&mut discard)).unwrap();
        assert_eq!(n, 10);
    }
    fn frames() -> Vec<Frame> {
        CAMERAS
            .map(|(name, _)| (name, Arc::new(vec![0xff, 0xd8, 0x42, 0xff, 0xd9])))
            .into()
    }
    #[test]
    fn camera_preview_reports_all_five_and_never_recounts_a_stale_frame() {
        let mut labels = std::collections::HashSet::new();
        check_cameras(
            frames,
            &mut ui(&mut |v| {
                let image = STANDARD.decode(v["image"].as_str().unwrap()).unwrap();
                assert_eq!(image, [0xff, 0xd8, 0x42, 0xff, 0xd9]);
                labels.insert(v["stage"].as_str().unwrap().to_owned());
                Ok(())
            }),
        )
        .unwrap();
        assert_eq!(labels.len(), 5);
        let stale = frames();
        let err = check_cameras(
            || {
                let mut other = frames();
                other[0] = stale[0].clone();
                other[1].1 = Arc::from(vec![0; 42_001]);
                other.remove(2);
                other
            },
            &mut ui(&mut discard),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("Front Left")
                && err.contains("Front Right")
                && err.contains("Front Bottom")
        );
        assert!(!err.contains("Wrist"));
    }
    #[test]
    fn callback_failure_cancels_without_visiting_remaining_devices() {
        let mut n = 0;
        let err = check_cameras(
            frames,
            &mut ui(&mut |_| {
                n += 1;
                Err(io::ErrorKind::Interrupted.into())
            }),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(n, 1);
    }
}
