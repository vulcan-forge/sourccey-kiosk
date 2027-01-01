//! Common powered sample checks. Endpoint selection belongs to sweep.
use std::io;

pub(super) fn current_limit(joint: usize) -> u16 {
    if joint == 1 {
        375
    } else {
        75
    }
}

/// A current trip belongs to the moving joint only. A loaded joint
/// holding its pose must never be mistaken for the moving joint's limit.
pub(super) fn moving_current(moving: usize, currents: [u16; 6]) -> io::Result<u16> {
    for (i, &reading) in currents.iter().enumerate() {
        if i != moving && reading > current_limit(i) {
            return Err(io::Error::other(format!(
                "Excess holding current on {} ({reading}/{})",
                super::JOINTS[i],
                current_limit(i)
            )));
        }
    }
    Ok(currents[moving])
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Feedback {
    Moving,
    CurrentLimit,
    Stationary,
}

// A search moves in one direction through the endpoint. A return must
// actually converge on the fixture, including after overshooting it.
#[derive(Clone, Copy)]
pub(super) enum Travel {
    Increasing,
    Decreasing,
    ToFixture(u16),
}

pub(super) fn check_feedback(
    actual: u16,
    after: u16,
    travel: Travel,
    current: u16,
    threshold: u16,
    stalled: &mut u8,
) -> io::Result<Feedback> {
    let progress = match travel {
        Travel::Increasing => i32::from(after) - i32::from(actual),
        Travel::Decreasing => i32::from(actual) - i32::from(after),
        Travel::ToFixture(to) => i32::from(actual.abs_diff(to)) - i32::from(after.abs_diff(to)),
    };
    if after.abs_diff(actual) > 110 || progress < -12 {
        return Err(io::Error::other("Unexpected encoder travel"));
    }
    if current > threshold {
        return Ok(Feedback::CurrentLimit);
    }
    *stalled = if progress < 3 {
        stalled.saturating_add(1)
    } else {
        0
    };
    Ok(if *stalled >= 3 {
        Feedback::Stationary
    } else {
        Feedback::Moving
    })
}

// A fast sample can advance a moving shoulder or stop on excess current.
// Only count a missed move after a full 100 ms. Check each segment as
// well as the aggregate travel that the caller checks before advancing.
pub(super) fn sample_step(
    joint: usize,
    before: u16,
    travel: Travel,
    wait_ms: u16,
    mut sample: impl FnMut(u64) -> io::Result<([u16; 6], u16)>,
) -> io::Result<([u16; 6], u16, u16)> {
    let (pose, current) = sample(u64::from(wait_ms))?;
    if wait_ms < 100 {
        let threshold = current_limit(joint);
        let mut missed = 0;
        let state = check_feedback(before, pose[joint], travel, current, threshold, &mut missed)?;
        if state != Feedback::CurrentLimit && missed != 0 {
            let (next, current) = sample(u64::from(100 - wait_ms))?;
            check_feedback(pose[joint], next[joint], travel, current, threshold, &mut 0)?;
            return Ok((next, current, 100));
        }
    }
    Ok((pose, current, wait_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Travel::ToFixture;
    #[test]
    fn shoulder_speed_preserves_full_stall_windows_and_checks_every_sample() {
        for wait in [25, 50] {
            for travel in [Travel::Increasing, ToFixture(600)] {
                let mut waits = Vec::new();
                let (pose, _, elapsed) = sample_step(1, 500, travel, wait, |ms| {
                    waits.push(ms);
                    Ok(([if waits.len() == 1 { 500 } else { 520 }; 6], 3))
                })
                .unwrap();
                assert_eq!(waits, [u64::from(wait), u64::from(100 - wait)]);
                assert_eq!((pose[1], elapsed), (520, 100));
                let (_, current, elapsed) =
                    sample_step(1, 500, travel, wait, |_| Ok(([500; 6], 376))).unwrap();
                assert_eq!((current, elapsed), (376, wait));
                assert!(sample_step(1, 500, travel, wait, |_| Ok(([487; 6], 1))).is_err());
                let mut samples = [500, 487].into_iter();
                assert!(sample_step(1, 500, travel, wait, |_| Ok((
                    [samples.next().unwrap(); 6],
                    1
                )))
                .is_err());
            }
        }
    }

    #[test]
    fn holding_shoulder_current_is_not_an_elbow_limit() {
        assert_eq!(moving_current(2, [0, 375, 76, 0, 0, 0]).unwrap(), 76);
        assert!(moving_current(2, [0, 376, 76, 0, 0, 0]).is_err());
        assert_eq!(moving_current(1, [0, 376, 0, 0, 0, 0]).unwrap(), 376);
    }
    #[test]
    fn feedback_detects_stall_wrong_direction_and_current() {
        let mut stalled = 0;
        for expected in [Feedback::Moving, Feedback::Moving, Feedback::Stationary] {
            assert_eq!(
                check_feedback(120, 120, ToFixture(300), 5, 75, &mut stalled).unwrap(),
                expected
            );
        }
        assert_eq!(
            check_feedback(120, 165, ToFixture(300), 10, 75, &mut stalled).unwrap(),
            Feedback::Moving
        );
        assert_eq!(stalled, 0);
        assert!(check_feedback(165, 130, ToFixture(300), 0, 75, &mut stalled).is_err());
        assert!(check_feedback(165, 285, ToFixture(300), 0, 75, &mut stalled).is_err());
        assert_eq!(
            check_feedback(165, 170, ToFixture(300), 76, 75, &mut stalled).unwrap(),
            Feedback::CurrentLimit
        );
    }

    #[test]
    fn reverse_drift_is_neither_progress_nor_an_endpoint() {
        let mut stalled = 0;
        let mut actual = 2047;
        for after in [2042, 2037, 2032] {
            let state =
                check_feedback(actual, after, ToFixture(3103), 2, 75, &mut stalled).unwrap();
            assert_eq!(state == Feedback::Stationary, after == 2032);
            actual = after;
        }
    }
}
