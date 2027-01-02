//! A short, supervised QA lift jog. Never spend extra powered time on a retry.
use super::{checkpoint, Report, SweepWait};
use std::io;

const SAMPLES: usize = 15;
const NOISE_COUNTS: u16 = 2;
const STARTUP_SAMPLES: usize = 5;
const RECHECK_INTERVALS: usize = 5;
const MAX_RECHECK_COUNTS: u16 = 4;

/// A single pause per leg, before the lift makes progress. An out-of-band
/// reading can only keep the motor off or fail the jog, never drive it.
#[derive(Default, Debug)]
struct Startup {
    stopped_at: Option<usize>,
    recovered_once: bool,
    recovery_confirmed: bool,
    made_progress: bool,
}

impl Startup {
    fn hold(&mut self, index: usize, travel: f64, delta: u16) -> io::Result<bool> {
        if !(-0.5..=15.).contains(&travel) {
            if self.made_progress
                || self.recovery_confirmed
                || (self.stopped_at.is_none() && index >= STARTUP_SAMPLES)
                || !(-2.0..-0.5).contains(&travel)
                || delta > MAX_RECHECK_COUNTS
            {
                return Err(io::Error::other("Lift travel outside envelope"));
            }
            self.stopped_at.get_or_insert(index);
            self.recovered_once = false;
        } else {
            self.made_progress |= travel > 0.5;
            if self.stopped_at.is_none() || self.recovery_confirmed {
                return Ok(false);
            }
            if self.recovered_once {
                self.recovery_confirmed = true;
                return Ok(false);
            }
            self.recovered_once = true;
        }
        // Count from the first deviation. Alternating samples cannot reset
        // the deadline or add time to the original 15-sample drive window.
        if self
            .stopped_at
            .is_some_and(|first| index - first >= RECHECK_INTERVALS)
        {
            return Err(io::Error::other("Lift direction did not recover"));
        }
        Ok(true)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Command {
    Stop,
    Drive { current: f64, target: f64 },
}

pub(super) fn jog(
    direction: f64,
    mut read: impl FnMut() -> io::Result<(u16, f64)>,
    mut output: impl FnMut(Command) -> io::Result<()>,
    report: &mut Report<'_>,
    wait: SweepWait,
) -> io::Result<()> {
    let (origin, start) = read()?;
    let target = (start + direction * 7.).clamp(-100., 100.);
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut startup = Startup::default();
    let mut drove = false;
    let mut crossed = false;
    let result = (|| -> io::Result<()> {
        for index in 0..SAMPLES {
            checkpoint(report)?;
            let (raw, current) = read()?;
            samples.push(raw);
            let travel = (current - start) * direction;
            let hold = startup
                .hold(index, travel, raw.abs_diff(origin))
                .map_err(|err| {
                    io::Error::other(format!(
                        "{err}: ADC {origin} to {raw}, signed travel {travel:.2}"
                    ))
                })?;
            // Stopping clears the driver's target-crossing latch. If the
            // actuator coasted across the goal during a recheck, leave it
            // off and keep observing. Never command the opposite direction.
            if !crossed {
                if (target - current) * direction <= 0. {
                    if !drove {
                        return Err(io::Error::other("Lift reached target before drive"));
                    }
                    output(Command::Stop)?;
                    crossed = true;
                } else if hold {
                    output(Command::Stop)?;
                } else {
                    output(Command::Drive { current, target })?;
                    drove = true;
                }
            }
            wait(report, 20)?;
        }
        Ok(())
    })();
    // Includes cancellation, sensor faults, a failed drive and a failed recheck.
    output(Command::Stop)?;
    eprintln!("Maintenance qa lift start={start:.2} target={target:.2} adc_start={origin} samples={samples:?} startup={startup:?}");
    result?;
    wait(report, 150)?;
    let (raw, settled) = read()?;
    let travel = (settled - start) * direction;
    eprintln!("Maintenance qa lift settled={settled:.2} adc={raw} signed_travel={travel:.2}");
    // A leg that needed the larger noise allowance must clear that same
    // band to count as real motion. Keep the normal pass criteria otherwise.
    let noise = if startup.stopped_at.is_some() {
        MAX_RECHECK_COUNTS
    } else {
        NOISE_COUNTS
    };
    if raw.abs_diff(origin) <= noise || !(0.5..=15.).contains(&travel) {
        return Err(io::Error::other(format!(
            "Lift feedback mismatch: ADC {origin} to {raw}, signed travel {travel:.2}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::LiftCalibration;

    fn replay(
        cal: &LiftCalibration,
        direction: f64,
        readings: &[u16],
    ) -> (io::Result<()>, Vec<Command>) {
        let mut samples = readings.iter().copied();
        let mut log = Vec::new();
        let result = jog(
            direction,
            || {
                let raw = samples.next().expect("unexpected additional sample");
                Ok((raw, cal.qa_position(raw)?))
            },
            |cmd| {
                log.push(cmd);
                Ok(())
            },
            &mut |_| Ok(()),
            |r, _| checkpoint(r),
        );
        assert_eq!(log.last(), Some(&Command::Stop));
        (result, log)
    }

    #[test]
    fn rc60_two_count_startup_shift_stops_then_recovers_in_both_directions() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        // RC60 logged the start and the failing sample. Model recovery after
        // the stopped recheck using a normal 17-count jog.
        let mut down = [268; SAMPLES + 2];
        down[..6].copy_from_slice(&[251, 251, 249, 251, 259, 263]);
        for (dir, readings) in [(-1., down), (1., down.map(|v| 955 - v))] {
            let (result, log) = replay(&cal, dir, &readings);
            result.unwrap();
            assert!(log.len() <= SAMPLES + 1);
            assert_eq!(log[1..3], [Command::Stop; 2]);
            assert!(matches!(log[3], Command::Drive { .. }));
        }
    }

    #[test]
    fn crossing_target_during_stopped_recheck_never_reverses_or_restarts() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        let mut down = [266; SAMPLES + 2];
        down[..4].copy_from_slice(&[251, 251, 249, 273]);
        for (dir, samples) in [(-1., down), (1., down.map(|v| 955 - v))] {
            let (result, log) = replay(&cal, dir, &samples);
            result.unwrap();
            assert!(matches!(log[0], Command::Drive { .. }));
            assert!(log[1..].iter().all(|cmd| *cmd == Command::Stop));
            let (result, log) = replay(&cal, dir, &[samples[0], samples[3]]);
            assert!(result.is_err());
            assert_eq!(log, [Command::Stop]);
        }
        // Keep validating travel even after the drive is latched off.
        down[5] = 288;
        assert!(replay(&cal, -1., &down).0.is_err());
    }

    #[test]
    fn rejects_reverse_motion_excess_travel_and_sensor_faults() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for readings in [
            &[251, 251, 246][..],                 // five counts
            &[251, 249, 251, 251, 249],           // after a restart
            &[251, 254, 249],                     // after progress
            &[251, 251, 251, 251, 251, 251, 249], // outside startup
            &[251, 288],                          // above 15 normalized units
            &[251, 0],                            // rail
            &[251, 232],                          // outside endpoint tolerance
        ] {
            let (result, log) = replay(&cal, -1., readings);
            assert!(result.is_err());
            assert_eq!(log.len(), readings.len() - 1);
        }
        let short = LiftCalibration::from_stops(400, 300).unwrap();
        assert!(replay(&short, -1., &[350, 348]).0.is_err());
    }

    #[test]
    fn startup_bounce_recovers_at_deadline_on_both_legs_without_extra_drive_time() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        // The last eligible startup sample drops by four counts. A single
        // good reading in the middle must not restart the motor.
        let mut down = [268; SAMPLES + 2];
        down[..11].copy_from_slice(&[251, 251, 251, 251, 251, 247, 248, 251, 249, 251, 251]);
        for (dir, samples) in [(-1., down), (1., down.map(|v| 955 - v))] {
            let (result, log) = replay(&cal, dir, &samples);
            result.unwrap();
            assert_eq!(log[4..9], [Command::Stop; 5]);
            assert_eq!(log[9], log[0]);
            assert!(matches!(log[9], Command::Drive { .. }));
            assert!(log.len() <= SAMPLES + 1);
        }
    }

    #[test]
    fn every_startup_slot_and_recovery_pattern_requires_two_consecutive_good_samples() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for start in 0..STARTUP_SAMPLES {
            // Five recheck slots give 32 good/bad sequences. After the first
            // good pair the simulated actuator completes a normal jog.
            for pattern in 0..(1 << RECHECK_INTERVALS) {
                let mut down = [251; SAMPLES + 2];
                down[1 + start] = 247;
                for offset in 0..RECHECK_INTERVALS {
                    if pattern & (1 << offset) == 0 {
                        down[2 + start + offset] = 249;
                    }
                }
                let resume = down[2 + start..2 + start + RECHECK_INTERVALS]
                    .windows(2)
                    .position(|pair| pair == [251, 251])
                    .map(|i| start + 2 + i);
                if let Some(index) = resume {
                    down[2 + index..].fill(268);
                }
                for (dir, samples) in [(-1., down), (1., down.map(|v| 955 - v))] {
                    let (result, log) = replay(&cal, dir, &samples);
                    assert_eq!(result.is_ok(), resume.is_some());
                    let next_drive = log
                        .iter()
                        .enumerate()
                        .skip(start)
                        .find(|(_, cmd)| matches!(cmd, Command::Drive { .. }))
                        .map(|(i, _)| i);
                    assert_eq!(next_drive, resume);
                }
            }
        }
    }

    #[test]
    fn persistent_reverse_and_chatter_time_out_with_power_off() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for readings in [
            [251, 251, 249, 249, 249, 249, 249, 249],
            [251, 251, 249, 251, 248, 251, 247, 251],
        ] {
            let (result, log) = replay(&cal, -1., &readings);
            assert!(result.unwrap_err().to_string().contains("did not recover"));
            assert!(matches!(log[0], Command::Drive { .. }));
            assert!(log[1..].iter().all(|cmd| *cmd == Command::Stop));
        }
    }

