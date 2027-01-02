//! Read calibrated positions in the current servo encoder frame. No motion,
//! guessed endpoints or changes to servo EEPROM during a host connection.
use serde::{Deserialize, Serialize};
pub(crate) mod homing;
pub mod profile;
use std::{
    collections::BTreeMap,
    io::{self, Error, ErrorKind},
    path::Path,
};

pub const JOINTS: [&str; 6] = [
    "shoulder_pan",
    "shoulder_lift",
    "elbow_flex",
    "wrist_flex",
    "wrist_roll",
    "gripper",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub(crate) fn first(self) -> u8 {
        if self == Self::Left {
            1
        } else {
            7
        }
    }
}

/// Maximum change during the existing home-pose stability check.
pub(crate) const HOME_STABILITY_TICKS: u16 = 8;
/// Static sag at the commissioned hanging stop, independent of pose stability.
const SHOULDER_REST_TICKS: u16 = 25;

/// Only the shoulder's commissioned, hanging end is also a fixture stop.
/// Other joints, legacy frames, opposite ends and encoder seams stay strict.
pub(crate) fn shoulder_rest(side: Side, lo: u16, hi: u16) -> Option<u16> {
    // Reject ambiguous ranges where the two endpoint bands overlap.
    if hi.saturating_sub(lo) <= 2 * HOME_STABILITY_TICKS {
        return None;
    }
    match side {
        Side::Left if hi == 3800 => Some(hi),
        // Centering can shift the midpoint by a tick to encode the offset.
        Side::Right if (u32::from(lo) + u32::from(hi)).abs_diff(4095) <= 3 => Some(lo),
        _ => None,
    }
}

pub(crate) fn shoulder_sample(side: Side, lo: u16, hi: u16, raw: u16) -> u16 {
    shoulder_sample_with_limit(side, lo, hi, raw, HOME_STABILITY_TICKS)
}

fn shoulder_sample_with_limit(side: Side, lo: u16, hi: u16, raw: u16, limit: u16) -> u16 {
    if hi.saturating_sub(lo) > 2 * limit && !(lo..=hi).contains(&raw) && (1..4095).contains(&raw) {
        if let Some(rest) = shoulder_rest(side, lo, hi) {
            if raw.abs_diff(rest) <= limit {
                return rest;
            }
        }
    }
    raw
}

/// Raw position outside the stored interval, including resting error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TravelFault {
    pub ticks: u16,
    pub min: u16,
    pub max: u16,
}

