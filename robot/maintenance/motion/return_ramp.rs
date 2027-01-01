//! Return to a known fixture. Only this phase tests distance to home.
use super::FIXTURE_TOLERANCE;
use super::{
    checkpoint,
    feedback::{check_feedback, current_limit, moving_current, sample_step, Feedback, Travel},
    Arm, Report, SweepWait, HOME_STABILITY_TICKS,
};
use std::{
    io,
    time::{Duration, Instant},
};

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
    recent: [u16; 3],
    request: u16,
    step: u16,
    shoulder: bool,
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
            recent: [0; 3],
            request: from,
            step: super::joint_step(joint),
            shoulder: joint == 1,
        }
    }

    fn goal(&self) -> u16 {
        self.request
    }

    fn goal_at(&self, interval: u16) -> u16 {
        let t = f64::from(interval) / f64::from(self.intervals);
        let start = f64::from(self.from);
        (start + t * (f64::from(self.target) - start)).round_ties_even() as u16
    }

    // Keep the initial hold, fault checks and final settling on the
    // original clock even when advancing the shoulder twice as often.
    fn wait_ms(&self) -> u16 {
        if self.shoulder && self.interval != 0 && self.goal() != self.target && self.stalled == 0 {
            50
        } else {
            100
        }
    }

    // Called after checking the goal and torque.
    fn observe(&mut self, after: u16, current: u16, threshold: u16) -> io::Result<bool> {
        let goal = self.goal();
        let state = check_feedback(
            self.actual,
            after,
            Travel::ToFixture(self.target),
            current,
            threshold,
            &mut self.stalled,
        )?;
        if state == Feedback::CurrentLimit {
            return Err(io::Error::other("Excess current on return"));
        }
        self.actual = after;
        if self.interval < self.intervals || goal != self.target {
            // Interval zero only holds the stop. The encoder can still coast
            // while the command is clipped to the servo's programmed edge.
            // Start counting missed moves after requesting the first retreat.
            if self.interval == 0 || goal.abs_diff(after) <= HOME_STABILITY_TICKS {
                self.stalled = 0;
            } else if state == Feedback::Stationary {
                return Err(io::Error::other("No encoder progress on return"));
            }
            if self.stalled == 0 {
                self.interval = (self.interval + 1).min(self.intervals);
                // Track the Python schedule, but issue a partial step when a
                // full waypoint would outrun the motor. Never build up a jump.
                let nominal = self.goal_at(self.interval);
                let next = nominal.clamp(
                    goal.saturating_sub(self.step),
                    goal.saturating_add(self.step),
                );
                self.request = next.clamp(after.saturating_sub(100), after.saturating_add(100));
            }
            return Ok(false);
        }

        // Only start the dwell once the final target was actually sent.
        // A lagging shoulder can still be converging after 500 ms. Require
        // the same three stable readings, with at most three extra samples.
        self.settling += 1;
        if self.settling < 3 {
            return Ok(false);
        }
        if after.abs_diff(self.target) > FIXTURE_TOLERANCE {
            return Err(io::Error::other("Arm did not return to fixture"));
        }
        self.recent.rotate_left(1);
        self.recent[2] = after;
        if self.settling == 3 {
            return Ok(false);
        }
        let window = &self.recent[5_usize.saturating_sub(self.settling as usize)..];
        let span = window.iter().max().unwrap() - window.iter().min().unwrap();
        if span <= HOME_STABILITY_TICKS {
            return Ok(self.settling >= 5);
        }
        if self.settling >= 8 || after.abs_diff(self.target) >= window[0].abs_diff(self.target) {
            return Err(io::Error::other("Arm did not settle at fixture"));
        }
        Ok(false)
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
        let (pose, current, _) = sample_step(
            i,
            ramp.actual,
            Travel::ToFixture(ramp.target),
            ramp.wait_ms(),
            |ms| {
                sample_wait(report, ms)?;
                samples += 1;
                let pose = arm.raw()?;
                let current = moving_current(i, arm.currents()?)?;
                arm.verify_step(i, goal)?;
                Ok((pose, current))
            },
        )?;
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
    fn lagging_return_uses_partial_steps_in_both_directions() {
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
            assert_eq!(ramp.goal().abs_diff(from), 160);
            assert!((0..90).any(|_| ramp.observe(ramp.goal(), 2, 75).unwrap()));
        }
    }

    #[test]
    fn rc49_coasting_hold_is_followed_by_a_real_inward_command() {
        for (from, coast, home, first) in [(51, 42, 2304, 126), (3923, 3932, 1669, 3848)] {
            let new = || ReturnRamp::new(from, home, 1);
            let mut r = new();
            assert!(!r.observe(coast, 3, 375).unwrap());
            assert_eq!(r.goal(), first);
            for _ in 0..2 {
                assert!(!r.observe(coast, 3, 375).unwrap());
                assert_eq!(r.goal(), first);
            }
            assert!(r.observe(coast, 3, 375).is_err());
            assert!(new().observe(coast, 376, 375).is_err());
            let reverse = if from < home { from - 13 } else { from + 13 };
            assert!(new().observe(reverse, 3, 375).is_err());
        }
    }

    #[test]
    fn rc49_lagging_shoulder_can_follow_and_settle_without_a_command_jump() {
        for (from, coast, home) in [(51, 42, 2304), (3923, 3932, 1669)] {
            for percent in [40, 45, 48, 55, 75, 100] {
                let mut r = ReturnRamp::new(from, home, 1);
                let mut pos = coast;
                assert!(!r.observe(pos, 3, 375).unwrap());
                let mut last = from;
                assert!((0..95).any(|_| {
                    let goal = r.goal();
                    assert!(goal.abs_diff(last) <= 100 && goal.abs_diff(pos) <= 100);
                    assert!(goal.abs_diff(home) <= last.abs_diff(home));
                    last = goal;
                    // First-order tracking model, separate from the recorded coast.
                    pos = (i32::from(pos)
                        + ((f64::from(goal) - f64::from(pos)) * f64::from(percent) / 100.).round()
                            as i32) as u16;
                    r.observe(pos, 3, 375).unwrap()
                }));
                assert_eq!(last, home);
                assert!((5..=8).contains(&r.settling));
            }
        }
    }

    #[test]
    fn shoulder_returns_from_raw_stop_in_30_intervals_and_still_detects_stalls() {
        for (raw, home, first) in [(43, 2304, 118), (3931, 1669, 3856)] {
            let new = || ReturnRamp::new(raw, home, 1);
            let mut ramp = new();
            assert_eq!(ramp.intervals, 30);
            assert_eq!(ramp.wait_ms(), 100);
            assert!(!ramp.observe(raw, 2, 375).unwrap());
            assert_eq!(ramp.goal(), first);
            let mut last = raw;
            for _ in 1..30 {
                assert_eq!(ramp.wait_ms(), 50);
                let next = ramp.goal();
                assert!(next.abs_diff(last) <= 100);
                assert!(!ramp.observe(next, 2, 375).unwrap());
                last = next;
            }
            assert_eq!(ramp.goal(), home);
            for n in 1..=5 {
                assert_eq!(ramp.wait_ms(), 100);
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
                assert_eq!(ramp.wait_ms(), 100);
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
