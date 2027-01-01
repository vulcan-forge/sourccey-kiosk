//! Return to a known fixture. Only this phase tests distance to home.
use super::{
    checkpoint,
    feedback::{check_feedback, current_limit, moving_current, Feedback},
    Arm, Report, SweepWait, HOME_STABILITY_TICKS,
};
use std::{
    io,
    time::{Duration, Instant},
};
const FIXTURE_TOLERANCE: u16 = 45;

// Python _move_calibration_slow interpolates 30 intervals at 10 Hz.
// Extend long returns only when they exceed the joint search step.
struct ReturnRamp {
    from: u16,
    target: u16,
    actual: u16,
    interval: u16,
    intervals: u16,
    stalled: u8,
    settling: u8,
    low: u16,
    high: u16,
}

impl ReturnRamp {
    fn new(from: u16, target: u16, joint: usize) -> Self {
        Self {
            from,
            target,
            actual: from,
            interval: 0,
            intervals: from
                .abs_diff(target)
                .div_ceil(super::joint_step(joint))
                .max(30),
            stalled: 0,
            settling: 0,
            low: u16::MAX,
            high: 0,
        }
    }

    fn goal(&self) -> u16 {
        self.goal_at(self.interval)
    }

    fn goal_at(&self, interval: u16) -> u16 {
        let t = f64::from(interval) / f64::from(self.intervals);
        let start = f64::from(self.from);
        (start + t * (f64::from(self.target) - start)).round_ties_even() as u16
    }

    // Called once per 100 ms sample after checking the goal and torque.
    fn observe(&mut self, after: u16, current: u16, threshold: u16) -> io::Result<bool> {
        let goal = self.goal();
        let state = check_feedback(
            self.actual,
            after,
            self.target,
            current,
            threshold,
            &mut self.stalled,
        )?;
        if state == Feedback::CurrentLimit {
            return Err(io::Error::other("Excess current on return"));
        }
        self.actual = after;
        if self.interval < self.intervals {
            // Hold the last request on a missed step. An obstruction partway
            // through the ramp cannot be classified as a settled endpoint.
            if goal.abs_diff(after) <= HOME_STABILITY_TICKS {
                self.stalled = 0;
            } else if state == Feedback::Stationary {
                return Err(io::Error::other("No encoder progress on return"));
            }
            // Allow slow tracking without outrunning the driver's 110 tick guard.
            if self.stalled == 0 && self.goal_at(self.interval + 1).abs_diff(after) <= 100 {
                self.interval += 1;
            }
            return Ok(false);
        }

        // Leave the final target in place throughout Python's 500 ms dwell.
        // Check stability over the last three samples before accepting the
        // same fixture window applied to all six joints.
        self.settling += 1;
        if self.settling >= 3 {
            if after.abs_diff(self.target) > FIXTURE_TOLERANCE {
                return Err(io::Error::other("Arm did not return to fixture"));
            }
            self.low = self.low.min(after);
            self.high = self.high.max(after);
            if self.high - self.low > HOME_STABILITY_TICKS {
                return Err(io::Error::other("Arm did not settle at fixture"));
            }
        }
        Ok(self.settling == 5)
    }
}

pub(super) fn return_to_fixture(
    arm: &mut Arm,
    i: usize,
    origin: [u16; 6],
    report: &mut Report<'_>,
    sample_wait: SweepWait,
) -> io::Result<[u16; 6]> {
    let started = Instant::now();
    let raw = arm.raw()?[i];
    // Python interpolates from the encoder. At a stop the servo can coast
    // past the last legal goal. Interval zero checks the measured starting
    // pose so a stationary motor can receive its first inward command.
    let mut ramp = ReturnRamp::new(raw, origin[i], i);
    let mut samples = 0;
    let threshold = current_limit(i);
    let mut last_goal = None;
    loop {
        checkpoint(report)?;
        if started.elapsed() > Duration::from_secs(12) {
            return Err(io::Error::other("Joint return timed out"));
        }
        let goal = arm.calibration_goal(i, ramp.goal())?;
        if last_goal != Some(goal) {
            arm.step(i, goal, &mut || checkpoint(report))?;
            last_goal = Some(goal);
        }
        sample_wait(report, 100)?;
        samples += 1;
        let pose = arm.raw()?;
        let current = moving_current(i, arm.currents()?)?;
        arm.verify_step(i, goal)?;
        if ramp.observe(pose[i], current, threshold).map_err(|err| {
            io::Error::other(format!(
                "{err} (from {}, now {}, goal {goal}, target {}, current {current}/{threshold}, {samples} samples in {} ms)",
                ramp.from, pose[i], ramp.target, started.elapsed().as_millis()
            ))
        })? {
            return_verified(origin, pose)?;
            if i == 1 {
                eprintln!("Shoulder lift return {raw} to {} took {samples} samples in {} ms", pose[i], started.elapsed().as_millis());
            }
            return Ok(pose);
        }
    }
}