    #[test]
    fn stopped_recheck_does_not_mask_sensor_faults_or_false_passes() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for fault in [0, 232, 246, 288, 1023] {
            let (result, log) = replay(&cal, -1., &[251, 251, 247, 251, fault]);
            assert!(result.is_err());
            assert!(log[1..].iter().all(|cmd| *cmd == Command::Stop));
        }
        let mut noise = [251; SAMPLES + 2];
        noise[2] = 247;
        noise[SAMPLES + 1] = 255;
        assert!(replay(&cal, -1., &noise).0.is_err());
    }

    #[test]
    fn stationary_noise_cannot_pass_and_overtravel_remains_bounded() {
        let cal = LiftCalibration::from_stops(718, 237).unwrap();
        for (end, pass) in [
            (251, false),
            (253, false),
            (268, true),
            (287, true),
            (288, false),
        ] {
            let mut samples = [251; SAMPLES + 2];
            samples[SAMPLES + 1] = end;
            assert_eq!(replay(&cal, -1., &samples).0.is_ok(), pass);
        }
    }

    #[test]
    fn cancellation_during_recheck_never_restarts_the_drive() {
        let mut readings = [(251, 94.18), (251, 94.18), (249, 95.01)].into_iter();
        let mut log = Vec::new();
        let mut checks = 0;
        let result = jog(
            -1.,
            || Ok(readings.next().unwrap()),
            |cmd| {
                log.push(cmd);
                Ok(())
            },
            &mut |_| {
                checks += 1;
                if checks == 4 {
                    Err(io::Error::other("cancelled"))
                } else {
                    Ok(())
                }
            },
            |r, _| checkpoint(r),
        );
        assert_eq!(result.unwrap_err().to_string(), "cancelled");
        assert!(matches!(
            &log[..],
            [Command::Drive { .. }, Command::Stop, Command::Stop]
        ));
    }
}
