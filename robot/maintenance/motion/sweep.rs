//! Find a joint's measured endpoints. The requested position controls the
//! search budget. It is never a substitute for the measured position.
use super::{
    checkpoint,
    feedback::{check_feedback, current_limit, moving_current, sample_step, Feedback, Travel},
    Arm, Report, SweepWait, HOME_STABILITY_TICKS,
};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
struct Search {
    start: u16,
    target: u16,
    step: u16,
    shoulder: bool,
}

impl Search {
    fn new(joint: usize, start: u16, bound: u16) -> Self {
        // SourcceyFollowerCalibrator._detect_mechanical_limits performs
        // range // step whole requests. Respect the programmed travel too.
        let step = super::joint_step(joint);
        let range = match joint {
            1 => 3800,
            3 | 4 => 1280,
            5 => 1664,
            _ => 2048,
        };
        let target = next_step(start, bound, (range / step) * step);
        Self {
            start,
            target,
            step,
            shoulder: joint == 1,
        }
    }

    fn direction(self) -> Travel {
        if self.target > self.start {
            Travel::Increasing
        } else {
            Travel::Decreasing
        }
    }

    fn goal(self, actual: u16, previous: u16, stalled: u8) -> u16 {
        // Advance the previous request, as in Python. A lagging servo
        // must catch up before the command exceeds the driver's lead cap.
        if stalled != 0 {
            return previous;
        }
        next_step(previous, self.target, self.step)
            .clamp(actual.saturating_sub(100), actual.saturating_add(100))
    }

    // Double the shoulder command rate in open travel. Slow back down
    // near the stop or after a missed step. Charge each advance to the
    // preceding wait, never to time spent on serial reads or retries.
    fn schedule(self, actual: u16, previous: u16, stalled: u8, last_ms: u16) -> (u16, u16) {
        let full = self.goal(actual, previous, stalled);
        if !self.shoulder {
            return (full, 100);
        }
        let goal = next_step(previous, full, 2 * last_ms);
        let wait = if stalled != 0 || full.abs_diff(self.target) <= self.step {
            100
        } else if full.abs_diff(previous) < self.step {
            25
        } else {
            50
        };
        (goal, wait)
    }

    fn finished(self, state: Feedback, goal: u16, after: u16) -> io::Result<bool> {
        let increasing = self.target > self.start;
        let advanced = if increasing {
            after > self.start
        } else {
            after < self.start
        };
        let reached = if increasing {
            after >= self.target
        } else {
            after <= self.target
        };
        // A current trip ends the search immediately. For a quiet stop,
        // no further full step may fit. Never push a stalled motor just
        // to issue a fractional last command, or compare it to home.
        match state {
            Feedback::Moving if !reached => return Ok(false),
            Feedback::Stationary if goal.abs_diff(self.target) >= self.step => {
                return Err(io::Error::other(
                    "No encoder progress before the last search step",
                ))
            }
            _ => {}
        }
        if !advanced || self.start == self.target {
            return Err(io::Error::other(
                "No encoder progress in the search direction",
            ));
        }
        Ok(true)
    }
}

fn next_step(from: u16, to: u16, step: u16) -> u16 {
    if from < to {
        to.min(from.saturating_add(step))
    } else {
        to.max(from.saturating_sub(step))
    }
}

// Repeated small reverse steps are a loss of progress, not a stable stop.
#[derive(Default)]
struct Plateau(Option<(u16, u16)>);
impl Plateau {
    fn observe(&mut self, before: u16, after: u16, stalled: u8) -> io::Result<()> {
        if stalled == 0 {
            self.0 = None;
            return Ok(());
        }
        let (low, high) = self.0.get_or_insert((before, before));
        *low = (*low).min(after);
        *high = (*high).max(after);
        if *high - *low > HOME_STABILITY_TICKS {
            return Err(io::Error::other("Encoder drift during limit search"));
        }
        Ok(())
    }
}

