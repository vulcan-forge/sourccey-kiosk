//! Two independent motor buses, one lease and one progress sink. Only the
//! owner thread calls the sink. A worker must get a fresh acknowledgement
//! for every checkpoint, including the check just before a write.
use super::feedback::current_limit;
use super::{
    checkpoint, wait, Arm, Report, Side, SweepWait, FIXTURE_TOLERANCE, HOME_STABILITY_TICKS,
};
use serde_json::Value;
use std::{
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{
            AtomicBool, AtomicUsize,
            Ordering::{Acquire, Release},
        },
        mpsc::{self, SyncSender},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

type Request = (Value, SyncSender<io::Result<()>>);

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Paired calibration stopped")
}

#[derive(Default)]
pub(super) struct Pair {
    stopped: AtomicBool,
    lift_started: OnceLock<Instant>,
    pan_ready: AtomicBool,
    completed: [AtomicUsize; 2],
}

impl Pair {
    pub fn stop(&self) {
        self.stopped.store(true, Release);
    }

    fn check(&self) -> io::Result<()> {
        if self.stopped.load(Acquire) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    // Called on validated feedback, never on a UI stage or a commanded goal.
    fn left_lift(&self, from: u16, actual: u16, working: u16) {
        if from.saturating_sub(actual) > HOME_STABILITY_TICKS {
            self.lift_started.get_or_init(Instant::now);
            if actual <= working {
                self.pan_ready.store(true, Release);
            }
        }
    }

    pub fn await_pan(&self, report: &mut Report<'_>, delay: SweepWait) -> io::Result<()> {
        let began = Instant::now();
        while self.lift_started.get().is_none() {
            self.check()?;
            if began.elapsed() > Duration::from_secs(60) {
                return Err(io::Error::other("Left shoulder lift did not start"));
            }
            wait(report, 10)?;
        }
        // Right is still unpowered. Its frame and supported pose will be
        // checked afresh after both the time and position gates are open.
        delay(report, 3000)?;
        while !self.pan_ready.load(Acquire) {
            self.check()?;
            if self.lift_started.get().unwrap().elapsed() > Duration::from_secs(12) {
                return Err(io::Error::other(
                    "Left shoulder did not reach its working height",
                ));
            }
            wait(report, 10)?;
        }
        self.check()?;
        checkpoint(report)?;
        eprintln!(
            "Right pan cleared for fixture check {} ms after confirmed left lift motion",
            self.lift_started.get().unwrap().elapsed().as_millis()
        );
        Ok(())
    }

    pub fn finish(&self, side: Side, joint: usize) {
        self.completed[usize::from(side == Side::Right)].store(joint + 1, Release);
    }

    // Right may not overtake the left on the same joint. The final shoulder
    // returns are a separate phase, after both pan and lift surveys finish.
    fn ready(&self, side: Side, phase: usize) -> bool {
        match (side, phase) {
            (Side::Right, 0) => self.pan_ready.load(Acquire),
            (Side::Right, _) => self.completed[0].load(Acquire) > phase,
            (Side::Left, phase) if phase == super::JOINTS.len() => {
                self.completed[1].load(Acquire) >= 2
            }
            _ => true,
        }
    }

    pub fn enter(
        &self,
        side: Side,
        phase: usize,
        arm: &mut Arm,
        working: [u16; 6],
        report: &mut Report<'_>,
    ) -> io::Result<()> {
        let start = Instant::now();
        while !self.ready(side, phase) {
            self.check()?;
            checkpoint(report)?;
            if start.elapsed() > Duration::from_secs(25) {
                return Err(io::Error::other("Timed out waiting for the other arm"));
            }
            // No unmonitored waits with torque on. The preceding return
            // finished at the verified working pose with this goal latched.
            super::return_verified(working, arm.raw()?)?;
            for (joint, value) in arm.currents()?.into_iter().enumerate() {
                if value > current_limit(joint) {
                    return Err(io::Error::other("Excess holding current between sweeps"));
                }
            }
            let previous = phase.saturating_sub(1);
            arm.verify_step(previous, working[previous])?;
            wait(report, 20)?;
        }
        self.check()?;
        checkpoint(report)
    }
}

// An arm can only unlock its peer after a verified sample. During overlap,
// also monitor the joints expected to stay in place on this bus.
#[derive(Clone, Copy)]
pub(super) struct Watch<'a> {
    pub pair: &'a Pair,
    pub side: Side,
    pub working: [u16; 6],
}

impl Watch<'_> {
    pub fn held(&self, moving: usize, pose: [u16; 6]) -> io::Result<()> {
        self.pair.check()?;
        for (i, actual) in pose.into_iter().enumerate() {
            if i != moving && self.working[i].abs_diff(actual) > FIXTURE_TOLERANCE {
                return Err(io::Error::other(format!(
                    "{} {} moved during paired sweep",
                    super::name(self.side),
                    super::JOINTS[i]
                )));
            }
        }
        Ok(())
    }

    pub fn progress(&self, joint: usize, after: u16) -> io::Result<()> {
        if self.side == Side::Left && joint == 1 {
            let home = self.working[1];
            let working = super::shoulder_working_pose(self.side, home, 0, 4095)?;
            self.pair.left_lift(home, after, working);
        }
        Ok(())
    }
}

