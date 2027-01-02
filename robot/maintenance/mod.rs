//! Exclusive jobs run on the hardware owner. The independent kiosk socket
//! worker renews or invalidates the lease, even during a long measurement.
mod homing;
mod motion;
mod sensors;
use crate::{drivers::cameras::Cameras, telemetry::Sensors};
use serde_json::{json, Value};
use std::{
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};
type Report<'a> = dyn FnMut(Value) -> io::Result<()> + 'a;

fn checkpoint(f: &mut Report<'_>) -> io::Result<()> {
    f(Value::Null)
}
fn wait(f: &mut Report<'_>, ms: u64) -> io::Result<()> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        checkpoint(f)?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        thread::sleep(left.min(Duration::from_millis(20)));
    }
}

#[derive(Clone, Copy)]
pub enum AudioCheck<'a> {
    Connections,
    Tones(Option<&'a crate::drivers::audio::Audio>),
}

pub struct Bench<'a> {
    pub root: &'a Path,
    pub chip: Option<i32>,
    pub sensors: &'a Sensors,
    pub cameras: &'a Cameras,
}
const CHECKS: [&str; 9] = [
    "imu",
    "calibration",
    "arms",
    "lift",
    "wheels",
    "battery",
    "audio",
    "lidar",
    "cameras",
];
fn is_motion(name: &str) -> bool {
    CHECKS[1..5].contains(&name)
}
impl Bench<'_> {
    // Keep existing callers on the sequential motion plan.
    pub fn run(&self, job: &str, section: Option<&str>, report: &mut Report<'_>) -> io::Result<()> {
        self.run_with_cadence(job, section, report, false)
    }

    pub fn run_with_cadence(
        &self,
        job: &str,
        section: Option<&str>,
        report: &mut Report<'_>,
        staggered_arms: bool,
    ) -> io::Result<()> {
        self.run_with_options(
            job,
            section,
            report,
            staggered_arms,
            AudioCheck::Connections,
        )
    }

    pub fn run_with_options(
        &self,
        job: &str,
        section: Option<&str>,
        report: &mut Report<'_>,
        staggered_arms: bool,
        sound_test: AudioCheck<'_>,
    ) -> io::Result<()> {
        checkpoint(report)?;
        if section.is_some_and(|n| job != "qa" || !CHECKS.contains(&n)) {
            return Err(io::Error::other("Unknown QA section"));
        }
        if self
            .root
            .join(crate::calibration::homing::PENDING)
            .try_exists()?
            && !matches!(job, "untorque" | "inspectCalibration")
        {
            return Err(io::Error::other(
                "Homing recovery required. Check homing-pending.json before use.",
            ));
        }
        match job {
            "checkHoming" => return homing::check_home(self.root, report),
            "homeCalibration" => return homing::home(self.root, report),
            "homeFull" => {
                if self.chip.is_none() {
                    return Err(io::Error::other("Verify lift GPIO before calibration"));
                }
                return motion::home_full(self.root, self.chip, report, staggered_arms);
            }
            "captureCalibration" | "inspectCalibration" => {
                return motion::measure(self.root, job == "captureCalibration", report)
            }
            "untorque" => return motion::release(report),
            "calibrate" | "full" => return motion::calibrate(self.root, self.chip, job, report),
            "qa" => {}
            _ => return Err(io::Error::other("Unknown job")),
        }
        self.qa(section, report, sound_test)
    }
    fn qa(
        &self,
        section: Option<&str>,
        report: &mut Report<'_>,
        sound_test: AudioCheck<'_>,
    ) -> io::Result<()> {
        let mut failures = Vec::new();
        for name in CHECKS {
            let precheck = name == "imu" && section.is_some_and(is_motion);
            if section.is_some_and(|s| s != name) && !precheck {
                continue;
            }
            report(json!({"section":name,"outcome":"running","stage":format!("Checking {name}")}))?;
            let result = if is_motion(name) {
                motion::qa(name, self.root, self.chip, report)
            } else {
                sensors::check(name, self.sensors, self.cameras, sound_test, report)
            };
            checkpoint(report)?;
            match result {
                Ok(()) => report(json!({"section":name,"outcome":"passed"}))?,
                Err(e) => {
                    report(json!({"section":name,"outcome":"failed","reason":e.to_string()}))?;
                    if is_motion(name) || name == "imu" {
                        return Err(e);
                    }
                    failures.push(format!("{name}: {e}"))
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other(failures.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_interrupts_wait_before_sleep() {
        let mut calls = 0;
        assert!(wait(
            &mut |_| {
                calls += 1;
                Err(io::Error::other("stop"))
            },
            1000
        )
        .is_err());
        assert_eq!(calls, 1);
    }
}
