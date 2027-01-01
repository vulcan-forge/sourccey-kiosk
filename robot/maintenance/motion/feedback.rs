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

pub(super) fn check_feedback(
    actual: u16,
    after: u16,
    to: u16,
    current: u16,
    threshold: u16,
    stalled: &mut u8,
) -> io::Result<Feedback> {
    if after.abs_diff(actual) > 110 || after.abs_diff(to) > actual.abs_diff(to) + 12 {
        return Err(io::Error::other("Unexpected encoder travel"));
    }
    if current > threshold {
        return Ok(Feedback::CurrentLimit);
    }
    *stalled = if actual.abs_diff(to).saturating_sub(after.abs_diff(to)) < 3 {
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

#[cfg(test)]
mod tests {
    use super::*;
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
                check_feedback(120, 120, 300, 5, 75, &mut stalled).unwrap(),
                expected
            );
        }
        assert_eq!(
            check_feedback(120, 165, 300, 10, 75, &mut stalled).unwrap(),
            Feedback::Moving
        );
        assert_eq!(stalled, 0);
        assert!(check_feedback(165, 130, 300, 0, 75, &mut stalled).is_err());
        assert!(check_feedback(165, 285, 300, 0, 75, &mut stalled).is_err());
        assert_eq!(
            check_feedback(165, 170, 300, 76, 75, &mut stalled).unwrap(),
            Feedback::CurrentLimit
        );
    }

    #[test]
    fn reverse_drift_is_neither_progress_nor_an_endpoint() {
        let mut stalled = 0;
        let mut actual = 2047;
        for after in [2042, 2037, 2032] {
            let state = check_feedback(actual, after, 3103, 2, 75, &mut stalled).unwrap();
            assert_eq!(state == Feedback::Stationary, after == 2032);
            actual = after;
        }
    }
}