fn worker<T>(
    pair: &Pair,
    requests: SyncSender<Request>,
    run: impl FnOnce(&mut Report<'_>) -> io::Result<T>,
) -> io::Result<T> {
    let (reply, answers) = mpsc::sync_channel(0);
    let mut report = |update| {
        pair.check()?;
        requests
            .send((update, reply.clone()))
            .map_err(|_| cancelled())?;
        answers.recv().map_err(|_| cancelled())??;
        pair.check()
    };
    let result = catch_unwind(AssertUnwindSafe(|| run(&mut report)))
        .unwrap_or_else(|_| Err(io::Error::other("Calibration worker panicked")));
    if result.is_err() {
        pair.stop();
    }
    result
}

// Scoped borrows keep each serial port on a single worker. Joining both
// before returning also keeps the next profile transaction off both buses
// until all torque-off and controller-setting checks have finished.
pub(super) fn run<A: Send, T: Send>(
    [left, right]: &mut [A; 2],
    report: &mut Report<'_>,
    task: impl Fn(Side, &mut A, &Pair, &mut Report<'_>) -> io::Result<T> + Sync,
) -> io::Result<[T; 2]> {
    let pair = Pair::default();
    let launch = |side, arm: &mut A, tx| worker(&pair, tx, |r| task(side, arm, &pair, r));
    thread::scope(|scope| {
        let (tx, requests) = mpsc::sync_channel::<Request>(0);
        let other = tx.clone();
        let launch = &launch;
        // The first checkpoint cannot be acknowledged until both workers
        // exist. A thread creation failure therefore leaves both arms idle.
        let a = thread::Builder::new()
            .name("calibration-left".into())
            .spawn_scoped(scope, move || launch(Side::Left, left, tx))?;
        let b = thread::Builder::new()
            .name("calibration-right".into())
            .spawn_scoped(scope, move || launch(Side::Right, right, other))?;
        for (update, reply) in requests {
            let result = pair.check().and_then(|()| report(update));
            if result.is_err() {
                pair.stop();
            }
            if reply.send(result).is_err() {
                pair.stop();
            }
        }
        let join = |v: thread::Result<io::Result<T>>| {
            v.unwrap_or_else(|_| Err(io::Error::other("Arm thread failed")))
        };
        match (join(a.join()), join(b.join())) {
            (Ok(l), Ok(r)) => Ok([l, r]),
            (Err(l), Err(r)) => Err(io::Error::other(format!("Left: {l}. Right: {r}"))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn motion_and_clearance_precede_pan_and_the_follower_cannot_overtake() {
        let pair = Pair::default();
        let watch = Watch {
            pair: &pair,
            side: Side::Left,
            working: [2047, 3800, 2047, 2047, 2047, 2047],
        };
        watch.progress(0, 1000).unwrap();
        watch.progress(1, 3798).unwrap();
        assert!(pair.lift_started.get().is_none());
        watch.progress(1, 3750).unwrap();
        assert!(pair.lift_started.get().is_some());
        assert!(!pair.ready(Side::Right, 0));
        let mut pose = watch.working;
        pose[1] = 2304;
        assert!(watch.held(1, pose).is_ok());
        pose[0] += FIXTURE_TOLERANCE + 1;
        assert!(watch.held(1, pose).is_err());
        watch.progress(1, 2304).unwrap();
        pair.await_pan(&mut |_| Ok(()), |r, ms| {
            assert_eq!(ms, 3000);
            checkpoint(r)
        })
        .unwrap();
        assert!(pair.ready(Side::Right, 0));
        assert!(!pair.ready(Side::Left, 6));
        for joint in 1..=6 {
            assert!(!pair.ready(Side::Right, joint));
            pair.finish(Side::Left, joint);
            assert!(pair.ready(Side::Right, joint));
            pair.finish(Side::Right, joint);
            assert!(pair.ready(Side::Left, 6));
        }
    }

    #[test]
    fn peer_fault_stops_the_unpowered_waiter_and_the_owner_joins_both() {
        let owner = thread::current().id();
        let barrier = Barrier::new(2);
        let mut exited = [false; 2];
        let result = run(
            &mut exited,
            &mut |_| {
                assert_eq!(thread::current().id(), owner);
                Ok(())
            },
            |side, exited, pair, r| {
                assert_ne!(thread::current().id(), owner);
                checkpoint(r)?;
                barrier.wait();
                let result = if side == Side::Left {
                    Err(io::Error::other("pan failed"))
                } else {
                    pair.await_pan(r, wait)
                };
                *exited = true;
                result
            },
        );
        assert!(result.unwrap_err().to_string().contains("pan failed"));
        assert_eq!(exited, [true, true]);
    }
}
