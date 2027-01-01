use super::Board;
use crate::{
    calibration::{ArmCalibration, LiftCalibration, Side},
    drivers::motors::{Arm, Base, LiftSensor},
    networking::Action,
};
use std::{io, path::Path};
struct JointBus {
    arm: Arm,
    cal: ArmCalibration,
    enabled: bool,
    valid_at_startup: bool,
}
pub struct Hardware {
    buses: [Option<JointBus>; 2],
    base: Option<Base>,
    lift: Option<(LiftSensor, LiftCalibration)>,
    chip: Option<i32>,
    state: [Option<f32>; 16],
    travel_faults: super::TravelFaults,
    velocity: [f64; 3],
    target: Option<f64>,
}
impl Hardware {
    /// Passive reads only. Never claim GPIO outputs or enable torque on startup.
    pub fn open(root: &Path, chip: Option<i32>) -> Self {
        let saved = crate::calibration::profile::Profile::read(root);
        let native = root.join("profile.json").exists();
        let buses = std::array::from_fn(|i| {
            let (side, name) = if i == 0 {
                (Side::Left, "left")
            } else {
                (Side::Right, "right")
            };
            let load = || -> io::Result<JointBus> {
                if root
                    .join(crate::calibration::homing::PENDING)
                    .try_exists()?
                {
                    return Err(io::Error::other("Homing recovery required"));
                }
                let cal = if native {
                    saved
                        .as_ref()
                        .map_err(|_| io::Error::other("Invalid native profile"))?
                        .arms[i]
                        .clone()
                } else {
                    ArmCalibration::load(
                        &root.join(format!("sourccey_follower/sourccey_{name}.json")),
                        side,
                    )?
                };
                let mut arm = Arm::open(side)?;
                arm.probe()?;
                // A resting servo can sit outside its calibrated travel. Keep the
                // passive bus for valid joints but preserve the startup interlock.
                let raw = arm.raw()?;
                let pose = cal.observation(raw);
                for (index, reading) in pose.iter().enumerate() {
                    if reading.is_none() {
                        let motor = cal.motors[index];
                        eprintln!(
                            "{name} {} at {} outside {}..={}; observation only",
                            crate::calibration::JOINTS[index],
                            raw[index],
                            motor.range_min,
                            motor.range_max
                        );
                    }
                }
                Ok(JointBus {
                    valid_at_startup: pose.iter().all(Option::is_some),
                    arm,
                    cal,
                    enabled: false,
                })
            };
            load()
                .map_err(|e| eprintln!("{name} unavailable: {e}"))
                .ok()
        });
        let lift = if native {
            saved.map(|v| v.lift)
        } else {
            LiftCalibration::load(&root.join("sourccey_z_actuator/sourccey_z_actuator.json"))
        }
        .and_then(|cal| LiftSensor::open().map(|sensor| (sensor, cal)))
        .map_err(|e| eprintln!("Lift unavailable: {e}"))
        .ok();
        Self {
            buses,
            base: None,
            lift,
            chip,
            state: [None; 16],
            travel_faults: [None; 12],
            velocity: [0.; 3],
            target: None,
        }
    }
}
// Report the same latched startup checks to the touchscreen before a tap.
fn startup_check(chip: Option<i32>, arms_ready: bool) -> Result<i32, &'static str> {
    match (chip, arms_ready) {
        (None, false) => {
            Err("Observation only. Motion is disabled and arm checks failed at startup.")
        }
        (None, true) => Err("Observation only. Motion is disabled on this robot."),
        (Some(_), false) => Err("Arm checks failed at startup. Check connections and calibration."),
        (Some(chip), true) => Ok(chip),
    }
}

#[test]
fn steering_requires_configuration_and_both_calibrated_arms() {
    assert!(startup_check(None, false).is_err());
    assert!(startup_check(None, true).is_err());
    assert!(startup_check(Some(0), false).is_err());
    assert_eq!(startup_check(Some(0), true), Ok(0));
}