pub(super) fn search_limit(
    arm: &mut Arm,
    i: usize,
    bound: u16,
    report: &mut Report<'_>,
    sample_wait: SweepWait,
    watch: Option<super::Watch<'_>>,
) -> io::Result<u16> {
    let mut actual = arm.raw()?[i];
    let search = Search::new(i, actual, bound);
    let mut previous = actual;
    let started = Instant::now();
    let mut samples = 0;
    let mut writes = 0;
    let mut last_ms = 100;
    let mut refreshes = 0;
    let mut lead_limited = 0;
    let mut peak_current = 0;
    let mut stalled = 0;
    let mut plateau = Plateau::default();
    let threshold = current_limit(i);
    loop {
        checkpoint(report)?;
        if started.elapsed() > Duration::from_secs(12) {
            return Err(io::Error::other(format!(
                "Joint travel timed out at {actual}, target {}",
                search.target
            )));
        }
        let (goal, wait_ms) = search.schedule(actual, previous, stalled, last_ms);
        // Distinguish a servo that cannot keep up from host scheduling
        // delays without logging or allocating on the serial hot path.
        if search.shoulder
            && stalled == 0
            && goal != next_step(previous, search.target, (2 * last_ms).min(search.step))
        {
            lead_limited += 1;
        }
        if goal != previous {
            arm.step(i, goal, &mut || checkpoint(report))?;
            writes += 1;
            previous = goal;
        }
        let (pose, current, elapsed) = sample_step(i, actual, search.direction(), wait_ms, |ms| {
            sample_wait(report, ms)?;
            samples += 1;
            let current = moving_current(i, arm.currents()?)?;
            peak_current = peak_current.max(current);
            let pose = arm.raw()?;
            arm.verify_step(i, goal)?;
            if let Some(watch) = watch {
                watch.held(i, pose)?;
            }
            Ok((pose, current))
        })?;
        last_ms = elapsed;
        let after = pose[i];
        if wait_ms < 100 {
            refreshes += 1;
        }
        let context = |err: io::Error| {
            let Search { start, target, .. } = search;
            io::Error::other(format!(
                "{err} (from {start}, previous {actual}, now {after}, goal {goal}, target {target}, current {current}/{threshold}, {writes} commands, {samples} samples in {} ms)", started.elapsed().as_millis()
            ))
        };
        let state = check_feedback(
            actual,
            after,
            search.direction(),
            current,
            threshold,
            &mut stalled,
        )
        .map_err(context)?;
        if state != Feedback::CurrentLimit {
            plateau.observe(actual, after, stalled).map_err(context)?;
            if stalled == 0 {
                if let Some(watch) = watch {
                    watch.progress(i, after)?;
                }
            }
        }
        if search.finished(state, goal, after).map_err(context)? {
            if after != goal || state == Feedback::CurrentLimit {
                let hold = arm.calibration_goal(i, after)?;
                arm.step(i, hold, &mut || checkpoint(report))?;
            }
            if i == 1 {
                eprintln!("Shoulder lift search {} to {after} took {writes} commands, {samples} samples in {} ms, {refreshes} early reads, {lead_limited} updates limited by encoder lead, goal {goal}, current {current}/{threshold}, peak {peak_current}, {state:?}", search.start, started.elapsed().as_millis());
            }
            return Ok(after);
        }
        actual = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_budgets_are_whole_steps_bounded_by_the_servo() {
        for (joint, distance, step) in [
            (0, 2000, 50),
            (1, 3800, 100),
            (2, 2000, 50),
            (3, 1250, 50),
            (4, 1250, 50),
            (5, 1650, 50),
        ] {
            let s = Search::new(joint, 0, 4095);
            assert_eq!((s.target, s.step), (distance, step));
            assert_eq!(Search::new(joint, 4095, 0).target, 4095 - distance);
            for tick in 0..4096 {
                for bound in [0, 1000, 4095] {
                    let n = next_step(tick, bound, step);
                    assert!(n.abs_diff(tick) <= step && n.abs_diff(bound) <= tick.abs_diff(bound));
                }
            }
        }
        let s = Search::new(0, 2058, 988);
        assert_eq!(s.target, 988);
        assert_eq!(s.goal(2058, 2058, 0), 2008);
        assert_eq!(s.goal(2058, 2008, 1), 2008);
        assert_eq!(s.goal(2058, 1960, 0), 1958);
    }

    #[test]
    fn shoulder_refresh_is_rate_limited_and_shortens_a_lagged_climb() {
        for (from, bound) in [(3802, 53), (172, 3921)] {
            let search = Search::new(1, from, bound);
            let simulate = |fast: bool| {
                let mut actual = from;
                let mut prev = from;
                let mut last_ms = 100;
                let mut elapsed = 0;
                while prev != bound {
                    let (goal, wait) = if fast {
                        search.schedule(actual, prev, 0, last_ms)
                    } else {
                        // RC51 refreshed a lagging shoulder after 50 ms.
                        let full = search.goal(actual, prev, 0);
                        let lag = full.abs_diff(bound) > 100 && full.abs_diff(prev) < 100;
                        (next_step(prev, full, last_ms), if lag { 50 } else { 100 })
                    };
                    let budget = if fast { 2 * last_ms } else { last_ms };
                    assert!(prev.abs_diff(goal) <= budget.min(100) && goal.abs_diff(actual) <= 100);
                    assert!(goal.abs_diff(bound) < prev.abs_diff(bound));
                    if goal.abs_diff(bound) <= 100 {
                        assert_eq!(wait, 100);
                    }
                    // RC49 averaged ~48 ticks per 106 ms. Approximate the
                    // tracking response at both cadences with the same time constant.
                    let ms = wait + 6;
                    let response = 1.0 - (-f64::from(ms) / 162.).exp();
                    actual = (f64::from(actual) + (f64::from(goal) - f64::from(actual)) * response)
                        .round() as u16;
                    elapsed += u32::from(ms);
                    last_ms = wait;
                    prev = goal;
                }
                elapsed
            };
            let before = simulate(false);
            let after = simulate(true);
            eprintln!("Modeled shoulder climb to {bound}: {before} ms -> {after} ms");
            assert!(after < before);
            assert_eq!(search.schedule(from, from, 0, 100).1, 50);
            let first = next_step(from, bound, 100);
            let lagging = next_step(from, bound, 30);
            assert_eq!(search.schedule(lagging, first, 0, 50).1, 25);
            assert_eq!(search.schedule(first, first, 0, 25).0.abs_diff(first), 50);
            assert_eq!(
                Search::new(0, from, bound).schedule(from, from, 0, 100).1,
                100
            );
            assert_eq!(search.schedule(from, from, 1, 50), (from, 100));
        }
    }

    #[test]
    fn endpoint_depends_on_current_or_exhausted_commands_not_distance() {
        use Feedback::*;
        let down = Search::new(0, 2058, 988);
        assert!(down.finished(Stationary, 988, 1048).unwrap());
        assert!(down.finished(Stationary, 997, 1048).unwrap());
        assert!(down.finished(Stationary, 1108, 1150).is_err());
        assert!(!down.finished(Moving, 988, 1048).unwrap());
        assert!(down.finished(CurrentLimit, 1208, 1240).unwrap());
        assert!(down.finished(CurrentLimit, 2008, 2058).is_err());
        assert!(down.finished(CurrentLimit, 2008, 2060).is_err());
        let up = Search::new(0, 2047, 3103);
        assert!(up.finished(Stationary, 3103, 3057).unwrap());
        assert!(up.finished(Stationary, 3097, 3040).unwrap());
        assert!(up.finished(Stationary, 2200, 2200).is_err());
        assert!(up.finished(CurrentLimit, 2097, 950).is_err());
    }

    #[test]
    fn rc51_forward_crossing_is_progress_but_reverse_and_jumps_still_fail() {
        for (start, goal, before, after, reverse, jump) in [
            (173, 3921, 3920, 3929, 3907, 4031),
            (3802, 53, 54, 45, 67, 0),
        ] {
            let search = Search::new(1, start, goal);
            let mut stalled = 2;
            let state =
                check_feedback(before, after, search.direction(), 1, 375, &mut stalled).unwrap();
            assert_eq!((state, stalled), (Feedback::Moving, 0));
            Plateau::default().observe(before, after, stalled).unwrap();
            assert!(search.finished(state, goal, after).unwrap());
            assert!(check_feedback(before, reverse, search.direction(), 1, 375, &mut 0).is_err());
            let prior = if goal > start { jump - 111 } else { jump + 111 };
            assert!(check_feedback(prior, jump, search.direction(), 1, 375, &mut 0).is_err());
            assert_eq!(
                check_feedback(before, after, search.direction(), 376, 375, &mut 0).unwrap(),
                Feedback::CurrentLimit
            );
        }
    }

    #[test]
    fn reverse_drift_cannot_look_like_a_quiet_endpoint() {
        let mut p = Plateau::default();
        p.observe(1033, 1038, 1).unwrap();
        assert!(p.observe(1038, 1043, 2).is_err());
    }
}
