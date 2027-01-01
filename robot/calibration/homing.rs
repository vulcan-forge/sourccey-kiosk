//! Feetech reports (physical encoder - homing offset) mod 4096.
//! Calculate the final calibration directly, without opening the travel
//! limits or resetting the encoder between reads.
use super::{ArmCalibration, Motor, Side};
use std::io;

pub(crate) type Envelope = [(u16, u16, i16); 6];

pub(crate) const PENDING: &str = "homing-pending.json";
/// On a released unhomed servo 4095 and 0 are adjacent. Never use this
/// circular distance to select a powered trajectory or validate a goal.
pub(crate) fn raw_stable(a: u16, b: u16) -> bool {
    const TURN: u16 = 4096;
    if a >= TURN || b >= TURN {
        return false;
    }
    let distance = a.abs_diff(b);
    distance.min(TURN - distance) <= super::HOME_STABILITY_TICKS
}

fn signed(residue: i32) -> Option<i16> {
    match residue.rem_euclid(4096) {
        2048 => None,
        r if r > 2048 => Some((r - 4096) as i16),
        r => Some(r as i16),
    }
}

fn centered(m: Motor) -> io::Result<Motor> {
    let span = m
        .range_max
        .checked_sub(m.range_min)
        .ok_or_else(super::invalid)?;
    if span == 0 || span >= 4094 {
        return Err(super::invalid());
    }
    // Same tie break as center_right_shoulder_frame: lower start wins.
    (1..4095 - span)
        .filter_map(|lo| {
            let offset =
                signed(i32::from(m.range_min) + i32::from(m.homing_offset) - i32::from(lo))?;
            Some(Motor {
                range_min: lo,
                range_max: lo + span,
                homing_offset: offset,
                ..m
            })
        })
        .max_by_key(|m| {
            (
                m.range_min.min(4095 - m.range_max),
                std::cmp::Reverse(m.range_min),
            )
        })
        .ok_or_else(super::invalid)
}

impl ArmCalibration {
    pub(crate) fn homed(side: Side, pose: [u16; 6], old: Envelope) -> io::Result<Self> {
        let mut targets = [2047; 6];
        targets[1] = if side == Side::Left { 3800 } else { 296 };
        // Reuse the packaged follower defaults including the five-tick jaw allowance.
        let mut result = Self::from_fixture(side, targets, [(1, 4094, 0); 6])?;
        for (i, m) in result.motors.iter_mut().enumerate() {
            let (lo, hi, offset) = old[i];
            if pose[i] > 4095 || offset.unsigned_abs() > 2047 || lo >= hi || hi > 4095 {
                return Err(super::invalid());
            }
            let physical = i32::from(pose[i]) + i32::from(offset);
            m.homing_offset = signed(physical - i32::from(targets[i])).unwrap_or(2047);
        }
        result.center_shoulder()?;
        Ok(result)
    }

    pub(crate) fn center_shoulder(&mut self) -> io::Result<()> {
        if self.side == Side::Right {
            self.motors[1] = centered(self.motors[1])?;
        }
        Ok(())
    }

    pub(crate) fn envelope(&self) -> Envelope {
        self.motors
            .map(|m| (m.range_min, m.range_max, m.homing_offset))
    }
}