fn invalid() -> Error {
    Error::new(
        ErrorKind::InvalidData,
        "invalid or mismatched Sourccey calibration or position",
    )
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Motor {
    id: u8,
    drive_mode: u8,
    pub(crate) homing_offset: i16,
    pub(crate) range_min: u16,
    pub(crate) range_max: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmCalibration {
    pub(crate) side: Side,
    pub(crate) motors: [Motor; 6],
}

impl ArmCalibration {
    pub fn load(path: &Path, side: Side) -> io::Result<Self> {
        Self::parse(&std::fs::read(path)?, side)
    }

    pub fn parse(data: &[u8], side: Side) -> io::Result<Self> {
        let mut entries: BTreeMap<String, Motor> = serde_json::from_slice(data)?;
        if entries.len() != 6 {
            return Err(invalid());
        }
        let mut motors = Vec::with_capacity(6);
        for (index, name) in JOINTS.iter().enumerate() {
            let mut motor = entries.remove(*name).ok_or_else(invalid)?;
            if motor.id != side.first() + index as u8
                || motor.drive_mode > 1
                || motor.range_min >= motor.range_max
                || motor.range_max > 4095
                || motor.homing_offset.unsigned_abs() > 2047
            {
                return Err(invalid());
            }
            // Follower mounting determines direction, including older files
            // saved before positive-up became the shoulder convention.
            if index == 1 {
                motor.drive_mode = u8::from(side == Side::Left);
            } else if index == 5 {
                // Protocol 3 follower jaws are mirrored. Override stale profiles.
                motor.drive_mode = u8::from(side == Side::Right);
            }
            motors.push(motor);
        }
        Ok(Self {
            side,
            motors: motors.try_into().map_err(|_| invalid())?,
        })
    }

    /// Only use this for an already commissioned arm. Calibration and
    /// EEPROM verification must still see the original encoder samples.
    pub(crate) fn resting_pose(&self, mut raw: [u16; 6]) -> [u16; 6] {
        let m = self.motors[1];
        raw[1] = shoulder_sample_with_limit(
            self.side,
            m.range_min,
            m.range_max,
            raw[1],
            SHOULDER_REST_TICKS,
        );
        raw
    }

    pub(crate) fn verify_hold_pose(&self, first: [u16; 6], fresh: [u16; 6]) -> io::Result<()> {
        self.hold_targets(self.resting_pose(fresh))?;
        // Compare raw samples, not a clamped goal, so normalization cannot
        // conceal movement between the two reads before torque enable.
        if first
            .into_iter()
            .zip(fresh)
            .any(|(a, b)| a.abs_diff(b) > HOME_STABILITY_TICKS)
        {
            return Err(Error::other("Pose changed before torque enable"));
        }
        Ok(())
    }

    /// A measurement must never be sent directly as a goal.
    pub(crate) fn hold_targets(&self, mut raw: [u16; 6]) -> io::Result<[u16; 6]> {
        let m = self.motors[1];
        raw[1] = shoulder_sample(self.side, m.range_min, m.range_max, raw[1]);
        for (i, &value) in raw.iter().enumerate() {
            self.position(i, value)?;
        }
        Ok(raw)
    }

    /// Passive telemetry may describe a partial pose.
    pub(crate) fn observation(&self, raw: [u16; 6]) -> [Option<f32>; 6] {
        std::array::from_fn(|i| self.position(i, raw[i]).ok().map(|v| v as f32))
    }

    pub(crate) fn travel_faults(&self, raw: [u16; 6]) -> [Option<TravelFault>; 6] {
        std::array::from_fn(|i| {
            let m = self.motors[i];
            let ticks = raw[i];
            (ticks <= 4095 && !(m.range_min..=m.range_max).contains(&ticks)).then_some(
                TravelFault {
                    ticks,
                    min: m.range_min,
                    max: m.range_max,
                },
            )
        })
    }

    pub fn position(&self, index: usize, raw: u16) -> io::Result<f64> {
        let m = self.motors.get(index).ok_or_else(invalid)?;
        let raw = if index == 1 {
            shoulder_sample(self.side, m.range_min, m.range_max, raw)
        } else {
            raw
        };
        if !(m.range_min..=m.range_max).contains(&raw) {
            return Err(invalid());
        }
        let fraction = (raw - m.range_min) as f64 / (m.range_max - m.range_min) as f64;
        let normalized = if index == 5 {
            fraction * 100.
        } else {
            fraction * 200. - 100.
        };
        Ok(match (m.drive_mode, index) {
            (1, 5) => 100. - normalized,
            (1, _) => -normalized,
            _ => normalized,
        })
    }
    pub fn ticks(&self, index: usize, value: f64) -> io::Result<u16> {
        let m = self.motors.get(index).ok_or_else(invalid)?;
        let min = if index == 5 { 0. } else { -100. };
        if !(min..=100.).contains(&value) {
            return Err(invalid());
        }
        // Python mirrors the input before scaling, then truncates once
        // after adding the offset. The order matters at tick boundaries.
        let numerator = if m.drive_mode == 1 {
            100. - value
        } else {
            value - min
        };
        Ok(
            (numerator / (100. - min) * f64::from(m.range_max - m.range_min)
                + f64::from(m.range_min)) as u16,
        )
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LiftCalibration {
    raw_min: u16,
    raw_max: u16,
    invert: bool,
}
impl LiftCalibration {
    // Allow small endpoint drift only in QA. Clamp feedback to the saved
    // edge without extending commanded travel or changing stop detection.
    const QA_ENDPOINT_TOLERANCE: u16 = 4;

    pub(crate) fn qa_position(&self, raw: u16) -> io::Result<f64> {
        let edge = raw.clamp(self.raw_min, self.raw_max);
        if !(1..1023).contains(&raw) || raw.abs_diff(edge) > Self::QA_ENDPOINT_TOLERANCE {
            return Err(io::Error::other(format!(
                "Lift ADC {raw} outside saved range {}..{}",
                self.raw_min, self.raw_max
            )));
        }
        self.position(edge)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        Self::parse(&std::fs::read(path)?)
    }
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct File {
            z_actuator: LiftCalibration,
        }
        let cal = serde_json::from_slice::<File>(data)?.z_actuator;
        if cal.raw_min >= cal.raw_max || cal.raw_max > 1023 {
            return Err(invalid());
        }
        Ok(cal)
    }
    pub fn position(&self, raw: u16) -> io::Result<f64> {
        if raw == 0 || raw >= 1023 || !(self.raw_min..=self.raw_max).contains(&raw) {
            return Err(invalid());
        }
        let logical =
            200. * (raw - self.raw_min) as f64 / (self.raw_max - self.raw_min) as f64 - 100.;
        Ok(if self.invert { -logical } else { logical })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(side: Side) -> Vec<u8> {
        let mut entries = serde_json::json!({});
        for (i, key) in JOINTS.iter().enumerate() {
            entries[key] = serde_json::json!({"id":side.first()+i as u8, "drive_mode":0,"homing_offset":-97,"range_min":100,"range_max":3100});
        }
        serde_json::to_vec(&entries).unwrap()
    }
    #[test]
    fn python_inverted_tick_boundaries() {
        let left = ArmCalibration::parse(&fixture(Side::Left), Side::Left).unwrap();
        let right = ArmCalibration::parse(&fixture(Side::Right), Side::Right).unwrap();
        assert_eq!(left.ticks(1, -36.).unwrap(), 2140);
        assert_eq!(right.ticks(5, 32.).unwrap(), 2140);
    }
    #[test]
    fn positive_up_and_gripper() {
        for side in [Side::Left, Side::Right] {
            let c = ArmCalibration::parse(&fixture(side), side).unwrap();
            assert_eq!(
                c.position(1, 100).unwrap(),
                if side == Side::Left { 100. } else { -100. }
            );
            assert_eq!(
                c.position(5, 100).unwrap(),
                if side == Side::Left { 0. } else { 100. }
            );
            assert_eq!(
                c.ticks(5, 100.).unwrap(),
                if side == Side::Left { 3100 } else { 100 }
            );
            for i in 0..6 {
                for tick in 100..=3100 {
                    let normalized = c.position(i, tick).unwrap();
                    assert!(c.ticks(i, normalized).unwrap().abs_diff(tick) <= 1);
                }
            }
        }
    }
    #[test]
    fn refuse_mismatched_data() {
        assert!(ArmCalibration::parse(&fixture(Side::Right), Side::Left).is_err());
        let c = ArmCalibration::parse(&fixture(Side::Left), Side::Left).unwrap();
        assert!(c.ticks(5, -1.).is_err());
        assert!(c.ticks(1, f64::NAN).is_err());
        assert!(c.position(5, 0).is_err());
        assert!(c.position(6, 77).is_err());
    }
    #[test]
    fn shoulder_response_is_not_permission_to_move() {
        for (side, tick) in [(Side::Left, 3109), (Side::Right, 99)] {
            let cal = ArmCalibration::parse(&fixture(side), side).unwrap();
            let mut raw = [1600; 6];
            raw[1] = tick;
            assert_eq!(
                cal.travel_faults(raw)[1],
                Some(TravelFault {
                    ticks: tick,
                    min: 100,
                    max: 3100
                })
            );
            assert!(cal.position(1, tick).is_err());
            assert_eq!(cal.observation(raw)[1], None);
            for tick in [100, 3100, u16::MAX] {
                raw[1] = tick;
                assert!(cal.travel_faults(raw)[1].is_none());
            }
        }
    }
    #[test]
    fn passive_pose_omits_only_out_of_range_joints_and_recovers() {
        for side in [Side::Left, Side::Right] {
            let cal = ArmCalibration::parse(&fixture(side), side).unwrap();
            let pose = cal.observation([100, 1600, 99, 3100, 1600, 3101]);
            assert_eq!(
                pose,
                [Some(-100.), Some(0.), None, Some(100.), Some(0.), None]
            );
            assert!(cal.position(2, 99).is_err());
            assert!(cal.position(5, 3101).is_err());
            assert!(cal.observation([1600; 6]).iter().all(Option::is_some));
        }
    }

    #[test]
    fn overlapping_rest_bands_do_not_mask_the_opposite_stop() {
        assert_eq!(shoulder_sample(Side::Left, 3799, 3800, 3798), 3798);
        assert_eq!(shoulder_sample(Side::Right, 2047, 2048, 2049), 2049);
        assert_eq!(shoulder_sample(Side::Left, 3799, 3800, 3801), 3801);
        assert_eq!(shoulder_sample(Side::Right, 2047, 2048, 2046), 2046);
    }
    #[test]
    fn commissioned_shoulders_allow_static_sag_but_not_motion() {
        for (side, lo, hi, rest, sign, opposite) in [
            (Side::Right, 173, 3921, 173, -1, 3922),
            (Side::Left, 53, 3800, 3800, 1, 52),
        ] {
            let mut cal = ArmCalibration::parse(&fixture(side), side).unwrap();
            cal.motors[1].range_min = lo;
            cal.motors[1].range_max = hi;
            let pose = |delta: i32| {
                let mut raw = [1500; 6];
                raw[1] = (rest + delta * sign) as u16;
                raw
            };
            for d in 0..=25 {
                let raw = pose(d);
                let normalized = cal.resting_pose(raw);
                assert!(cal.observation(normalized).iter().all(Option::is_some));
                assert_eq!(cal.hold_targets(normalized).unwrap()[1], rest as u16);
                cal.verify_hold_pose(raw, raw).unwrap();
            }
            assert_eq!(cal.resting_pose(pose(-10)), pose(-10));
            assert!(cal.verify_hold_pose(pose(25), pose(16)).is_err());
            assert!(cal.verify_hold_pose(pose(25), pose(17)).is_ok());
            for bad in [pose(26)[1], opposite, 0, 4095] {
                let mut raw = pose(0);
                raw[1] = bad;
                assert!(cal.observation(cal.resting_pose(raw))[1].is_none());
                assert!(cal.verify_hold_pose(raw, raw).is_err());
            }
        }
    }
    #[test]
    fn bounded_shoulder_rest_error_never_expands_goals() {
        for (side, lo, hi, rest, near, far, wrong) in [
            (Side::Right, 173, 3921, 173, 165, 164, 3922),
            (Side::Left, 53, 3800, 3800, 3808, 3809, 52),
        ] {
            let mut cal = ArmCalibration::parse(&fixture(side), side).unwrap();
            cal.motors[1].range_min = lo;
            cal.motors[1].range_max = hi;
            let mut pose = [1500; 6];
            pose[1] = near;
            assert_eq!(cal.observation(pose)[1], Some(-100.));
            assert_eq!(cal.travel_faults(pose)[1].unwrap().ticks, near);
            assert_eq!(cal.hold_targets(pose).unwrap()[1], rest);
            assert_eq!(cal.ticks(1, -100.).unwrap(), rest);
            for bad in [far, wrong, 0, 4095, u16::MAX] {
                pose[1] = bad;
                assert!(cal.hold_targets(pose).is_err());
            }
            pose[1] = rest;
            pose[0] = 99;
            assert!(cal.hold_targets(pose).is_err());
        }
    }
    #[test]
    fn qa_lift_bounds_rc54_endpoint_noise_without_changing_control_limits() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for raw in 233..=237 {
            assert_eq!(cal.qa_position(raw).unwrap(), 100.);
        }
        for raw in 718..=722 {
            assert_eq!(cal.qa_position(raw).unwrap(), -100.);
        }
        assert!(cal.position(236).is_err());
        assert!(cal.position(719).is_err());
        for raw in [0, 232, 723, 1023] {
            let msg = cal.qa_position(raw).unwrap_err().to_string();
            assert!(msg.contains(&format!("ADC {raw} outside saved range 237..718")));
        }
        let normal = LiftCalibration::from_stops(1, 1022).unwrap();
        assert!(normal.qa_position(0).is_err());
        assert!(normal.qa_position(1023).is_err());
        assert_eq!(normal.qa_position(1).unwrap(), -100.);
    }

    #[test]
    fn adc_calibration() {
        let cal = LiftCalibration::parse(
            br#"{"z_actuator":{"raw_min":15,"raw_max":1011,"invert":true}}"#,
        )
        .unwrap();
        assert_eq!(cal.position(15).unwrap(), 100.);
        assert_eq!(cal.position(1011).unwrap(), -100.);
        assert_eq!(cal.position(513).unwrap(), 0.);
        assert!(cal.position(0).is_err());
        assert!(cal.position(1023).is_err());
    }
}