impl Hardware {
    fn drive_chip(&self) -> Result<i32, &'static str> {
        let arms_ready = self
            .buses
            .iter()
            .all(|bus| bus.as_ref().is_some_and(|b| b.valid_at_startup));
        startup_check(self.chip, arms_ready)
    }
}
impl Board for Hardware {
    fn start_blocker(&self) -> Option<&'static str> {
        self.drive_chip().err()
    }
    fn arm(&mut self) -> io::Result<()> {
        let chip = self.drive_chip().map_err(io::Error::other)?;
        self.base = Some(Base::open(chip, false)?);
        for bus in self.buses.iter_mut().flatten() {
            if !bus.enabled {
                bus.arm.enable(&bus.cal)?;
                bus.enabled = true;
            }
        }
        Ok(())
    }
    fn ready(&self) -> [bool; 4] {
        let b = self.base.is_some();
        [
            b && self.buses[0].is_some(),
            b && self.buses[1].is_some(),
            b && self.state[12].is_some(),
            b,
        ]
    }
    fn travel_faults(&self) -> super::TravelFaults {
        self.travel_faults
    }
    fn state(&self) -> [Option<f32>; 16] {
        self.state
    }
    fn apply(&mut self, a: &Action, parts: [bool; 4]) -> io::Result<()> {
        let base = self
            .base
            .as_mut()
            .ok_or_else(|| io::Error::other("No PWM"))?;
        // Validate all requested axes before any write. A deployed trial is
        // deliberately restricted to small steps and calibrated feedback.
        for (i, v) in a.values[..13].iter().enumerate() {
            if let Some(t) = v {
                if !self.state[i].is_some_and(|p| (p - t).abs() <= if i == 12 { 8. } else { 3. }) {
                    return Err(io::Error::other("target exceeds native trial limit"));
                }
            }
        }
        for (i, slot) in self.buses.iter_mut().enumerate() {
            if !parts[i] {
                continue;
            }
            let bus = slot
                .as_mut()
                .ok_or_else(|| io::Error::other("Arm unavailable"))?;
            if a.untorque[i] == Some(true) {
                bus.arm.release()?;
                bus.enabled = false;
                continue;
            }
            if !bus.enabled {
                if a.untorque[i] != Some(false) {
                    return Err(io::Error::other("Arm is released"));
                }
                bus.arm.enable(&bus.cal)?;
                bus.enabled = true;
            }
            let goals = std::array::from_fn(|n| a.values[i * 6 + n].map(f64::from));
            if goals.iter().any(Option::is_some) {
                bus.arm.command(&bus.cal, goals)?;
            }
        }
        if parts[2] {
            self.target = a.values[12].map(f64::from)
        }
        if parts[3] {
            self.velocity =
                std::array::from_fn(|n| f64::from(a.values[13 + n].unwrap_or_default()));
            if self.velocity == [0.; 3] {
                base.drive(0., 0., 0.)?;
            }
        }
        Ok(())
    }
    fn halt(&mut self, parts: [bool; 4]) -> io::Result<()> {
        let mut result = Ok(());
        if parts[3] {
            self.velocity = [0.; 3];
            if let Some(b) = &mut self.base {
                result = result.and(b.drive(0., 0., 0.))
            }
        }
        if parts[2] {
            self.target = None;
            if let Some(b) = &mut self.base {
                result = result.and(b.stop_lift())
            }
        }
        for (i, slot) in self.buses.iter_mut().enumerate() {
            if let Some(bus) = slot {
                if parts[i] && bus.enabled {
                    result = result.and(bus.arm.hold())
                }
            }
        }
        result
    }
    fn disable(&mut self) -> io::Result<()> {
        let result = self.halt([true; 4]);
        self.base = None;
        self.state[13..].fill(None);
        // Preserve arm holding torque on stop. A release can drop the load.
        result
    }
    fn refresh(&mut self) -> io::Result<()> {
        // Only this refresh's validated passive replies can establish presence.
        self.travel_faults.fill(None);
        if let Some((sensor, cal)) = &mut self.lift {
            self.state[12] = sensor.read(cal).ok().map(|x| x as f32);
        }
        if let Some(base) = &mut self.base {
            if let Some(t) = self.target {
                let current =
                    self.state[12].ok_or_else(|| io::Error::other("Lost lift feedback"))?;
                base.lift(f64::from(current), t)?;
            }
            let [x, y, t] = self.velocity;
            base.drive(x, y, t)?;
            for (slot, v) in self.state[13..].iter_mut().zip(self.velocity) {
                *slot = Some(v as f32)
            }
        }
        for (i, bus) in self.buses.iter_mut().enumerate() {
            let Some(b) = bus else { continue };
            let slots = &mut self.state[i * 6..i * 6 + 6];
            if self.base.is_none() {
                if let Ok(raw) = b.arm.raw() {
                    slots.copy_from_slice(&b.cal.observation(raw));
                    self.travel_faults[i * 6..i * 6 + 6].copy_from_slice(&b.cal.travel_faults(raw));
                } else {
                    slots.fill(None);
                }
                continue;
            }
            match b.arm.feedback(&b.cal) {
                Ok(v) => slots.copy_from_slice(&v.map(|x| Some(x as f32))),
                Err(e) => {
                    slots.fill(None);
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}