pub(crate) fn translated(pose: [u16; 6], from: Envelope, to: Envelope) -> [u16; 6] {
    std::array::from_fn(|i| {
        (i32::from(pose[i]) + i32::from(from[i].2) - i32::from(to[i].2)).rem_euclid(4096) as u16
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_stability_wraps_only_valid_single_turn_samples() {
        for (a, b) in [(0, 4095), (4092, 4), (100, 108)] {
            assert!(raw_stable(a, b) && raw_stable(b, a));
        }
        for (a, b) in [(4092, 5), (0, 4096), (4096, 4096), (0, u16::MAX), (0, 2048)] {
            assert!(!raw_stable(a, b) && !raw_stable(b, a));
        }
    }

    #[test]
    fn pan_can_home_anywhere_despite_previous_travel() {
        let mut frame = [(1, 4094, 0); 6];
        frame[0] = (1048, 3093, -1902);
        let mut pose = [2047; 6];
        pose[1] = 3800;
        for tick in 0..4096 {
            pose[0] = tick;
            let cal = ArmCalibration::homed(Side::Left, pose, frame).unwrap();
            let predicted = translated(pose, frame, cal.envelope());
            // Signed offset -2048 cannot be encoded and maps to +2047.
            assert!(predicted[0].abs_diff(2047) <= 1);
            assert!(cal.position(0, predicted[0]).is_ok());
        }
        pose[0] = 4096;
        assert!(ArmCalibration::homed(Side::Left, pose, frame).is_err());
    }
    #[test]
    fn original_python_vectors() {
        // Rolling checksums of the original Python _get_half_turn_homings,
        // set_position_homings and center_right_shoulder_frame for ticks 0..4095.
        for (target, expected) in [
            (2047, 4981712542020732927u64),
            (3800, 12759064262471450177),
            (296, 9536176664696788096),
        ] {
            let mut sum = 0u64;
            for physical in 0..4096 {
                let offset = signed(physical - target).unwrap_or(2047);
                let mut add = |n: u16| sum = sum.wrapping_mul(65599).wrapping_add(u64::from(n));
                if target == 296 {
                    let m = centered(Motor {
                        id: 8,
                        drive_mode: 0,
                        homing_offset: offset,
                        range_min: 296,
                        range_max: 4044,
                    })
                    .unwrap();
                    add(m.homing_offset as u16);
                    add(m.range_min);
                    add(m.range_max);
                } else {
                    add(offset as u16);
                }
            }
            assert_eq!(sum, expected);
        }
    }
    #[test]
    fn all_encoder_positions_match_python_homing() {
        for target in [296i32, 2047, 3800] {
            for raw in 0..4096 {
                let mut expected = (raw - target).rem_euclid(4096i32);
                if expected > 2047 {
                    expected -= 4096;
                }
                if expected == -2048 {
                    expected = 2047;
                }
                for old in [-2047, -456, 0, 541, 2047] {
                    let reported = (raw - old).rem_euclid(4096);
                    assert_eq!(
                        i32::from(signed(reported + old - target).unwrap_or(2047)),
                        expected
                    );
                }
            }
        }
    }
    #[test]
    fn both_shoulders_home_from_old_frames_and_repeat_without_drift() {
        for (side, raw, offset, home, expected) in [
            (Side::Left, 3813, -456, 3800, -443),
            (Side::Right, 172, 541, 173, 540),
        ] {
            let mut pose = [2047; 6];
            pose[1] = raw;
            let mut old = [(1, 4094, 0); 6];
            old[1] = if side == Side::Left {
                (53, 3800, offset)
            } else {
                (173, 3921, offset)
            };
            let cal = ArmCalibration::homed(side, pose, old).unwrap();
            let frame = cal.envelope();
            assert_eq!(frame[1].2, expected);
            let measured = translated(pose, old, frame);
            assert_eq!(measured[1], home);
            assert_eq!(ArmCalibration::homed(side, measured, frame).unwrap(), cal);
            assert_eq!(
                frame[5],
                if side == Side::Left {
                    (2017, 3572, 0)
                } else {
                    (533, 2077, 0)
                }
            );
            assert!(cal.observation(measured).iter().all(Option::is_some));
        }
    }
    #[test]
    fn centering_excludes_the_seam_and_preserves_physical_endpoints() {
        for offset in [-2047, 0, 1925, 2047] {
            let m = Motor {
                id: 8,
                drive_mode: 0,
                range_min: 296,
                range_max: 4044,
                homing_offset: offset,
            };
            let n = centered(m).unwrap();
            assert!(n.range_min > 0 && n.range_max < 4095);
            assert_eq!(n.range_max - n.range_min, 3748);
            for (a, b) in [(m.range_min, n.range_min), (m.range_max, n.range_max)] {
                assert_eq!(
                    (a as i32 + offset as i32 - b as i32 - n.homing_offset as i32).rem_euclid(4096),
                    0
                );
            }
        }
    }
}