pub(in crate::maintenance) fn return_verified(
    origin: [u16; 6],
    feedback: [u16; 6],
) -> io::Result<()> {
    if origin
        .into_iter()
        .zip(feedback)
        .any(|(a, b)| a.abs_diff(b) > FIXTURE_TOLERANCE)
    {
        return Err(io::Error::other("Arm did not return to fixture"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorded_left_pan_follows_python_ramp_and_settles_at_2059() {
        // Python round(3093 + (step / 30) * (2047 - 3093)).
        let goals = [
            3093, 3058, 3023, 2988, 2954, 2919, 2884, 2849, 2814, 2779, 2744, 2709, 2675, 2640,
            2605, 2570, 2535, 2500, 2465, 2431, 2396, 2361, 2326, 2291, 2256, 2221, 2186, 2152,
            2117, 2082, 2047,
        ];
        let mut ramp = ReturnRamp::new(3093, 2047, 0);
        for goal in &goals[..30] {
            assert_eq!(ramp.goal(), *goal);
            assert!(!ramp.observe(*goal, 2, 75).unwrap());
        }
        for sample in 1..=5 {
            assert_eq!(ramp.goal(), goals[30]);
            assert_eq!(ramp.observe(2059, 2, 75).unwrap(), sample == 5);
        }
    }

    #[test]
    fn returns_reject_obstructions_overcurrent_bad_travel_and_unstable_feedback() {
        let mut stalled = ReturnRamp::new(3093, 2047, 0);
        assert!(!stalled.observe(3093, 2, 75).unwrap());
        for _ in 0..2 {
            assert!(!stalled.observe(3093, 2, 75).unwrap());
            assert_eq!(stalled.goal(), 3058);
        }
        assert!(stalled.observe(3093, 2, 75).is_err());
        assert!(ReturnRamp::new(3093, 2047, 0).observe(3110, 2, 75).is_err());

        let final_goal = || {
            let mut r = ReturnRamp::new(3093, 2047, 0);
            for _ in 0..30 {
                assert!(!r.observe(r.goal(), 2, 75).unwrap());
            }
            r
        };
        assert!(final_goal().observe(2047, 76, 75).is_err());
        for (actual, pass) in [(2092, true), (2093, false)] {
            let mut r = final_goal();
            let result = (0..5).try_fold(false, |_, _| r.observe(actual, 2, 75));
            assert_eq!(result.is_ok_and(|v| v), pass);
        }
        let mut drifting = final_goal();
        for _ in 0..3 {
            assert!(!drifting.observe(2059, 2, 75).unwrap());
        }
        assert!(drifting.observe(2069, 2, 75).is_err());
    }

    #[test]
    fn lagging_return_waits_for_encoder_in_both_directions() {
        for (from, to) in [(53, 3800), (3800, 53)] {
            let mut ramp = ReturnRamp::new(from, to, 0);
            for i in 0..4 {
                let sample = if from < to {
                    from + i * 20
                } else {
                    from - i * 20
                };
                assert!(!ramp.observe(sample, 2, 75).unwrap());
                assert!(ramp.goal().abs_diff(sample) <= 100);
            }
            assert_eq!(ramp.interval, 3);
            assert!((0..90).any(|_| ramp.observe(ramp.goal(), 2, 75).unwrap()));
        }
    }

    #[test]
    fn shoulder_returns_from_raw_stop_in_30_intervals_and_still_detects_stalls() {
        for (raw, home, first) in [(43, 2304, 118), (3931, 1669, 3856)] {
            let new = || ReturnRamp::new(raw, home, 1);
            let mut ramp = new();
            assert_eq!(ramp.intervals, 30);
            assert!(!ramp.observe(raw, 2, 375).unwrap());
            assert_eq!(ramp.goal(), first);
            let mut last = raw;
            for _ in 1..30 {
                let next = ramp.goal();
                assert!(next.abs_diff(last) <= 100);
                assert!(!ramp.observe(next, 2, 375).unwrap());
                last = next;
            }
            assert_eq!(ramp.goal(), home);
            for n in 1..=5 {
                assert_eq!(ramp.observe(home, 2, 375).unwrap(), n == 5);
            }

            let mut frozen = new();
            for _ in 0..3 {
                assert!(!frozen.observe(raw, 2, 375).unwrap());
                assert_eq!(frozen.goal(), first);
            }
            assert!(frozen.observe(raw, 2, 375).is_err());
            assert!(new().observe(raw, 376, 375).is_err());
        }
    }

    #[test]
    fn other_joint_returns_never_skip_or_exceed_50_ticks() {
        for (from, to) in [(4094, 1), (1, 4094), (3800, 53), (173, 3921), (2047, 2100)] {
            let mut ramp = ReturnRamp::new(from, to, 0);
            let mut last = from;
            for _ in 0..=ramp.intervals {
                let goal = ramp.goal();
                assert!(last.abs_diff(goal) <= 50);
                assert!(goal.abs_diff(to) <= last.abs_diff(to));
                assert!(!ramp.observe(goal, 0, 75).unwrap());
                last = goal;
            }
            assert_eq!(last, to);
        }
    }
}
