use super::{checkpoint, wait, Report};
use crate::{
    calibration::{
        profile::Profile, shoulder_rest, ArmCalibration, LiftCalibration, Side,
        HOME_STABILITY_TICKS, JOINTS,
    },
    drivers::motors::{Arm, Base, LiftSensor},
};
use serde_json::json;
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

const SIDES: [Side; 2] = [Side::Left, Side::Right];
fn name(side: Side) -> &'static str {
    if side == Side::Left {
        "left"
    } else {
        "right"
    }
}

pub fn release(report: &mut Report<'_>) -> io::Result<()> {
    let mut result = Ok(());
    for side in SIDES {
        report(json!({"stage":format!("Releasing {} arm",name(side))}))?;
        result = result.and(Arm::open_for_calibration(side).and_then(|mut a| a.release()));
    }
    result
}

fn powered<T>(
    arm: &mut Arm,
    profile: &ArmCalibration,
    report: &mut Report<'_>,
    run: impl FnOnce(&mut Arm, &mut Report<'_>) -> io::Result<T>,
) -> io::Result<T> {
    checkpoint(report)?;
    arm.enable_checked(profile, &mut || checkpoint(report))?;
    let result = run(arm, report);
    // Neither cancellation nor a failed sample may skip cleanup.
    let hold = arm.hold();
    let release = arm.release();
    if let Err(err) = release {
        let cause = result
            .as_ref()
            .err()
            .map(|e| format!("{e}. "))
            .unwrap_or_default();
        return Err(io::Error::other(format!(
            "{cause}Torque release unconfirmed: {err}"
        )));
    }
    let value = result?;
    hold?;
    Ok(value)
}

fn next_step(from: u16, to: u16) -> u16 {
    if from < to {
        to.min(from.saturating_add(50))
    } else {
        to.max(from.saturating_sub(50))
    }
}
// Like Python, advance the requested position rather than re-anchoring
// every step at a lagging encoder. Never increase the load on a stalled
// joint. Keep the goal within two steps of observed motion.
fn sweep_goal(actual: u16, previous: u16, to: u16, stalled: u8) -> u16 {
    if stalled > 0 {
        return previous;
    }
    let base = if previous.abs_diff(to) < actual.abs_diff(to) {
        previous
    } else {
        actual
    };
    next_step(base, to).clamp(actual.saturating_sub(100), actual.saturating_add(100))
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Feedback {
    Moving,
    CurrentLimit,
    Stationary,
}

fn check_feedback(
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

fn covered_span(start: u16, after: u16, to: u16) -> bool {
    let delta = if to > start {
        after.saturating_sub(start)
    } else {
        start.saturating_sub(after)
    };
    to != start && u32::from(delta) * 10 >= u32::from(to.abs_diff(start)) * 8
}

// Only the search may record an actual position short of its target.
// A stationary motor is not evidence of an endpoint until the final
// goal is confirmed, within fixture tolerance and past the early-stop guard.
fn search_finished(
    state: Feedback,
    start: u16,
    goal: u16,
    after: u16,
    to: u16,
) -> io::Result<bool> {
    let near = after.abs_diff(to) <= 8;
    let complete = match state {
        Feedback::Moving => near,
        Feedback::CurrentLimit => true,
        Feedback::Stationary if near => true,
        Feedback::Stationary if goal == to && after.abs_diff(to) <= FIXTURE_TOLERANCE => true,
        Feedback::Stationary => return Err(io::Error::other("No encoder progress")),
    };
    if complete && !covered_span(start, after, to) {
        return Err(io::Error::other(
            "Unexpected early stop. Check fixture and obstructions.",
        ));
    }
    Ok(complete)
}
type SweepWait = fn(&mut Report<'_>, u64) -> io::Result<()>;

fn search_limit(
    arm: &mut Arm,
    i: usize,
    to: u16,
    report: &mut Report<'_>,
    sample_wait: SweepWait,
) -> io::Result<u16> {
    let mut actual = arm.raw()?[i];
    let start = actual;
    let mut previous = actual;
    let started = Instant::now();
    let mut stalled = 0;
    let threshold = if i == 1 { 375 } else { 75 };
    while actual.abs_diff(to) > 8 {
        checkpoint(report)?;
        if started.elapsed() > Duration::from_secs(12) {
            return Err(io::Error::other(format!(
                "Joint travel timed out at {actual}, target {to}"
            )));
        }
        let goal = sweep_goal(actual, previous, to, stalled);
        if goal != previous {
            arm.step(i, goal, &mut || checkpoint(report))?;
            previous = goal;
        }
        sample_wait(report, 100)?;
        let after = arm.raw()?[i];
        let current = arm.current(i)?;
        let context = |err: io::Error| {
            io::Error::other(format!("{err} (from {start}, now {after}, goal {goal}, target {to}, current {current}/{threshold})"))
        };
        let state =
            check_feedback(actual, after, to, current, threshold, &mut stalled).map_err(context)?;
        arm.verify_step(i, goal).map_err(context)?;
        if search_finished(state, start, goal, after, to).map_err(context)? {
            if state != Feedback::Moving {
                arm.hold()?;
            }
            return Ok(after);
        }
        actual = after;
    }
    Ok(actual)
}

const FIXTURE_TOLERANCE: u16 = 45;

// Python _move_calibration_slow interpolates 30 intervals at 10 Hz.
// Long returns need more intervals to keep the 50-tick command bound.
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
    fn new(from: u16, target: u16) -> Self {
        Self {
            from,
            target,
            actual: from,
            interval: 0,
            intervals: from.abs_diff(target).div_ceil(50).max(30),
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

fn return_to_fixture(
    arm: &mut Arm,
    i: usize,
    origin: [u16; 6],
    report: &mut Report<'_>,
    sample_wait: SweepWait,
) -> io::Result<[u16; 6]> {
    let started = Instant::now();
    let mut ramp = ReturnRamp::new(arm.raw()?[i], origin[i]);
    let threshold = if i == 1 { 375 } else { 75 };
    let mut last_goal = None;
    loop {
        checkpoint(report)?;
        if started.elapsed() > Duration::from_secs(12) {
            return Err(io::Error::other("Joint return timed out"));
        }
        let goal = ramp.goal();
        if last_goal != Some(goal) {
            arm.step(i, goal, &mut || checkpoint(report))?;
            last_goal = Some(goal);
        }
        sample_wait(report, 100)?;
        let pose = arm.raw()?;
        let current = arm.current(i)?;
        arm.verify_step(i, goal)?;
        if ramp.observe(pose[i], current, threshold).map_err(|err| {
            io::Error::other(format!(
                "{err} (from {}, now {}, goal {goal}, target {}, current {current}/{threshold})",
                ramp.from, pose[i], ramp.target
            ))
        })? {
            return_verified(origin, pose)?;
            return Ok(pose);
        }
    }
}

fn verify_travel(cal: &ArmCalibration, pose: [u16; 6]) -> io::Result<()> {
    for (index, value) in pose.into_iter().enumerate() {
        if cal.position(index, value).is_err() {
            let m = cal.motors[index];
            return Err(io::Error::other(format!(
                "{} at {value} ticks outside verified travel {}..{}",
                JOINTS[index], m.range_min, m.range_max
            )));
        }
    }
    Ok(())
}

pub(super) fn return_verified(origin: [u16; 6], feedback: [u16; 6]) -> io::Result<()> {
    if origin
        .into_iter()
        .zip(feedback)
        .any(|(a, b)| a.abs_diff(b) > FIXTURE_TOLERANCE)
    {
        return Err(io::Error::other("Arm did not return to fixture"));
    }
    Ok(())
}
// Reuse the verified resting edge for the fixture calculation. A few
// counts of settling *inside* the range must not shrink the unswept end
// and invalidate the next sample. Use raw readings for stability, and
// compute hold/return positions independently from the measured pose.
fn arm_fixture(
    side: Side,
    mut pose: [u16; 6],
    limits: crate::calibration::homing::Envelope,
) -> io::Result<ArmCalibration> {
    let (lo, hi, _) = limits[1];
    if let Some(rest) = shoulder_rest(side, lo, hi) {
        if (1..4095).contains(&pose[1]) && pose[1].abs_diff(rest) <= HOME_STABILITY_TICKS {
            pose[1] = rest;
        }
    }
    ArmCalibration::from_fixture(side, pose, limits)
}

fn initial_range(side: Side, i: usize, home: u16, lo: u16, hi: u16) -> (u16, u16) {
    match (side, i) {
        // Lift and jaw each search one direction only. Preserve the
        // commissioned rest edge and the Python jaw allowance.
        (Side::Left, 1) => (home, hi),
        (Side::Right, 1) => (lo, home),
        (Side::Left, 5) => (lo.max(home.saturating_sub(25)), home),
        (Side::Right, 5) => (home, hi.min(home.saturating_add(25))),
        _ => (home, home),
    }
}
fn calibrate_arm(
    side: Side,
    full: bool,
    recenter: bool,
    report: &mut Report<'_>,
) -> io::Result<(ArmCalibration, [u16; 6])> {
    let label = name(side);
    report(json!({"stage":format!("Checking {label} fixture")}))?;
    let mut arm = Arm::open_for_calibration(side)?;
    calibrate_open_arm(&mut arm, side, full, recenter, report, wait)
}

fn calibrate_open_arm(
    arm: &mut Arm,
    side: Side,
    full: bool,
    recenter: bool,
    report: &mut Report<'_>,
    sample_wait: SweepWait,
) -> io::Result<(ArmCalibration, [u16; 6])> {
    let label = name(side);
    let envelope = arm.envelope()?;
    checkpoint(report)?;
    arm.release()?;
    wait(report, 120)?;
    let start = arm.raw()?;
    wait(report, 70)?;
    if start
        .into_iter()
        .zip(arm.raw()?)
        .any(|(a, b)| a.abs_diff(b) > HOME_STABILITY_TICKS)
    {
        return Err(io::Error::other(
            "Support arm in a stable fixture before calibration",
        ));
    }
    let mut cal = arm_fixture(side, start, envelope)?;
    let start = cal.hold_targets(start)?;
    let original = cal.clone();
    if full {
        powered(arm, &original, report, |a, r| {
            for index in 0..cal.motors.len() {
                let m = cal.motors[index];
                let home = start[index];
                let (mut lo, mut hi) = initial_range(side, index, home, m.range_min, m.range_max);
                let positive_first = side == Side::Left;
                for positive in [positive_first, !positive_first] {
                    if (index == 1 && positive == positive_first)
                        || (index == 5 && positive != positive_first)
                    {
                        continue;
                    }
                    let end = if positive { m.range_max } else { m.range_min };
                    if home.abs_diff(end) < 40 {
                        continue;
                    }
                    r(
                        json!({"stage":format!("{label} {} limit",JOINTS[index]),"detail":if positive{"Increasing"}else{"Decreasing"}}),
                    )?;
                    let context = |phase: &str, err: io::Error| {
                        io::Error::other(format!("{label} {} {phase}: {err}", JOINTS[index]))
                    };
                    let measured = search_limit(a, index, end, r, sample_wait).map_err(|e| {
                        context(if positive { "increasing" } else { "decreasing" }, e)
                    })?;
                    if !covered_span(home, measured, end) {
                        return Err(io::Error::other(
                            "Unexpected early stop. Check fixture and obstructions.",
                        ));
                    }
                    if positive {
                        hi = measured.min(end)
                    } else {
                        lo = measured.max(end)
                    }
                    let pose = return_to_fixture(a, index, start, r, sample_wait)
                        .map_err(|e| context("return", e))?;
                    // Narrow only the edges already surveyed. The opposite
                    // edge on a two-way search is still unmeasured.
                    if positive || index == 5 {
                        cal.motors[index].range_max = hi;
                    }
                    if !positive || index == 5 {
                        cal.motors[index].range_min = lo;
                    }
                    // The commissioned shoulder edge is still in effect while
                    // the measured right shoulder awaits recentering.
                    verify_travel(&original, pose).map_err(|e| context("return", e))?;
                    verify_travel(&cal, original.hold_targets(pose)?)
                        .map_err(|e| context("return", e))?;
                }
                if hi <= lo {
                    return Err(io::Error::other("Unverified joint span"));
                }
                cal.motors[index].range_min = lo;
                cal.motors[index].range_max = hi;
            }
            return_verified(start, a.raw()?)
        })?;
    }
    let released = arm.raw()?;
    return_verified(start, released)?;
    verify_travel(&original, released)?;
    // Only homeFull translates the measured frame after torque-off.
    let observed = if recenter {
        original.hold_targets(released)?
    } else {
        released
    };
    verify_travel(&cal, observed)?;
    Ok((cal, start))
}

#[derive(Default)]
struct Stable {
    anchor: Option<(u16, Duration)>,
}
impl Stable {
    fn endpoint(&mut self, raw: u16, elapsed: Duration) -> bool {
        if elapsed < Duration::from_secs(1) {
            return false;
        }
        match self.anchor {
            Some((v, since)) if v.abs_diff(raw) <= 2 => {
                elapsed.saturating_sub(since) >= Duration::from_secs(3)
            }
            _ => {
                self.anchor = Some((raw, elapsed));
                false
            }
        }
    }
}
fn seek(
    base: &mut Base,
    sensor: &mut LiftSensor,
    up: bool,
    report: &mut Report<'_>,
) -> io::Result<u16> {
    let mut stable = Stable::default();
    let start = Instant::now();
    let mut previous = sensor.adc()?;
    let result = (|| loop {
        checkpoint(report)?;
        let t = start.elapsed();
        if t >= Duration::from_secs(60) {
            return Err(io::Error::other("Lift limit timeout"));
        }
        let reading = sensor.adc()?;
        if reading.abs_diff(previous) > 64 {
            return Err(io::Error::other("Unstable lift sensor"));
        }
        previous = reading;
        if stable.endpoint(reading, t) {
            return Ok(reading);
        }
        base.seek(up)?;
        wait(report, 20)?;
    })();
    base.stop_lift()?;
    let endpoint = result?;
    wait(report, 250)?;
    if sensor.adc()?.abs_diff(endpoint) > 12 {
        return Err(io::Error::other("Lift stopped away from measured limit"));
    }
    Ok(endpoint)
}
pub(super) fn calibrate_lift(
    root: &Path,
    chip: Option<i32>,
    full: bool,
    report: &mut Report<'_>,
) -> io::Result<LiftCalibration> {
    let mut sensor = LiftSensor::open()?;
    if !full {
        let cal = Profile::previous_lift(root)?;
        sensor.read(&cal)?;
        return Ok(cal);
    }
    let mut base = outputs(chip)?;
    report(json!({"stage":"Verifying bottom lift limit"}))?;
    let bottom = seek(&mut base, &mut sensor, false, report)?;
    report(json!({"stage":"Verifying top lift limit"}))?;
    let top = seek(&mut base, &mut sensor, true, report)?;
    LiftCalibration::from_stops(bottom, top)
}

// Check both actual servo envelopes before releasing either arm or moving
// the lift. Never reuse a preflight pose for calibration after release.
fn check_fixtures(
    report: &mut Report<'_>,
    mut inspect: impl FnMut(Side) -> io::Result<ArmCalibration>,
) -> io::Result<()> {
    let mut failures = Vec::new();
    for side in SIDES {
        report(json!({"stage":format!("Reading {} arm fixture", name(side))}))?;
        if let Err(error) = inspect(side) {
            failures.push(error.to_string());
        }
    }
    checkpoint(report)?;
    if failures.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Calibration stopped before torque release. {}",
            failures.join(". ")
        )))
    }
}

fn inspect_fixture(side: Side) -> io::Result<ArmCalibration> {
    let read = || {
        let mut arm = Arm::open_for_calibration(side)?;
        let limits = arm.envelope()?;
        Ok::<_, io::Error>((arm.raw()?, limits))
    };
    let (pose, limits) =
        read().map_err(|e| io::Error::other(format!("{side:?} arm read failed: {e}")))?;
    arm_fixture(side, pose, limits)
}

// An out-of-range resting sample is useful feedback, not an instruction
// to move. This path owns both ports and never sends a motor write.
type Pose = [[u16; 6]; 2];
type Limits = [[(u16, u16, i16); 6]; 2];

#[derive(Default)]
struct Capture {
    anchor: Option<(Pose, Duration)>,
}

impl Capture {
    fn sample(
        &mut self,
        pose: Pose,
        limits: Limits,
        elapsed: Duration,
    ) -> Result<Option<[ArmCalibration; 2]>, String> {
        let [left, right] = std::array::from_fn(|i| arm_fixture(SIDES[i], pose[i], limits[i]));
        let arms = match (left, right) {
            (Ok(l), Ok(r)) => [l, r],
            (l, r) => {
                self.anchor = None;
                return Err([l.err(), r.err()]
                    .into_iter()
                    .flatten()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join(". "));
            }
        };
        Ok(self.stable(pose, elapsed).then_some(arms))
    }

    // Encoder stability is meaningful even when the pose cannot be used
    // for motion. A diagnostic sample never changes the validated anchor.
    fn stable(&mut self, pose: Pose, elapsed: Duration) -> bool {
        if let Some((anchor, since)) = self.anchor {
            let stable = anchor
                .iter()
                .flatten()
                .zip(pose.iter().flatten())
                .all(|(a, b)| a.abs_diff(*b) <= HOME_STABILITY_TICKS);
            if stable {
                return elapsed.saturating_sub(since) >= Duration::from_secs(1);
            }
        }
        self.anchor = Some((pose, elapsed));
        false
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CaptureMode {
    Inspect,
    SaveIfReleased,
    Supervised,
}

enum Reading {
    Profile(Profile),
    NeedsConsent,
    Diagnostic(String),
}

// A first tap can measure with either torque state. A scan cannot fall
// through to a torque release or powered sweep, even after a retry.
pub(super) fn measure(root: &Path, save: bool, report: &mut Report<'_>) -> io::Result<()> {
    match passive_capture(
        root,
        report,
        if save {
            CaptureMode::SaveIfReleased
        } else {
            CaptureMode::Inspect
        },
    )? {
        Reading::Profile(profile) => {
            report(json!({"stage":"Saving verified calibration"}))?;
            profile.save(root, &mut || checkpoint(report))
        }
        Reading::NeedsConsent => {
            report(json!({"stage":"Measurement complete","result":"measured"}))
        }
        Reading::Diagnostic(detail) => {
            report(json!({"stage":"Inspection complete","result":"inspected","detail":detail}))
        }
    }
}

// None is possible only at entry, before sampling, when a supported
// torque release still requires the original supervised procedure.
fn passive_standard(root: &Path, report: &mut Report<'_>) -> io::Result<Option<Profile>> {
    match passive_capture(root, report, CaptureMode::Supervised)? {
        Reading::Profile(profile) => Ok(Some(profile)),
        Reading::NeedsConsent => Ok(None),
        Reading::Diagnostic(detail) => Err(io::Error::other(detail)),
    }
}

fn passive_capture(root: &Path, report: &mut Report<'_>, mode: CaptureMode) -> io::Result<Reading> {
    checkpoint(report)?;
    let mut left = Arm::open_for_calibration(Side::Left)?;
    let mut right = Arm::open_for_calibration(Side::Right)?;
    let limits = [left.envelope()?, right.envelope()?];
    let torque_off = [left.released()?, right.released()?];
    let released = torque_off == [true, true];
    if !released && mode == CaptureMode::Supervised {
        return Ok(Reading::NeedsConsent);
    }
    let mut capture = Capture::default();
    let mut inspection = Capture::default();
    let started = Instant::now();
    loop {
        checkpoint(report)?;
        if [left.released()?, right.released()?] != torque_off {
            return Err(io::Error::other(
                "Torque changed during passive calibration",
            ));
        }
        let pose = [left.raw()?, right.raw()?];
        let elapsed = started.elapsed();
        let sample = capture.sample(pose, limits, elapsed);
        if sample.is_ok() {
            inspection.anchor = None;
        }
        match sample {
            Err(detail) => {
                if mode == CaptureMode::Inspect && inspection.stable(pose, elapsed) {
                    return Ok(Reading::Diagnostic(detail));
                }
                let stage = if released {
                    "Waiting for alignment · torque off"
                } else {
                    "Holding torque active · do not force joints"
                };
                report(json!({"stage":stage,"detail":detail}))?;
                if started.elapsed() >= Duration::from_secs(90) {
                    return Err(io::Error::other(detail));
                }
            }
            Ok(None) => {
                report(json!({"stage":"Checking pose stability","detail":"Reading both arms."}))?
            }
            Ok(Some(arms)) => {
                if !released || mode == CaptureMode::Inspect {
                    return Ok(Reading::NeedsConsent);
                }
                let lift = calibrate_lift(root, None, false, report)?;
                if [left.envelope()?, right.envelope()?] != limits
                    || !left.released()?
                    || !right.released()?
                {
                    return Err(io::Error::other(
                        "Servo settings changed during calibration",
                    ));
                }
                // Require the final independent read to fit the exact proposed profile.
                let last = [left.raw()?, right.raw()?];
                let valid = arms
                    .iter()
                    .zip(last)
                    .all(|(arm, raw)| arm.observation(raw).iter().all(Option::is_some));
                if valid && matches!(capture.sample(last, limits, started.elapsed()), Ok(Some(_))) {
                    return Ok(Reading::Profile(Profile { arms, lift }));
                }
                capture.anchor = None;
            }
        }
        if started.elapsed() >= Duration::from_secs(90) {
            return Err(io::Error::other(
                "No stable validated pose in 90 seconds. Previous calibration retained.",
            ));
        }
        wait(report, 150)?;
    }
}

pub fn calibrate(
    root: &Path,
    chip: Option<i32>,
    job: &str,
    report: &mut Report<'_>,
) -> io::Result<()> {
    let mut reference = None;
    let modes: &[bool] = match job {
        "qa" => &[false, true, false],
        "full" | "homeFull" => &[true],
        "calibrate" => &[false],
        _ => return Err(io::Error::other("Unknown calibration")),
    };
    if job == "calibrate" {
        if let Some(profile) = passive_standard(root, report)? {
            report(json!({"stage":"Committing verified calibration"}))?;
            return profile.save(root, &mut || checkpoint(report));
        }
    }
    check_fixtures(report, inspect_fixture)?;
    let mut result: Option<Profile> = None;
    for (n, &full) in modes.iter().enumerate() {
        report(
            json!({"stage":format!("Calibration {}/{} · {}",n+1,modes.len(),if full{"Advanced"}else{"Standard"})}),
        )?;
        let lift = if n > 0 && !full {
            // The final fixture pass follows the advanced lift sweep. A
            // previous generation may have different limits.
            let measured = &result
                .as_ref()
                .ok_or_else(|| io::Error::other("No lift profile"))?
                .lift;
            LiftSensor::open()?.read(measured)?;
            measured.clone()
        } else {
            calibrate_lift(root, chip, full, report)?
        };
        let (left, l) = calibrate_arm(Side::Left, full, job == "homeFull", report)?;
        let (right, r) = calibrate_arm(Side::Right, full, job == "homeFull", report)?;
        if let Some((a, b)) = reference {
            return_verified(a, l)?;
            return_verified(b, r)?;
        }
        reference.get_or_insert((l, r));
        // QA verifies a final standard pose without discarding the measured
        // travel envelope from the advanced pass.
        if full || result.is_none() {
            result = Some(Profile {
                arms: [left, right],
                lift,
            })
        }
    }
    report(json!({"stage":"Committing verified calibration"}))?;
    let mut profile = result.ok_or_else(|| io::Error::other("No calibration"))?;
    let (l, r) = reference.ok_or_else(|| io::Error::other("Missing arm fixtures"))?;
    if job == "homeFull" {
        super::homing::save_measured(root, &mut profile, [l, r], report)
    } else {
        for ((side, fixture), cal) in SIDES.into_iter().zip([l, r]).zip(&profile.arms) {
            checkpoint(report)?;
            let mut arm = Arm::open_for_calibration(side)?;
            if !arm.released()? {
                return Err(io::Error::other("Torque changed before profile save"));
            }
            let raw = arm.raw()?;
            return_verified(fixture, raw)?;
            verify_travel(cal, raw)?;
        }
        profile.save(root, &mut || checkpoint(report))
    }
}
fn outputs(chip: Option<i32>) -> io::Result<Base> {
    Base::open(
        chip.ok_or_else(|| io::Error::other("RP1 GPIO chip must be configured"))?,
        false,
    )
}
fn arms(profile: &Profile, report: &mut Report<'_>) -> io::Result<()> {
    for (side, cal) in SIDES.into_iter().zip(&profile.arms) {
        let mut arm = Arm::open_for_calibration(side)?;
        powered(&mut arm, cal, report, |a, r| {
            for (i, joint) in JOINTS.iter().enumerate() {
                r(json!({"stage":format!("{} arm · {joint}",name(side))}))?;
                let start = a.feedback(cal)?[i];
                let target = start
                    + if start > if i == 5 { 50. } else { 0. } {
                        -2.8
                    } else {
                        2.8
                    };
                for dest in [target, start] {
                    checkpoint(r)?;
                    let mut goals = [None; 6];
                    goals[i] = Some(dest);
                    a.command(cal, goals)?;
                    let mut reached = false;
                    for _ in 0..24 {
                        wait(r, 50)?;
                        let p = a.feedback(cal)?[i];
                        if (p - start).abs() > 6. {
                            return Err(io::Error::other("Unexpected joint travel"));
                        }
                        if (dest - p).abs() <= 0.9 {
                            reached = true;
                            break;
                        }
                    }
                    if !reached {
                        return Err(io::Error::other("Joint failed to reach target"));
                    }
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}
fn lift(profile: &Profile, chip: Option<i32>, report: &mut Report<'_>) -> io::Result<()> {
    let mut sensor = LiftSensor::open()?;
    let mut base = outputs(chip)?;
    let sign = if sensor.read(&profile.lift)? > 0. {
        -1.
    } else {
        1.
    };
    for dir in [sign, -sign] {
        report(json!({"stage":if dir>0.{"Lift up"}else{"Lift down"}}))?;
        let before = sensor.read(&profile.lift)?;
        let target = (before + dir * 7.).clamp(-100., 100.);
        for _ in 0..15 {
            checkpoint(report)?;
            let cur = sensor.read(&profile.lift)?;
            if !(-0.5..=15.).contains(&((cur - before) * dir)) {
                return Err(io::Error::other("Lift travel outside envelope"));
            }
            base.lift(cur, target)?;
            wait(report, 20)?;
        }
        base.stop_lift()?;
        wait(report, 150)?;
        if !(0.5..=15.).contains(&((sensor.read(&profile.lift)? - before) * dir)) {
            return Err(io::Error::other("Lift feedback mismatch"));
        }
    }
    Ok(())
}
pub fn qa(
    section: &str,
    root: &Path,
    chip: Option<i32>,
    report: &mut Report<'_>,
) -> io::Result<()> {
    match section {
        "calibration" => calibrate(root, chip, "qa", report),
        "arms" => arms(&Profile::read(root)?, report),
        "lift" => lift(&Profile::read(root)?, chip, report),
        "wheels" => {
            let mut base = outputs(chip)?;
            for (label, x, y, t) in [
                ("Forward", 1., 0., 0.),
                ("Backward", -1., 0., 0.),
                ("Left", 0., 1., 0.),
                ("Right", 0., -1., 0.),
                ("Rotate left", 0., 0., 1.),
                ("Rotate right", 0., 0., -1.),
            ] {
                report(
                    json!({"stage":label,"detail":"Watch wheel rotation. No encoder feedback."}),
                )?;
                for _ in 0..9 {
                    checkpoint(report)?;
                    base.drive(x * 0.8, y * 0.8, t * 0.8)?;
                    wait(report, 20)?;
                }
                base.stop()?;
                wait(report, 650)?;
            }
            Ok(())
        }
        _ => Err(io::Error::other("Unknown motion test")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shoulder_fixture(side: Side, ticks: u16) -> io::Result<ArmCalibration> {
        let mut pose = [2047; 6];
        pose[1] = ticks;
        let mut limits = [(1, 4094, 0); 6];
        limits[1] = match side {
            Side::Left => (53, 3800, -456),
            Side::Right => (173, 3921, 541),
        };
        ArmCalibration::from_fixture(side, pose, limits)
    }

    #[test]
    fn raw_inspection_can_finish_while_arming_is_invalid() {
        let mut pose = [[2047; 6]; 2];
        pose[0][1] = 3813;
        pose[1][1] = 172;
        let mut inspection = Capture::default();
        assert!(!inspection.stable(pose, Duration::ZERO));
        assert!(inspection.stable(pose, Duration::from_secs(1)));
        assert!(shoulder_fixture(Side::Left, pose[0][1]).is_err());
        assert!(shoulder_fixture(Side::Right, pose[1][1]).is_err());
    }

    #[test]
    fn standard_recovers_after_outside_samples_without_widening_either_range() {
        let mut limits = [[(1, 4094, 0); 6]; 2];
        limits[0][1] = (53, 3800, -456);
        limits[1][1] = (173, 3921, 541);
        let mut pose = [[2047; 6]; 2];
        pose[0][1] = 3813;
        pose[1][1] = 164;
        let mut capture = Capture::default();
        let why = capture.sample(pose, limits, Duration::ZERO).unwrap_err();
        assert!(why.contains("Left shoulder lift") && why.contains("Right shoulder lift"));
        pose[0][1] = 3758;
        pose[1][1] = 239;
        assert_eq!(
            capture.sample(pose, limits, Duration::from_secs(1)),
            Ok(None)
        );
        pose[0][1] = 3809;
        assert!(capture
            .sample(pose, limits, Duration::from_secs(2))
            .is_err());
        pose[0][1] = 3758;
        assert_eq!(
            capture.sample(pose, limits, Duration::from_secs(3)),
            Ok(None)
        );
        pose[0][0] += 12;
        assert_eq!(
            capture.sample(pose, limits, Duration::from_secs(4)),
            Ok(None)
        );
        let [l, r] = capture
            .sample(pose, limits, Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(l.position(1, 3801).is_err());
        assert!(r.position(1, 172).is_err());
        assert!(l.position(1, 3758).is_ok() && r.position(1, 239).is_ok());
    }

    #[test]
    fn preflight_reports_both_encoder_mismatches_before_release() {
        for (left, right) in [(3813, 167), (3808, 165)] {
            let error = check_fixtures(&mut |_| Ok(()), |side| {
                shoulder_fixture(side, if side == Side::Left { left } else { right })
            })
            .unwrap_err()
            .to_string();
            assert!(error.contains("before torque release"));
            assert!(error.contains(&format!(
                "Left shoulder lift (ID 2): {left} ticks, {} above maximum",
                left - 3800
            )));
            assert!(error.contains(&format!(
                "Right shoulder lift (ID 8): {right} ticks, {} below minimum",
                173 - right
            )));
            assert!(error.len() <= 320);
        }
    }

    #[test]
    fn preflight_keeps_inclusive_limits_and_checks_operator_lease() {
        check_fixtures(&mut |_| Ok(()), |side| {
            shoulder_fixture(side, if side == Side::Left { 3800 } else { 173 })
        })
        .unwrap();
        assert!(shoulder_fixture(Side::Left, 3801).is_err());
        assert!(shoulder_fixture(Side::Right, 172).is_err());
        let mut seen = Vec::new();
        let mut calls = 0;
        let result = check_fixtures(
            &mut |_| {
                calls += 1;
                if calls > 1 {
                    return Err(io::Error::other("expired"));
                }
                Ok(())
            },
            |side| {
                seen.push(side);
                shoulder_fixture(side, 3800)
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "expired");
        assert_eq!(seen, [Side::Left]);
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
    fn pan_search_requires_final_goal_and_real_travel() {
        use Feedback::*;
        assert!(search_finished(Stationary, 2047, 3103, 3085, 3103).unwrap());
        assert!(search_finished(Stationary, 2047, 988, 1001, 988).unwrap());
        assert!(search_finished(Stationary, 2047, 3085, 3085, 3103).is_err());
        assert!(search_finished(Stationary, 2047, 3103, 3057, 3103).is_err());
        assert!(search_finished(Stationary, 2047, 2200, 2200, 3103).is_err());
        assert!(search_finished(CurrentLimit, 2047, 2200, 2180, 3103).is_err());
        assert!(search_finished(CurrentLimit, 2047, 3047, 3000, 3103).unwrap());
        assert_eq!(sweep_goal(2080, 2097, 3103, 0), 2147);
        assert_eq!(sweep_goal(2080, 2097, 3103, 1), 2097);
        assert_eq!(sweep_goal(2080, 2170, 3103, 0), 2180);
        assert_eq!(sweep_goal(2047, 2000, 988, 0), 1950);
    }

    #[test]
    fn recorded_left_pan_follows_python_ramp_and_settles_at_2059() {
        // Python round(3093 + (step / 30) * (2047 - 3093)).
        let goals = [
            3093, 3058, 3023, 2988, 2954, 2919, 2884, 2849, 2814, 2779, 2744, 2709, 2675, 2640,
            2605, 2570, 2535, 2500, 2465, 2431, 2396, 2361, 2326, 2291, 2256, 2221, 2186, 2152,
            2117, 2082, 2047,
        ];
        let mut ramp = ReturnRamp::new(3093, 2047);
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
        let mut stalled = ReturnRamp::new(3093, 2047);
        assert!(!stalled.observe(3093, 2, 75).unwrap());
        for _ in 0..2 {
            assert!(!stalled.observe(3093, 2, 75).unwrap());
            assert_eq!(stalled.goal(), 3058);
        }
        assert!(stalled.observe(3093, 2, 75).is_err());
        assert!(ReturnRamp::new(3093, 2047).observe(3110, 2, 75).is_err());

        let final_goal = || {
            let mut r = ReturnRamp::new(3093, 2047);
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
            let mut ramp = ReturnRamp::new(from, to);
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
    fn reverse_drift_is_neither_progress_nor_an_endpoint() {
        let mut stalled = 0;
        let mut actual = 2047;
        for after in [2042, 2037, 2032] {
            let state = check_feedback(actual, after, 3103, 2, 75, &mut stalled).unwrap();
            assert_eq!(state == Feedback::Stationary, after == 2032);
            actual = after;
        }
        assert!(search_finished(Feedback::CurrentLimit, 2047, 2097, 950, 3103).is_err());
        assert!(!covered_span(2047, 3103, 988));
    }

    #[test]
    fn returned_jaw_and_shoulder_must_fit_measured_travel() {
        let mut pose = [2047; 6];
        pose[1] = 3800;
        let mut limits = [(1, 4094, 0); 6];
        limits[1] = (53, 3800, -442);
        let mut cal = arm_fixture(Side::Left, pose, limits).unwrap();
        cal.motors[5].range_min = 2022;
        pose[1] = 3808;
        pose[5] = 2022;
        verify_travel(&cal, pose).unwrap();
        pose[5] = 2021;
        assert!(verify_travel(&cal, pose)
            .unwrap_err()
            .to_string()
            .contains("2021 ticks"));
        pose[5] = 2047;
        pose[1] = 3812;
        assert!(verify_travel(&cal, pose).is_err());
    }

    #[test]
    fn long_returns_never_skip_or_exceed_50_ticks() {
        for (from, to) in [(4094, 1), (1, 4094), (3800, 53), (173, 3921), (2047, 2100)] {
            let mut ramp = ReturnRamp::new(from, to);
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

    #[test]
    #[cfg(target_os = "linux")]
    fn recorded_left_pan_round_trips_through_feetech_bus() {
        let (mut arm, peer) = crate::drivers::motors::simulated_pan_return();
        let origin = [2047, 3800, 2047, 2047, 2047, 2047];
        let result = return_to_fixture(&mut arm, 0, origin, &mut |_| Ok(()), wait);
        arm.release().unwrap();
        drop(arm);
        let commands = peer.join().unwrap();
        result.unwrap();
        assert_eq!(commands.len(), 31);
        assert_eq!(commands.first(), Some(&3093));
        assert_eq!(commands.last(), Some(&2047));
        assert!(commands
            .windows(2)
            .all(|w| w[0] > w[1] && w[0] - w[1] <= 50));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn both_arms_sweep_recenter_and_commit_on_simulated_buses() {
        use crate::drivers::motors::simulated_follower;
        let (left, lp) = simulated_follower(Side::Left);
        let (right, rp) = simulated_follower(Side::Right);
        let mut ports = [left, right];
        let mut stages = Vec::new();
        let mut sweep = |index: usize| {
            let side = SIDES[index];
            let (cal, home) = calibrate_open_arm(
                &mut ports[index],
                side,
                true,
                true,
                &mut |v| {
                    if let Some(stage) = v["stage"].as_str() {
                        stages.push(stage.to_owned());
                    }
                    Ok(())
                },
                |report, _| checkpoint(report),
            )
            .unwrap();
            assert!(ports[index].released().unwrap());
            return_verified(home, ports[index].raw().unwrap()).unwrap();
            (cal, home)
        };
        let (left, l) = sweep(0);
        let (right, r) = sweep(1);
        let mut profile = Profile {
            arms: [left, right],
            lift: LiftCalibration::factory(),
        };
        assert_eq!(stages.len(), 20);
        for side in SIDES {
            for (i, joint) in JOINTS.iter().enumerate() {
                let label = format!("{} {joint} limit", name(side));
                assert_eq!(
                    stages.iter().filter(|s| **s == label).count(),
                    if i == 1 || i == 5 { 1 } else { 2 }
                );
            }
        }
        let root = std::env::temp_dir().join(format!(
            "sourccey-sweep-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let original = ports[0].envelope().unwrap();
        let mut shifted = l;
        shifted[0] -= 46;
        let err = super::super::homing::save_measured_ports(
            &root,
            &mut profile,
            [shifted, r],
            &mut ports,
            &mut |_| Ok(()),
        )
        .unwrap_err();
        assert!(err.to_string().contains("left arm"));
        assert!(!root.exists());
        assert_eq!(ports[0].envelope().unwrap(), original);
        super::super::homing::save_measured_ports(
            &root,
            &mut profile,
            [l, r],
            &mut ports,
            &mut |_| Ok(()),
        )
        .unwrap();
        let saved = Profile::read(&root).unwrap();
        assert_eq!(saved, profile);
        assert!(!root.join(crate::calibration::homing::PENDING).exists());
        for (port, arm) in ports.iter_mut().zip(&saved.arms) {
            assert_eq!(port.envelope().unwrap(), arm.envelope());
            assert!(port.released().unwrap());
            port.feedback(arm).unwrap();
        }
        assert_eq!(saved.arms[0].envelope()[0].1, 3093);
        assert_eq!(saved.arms[0].envelope()[5].0, 2022);
        assert_eq!(saved.arms[1].envelope()[5].1, 2072);
        drop(ports);
        lp.join().unwrap();
        rp.join().unwrap();
        std::fs::remove_file(root.join("profile.json")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn simulated_pan_sweep_checks_readback_and_releases_after_errors() {
        for (stop, missing, torque, expected) in [
            (2129, false, true, ""),
            (2047, false, true, "No encoder progress"),
            (2129, true, true, "Unconfirmed step"),
            (2129, false, false, "Unconfirmed step"),
        ] {
            let (mut arm, peer) = crate::drivers::motors::simulated_pan(stop, missing, torque);
            let result = search_limit(&mut arm, 0, 2147, &mut |_| Ok(()), wait);
            arm.release().unwrap();
            drop(arm);
            let commands = peer.join().unwrap();
            if expected.is_empty() {
                assert_eq!(result.unwrap(), 2129);
                assert_eq!(commands, [2097, 2147, 2129]);
            } else {
                assert!(result.unwrap_err().to_string().contains(expected));
                assert_eq!(commands, [2097]);
            }
        }
    }

    #[test]
    fn post_lift_settling_reuses_home_without_moving_limits() {
        let mut pose = [[2047; 6]; 2];
        pose[0][1] = 3802;
        pose[1][1] = 172;
        let mut limits = [[(1, 4094, 0); 6]; 2];
        limits[0][1] = (53, 3800, -442);
        limits[1][1] = (173, 3921, 535);
        check_fixtures(&mut |_| Ok(()), |side| {
            let i = usize::from(side == Side::Right);
            arm_fixture(side, pose[i], limits[i])
        })
        .unwrap();
        let mut capture = Capture::default();
        assert_eq!(capture.sample(pose, limits, Duration::ZERO), Ok(None));
        let arms = capture
            .sample(pose, limits, Duration::from_secs(1))
            .unwrap()
            .unwrap();
        for (i, arm) in arms.iter().enumerate() {
            let home = if i == 0 { 3800 } else { 173 };
            assert_eq!(arm.envelope()[1], limits[i][1]);
            assert_eq!(arm.hold_targets(pose[i]).unwrap()[1], home);
            assert_eq!(arm.travel_faults(pose[i])[1].unwrap().ticks, pose[i][1]);
            for delta in 1..=8 {
                let mut inside = pose[i];
                inside[1] = if i == 0 { home - delta } else { home + delta };
                let cal = arm_fixture(SIDES[i], inside, limits[i]).unwrap();
                assert_eq!(cal.envelope()[1], limits[i][1]);
                assert_eq!(cal.hold_targets(inside).unwrap(), inside);
                assert_eq!(cal.hold_targets(pose[i]).unwrap()[1], home);
            }
        }
        // Opposite samples are near the same endpoint, but raw motion
        // exceeds stability tolerance. Do not accept a normalized pose.
        let mut capture = Capture::default();
        pose[0][1] = 3792;
        assert_eq!(capture.sample(pose, limits, Duration::ZERO), Ok(None));
        pose[0][1] = 3808;
        assert_eq!(
            capture.sample(pose, limits, Duration::from_secs(1)),
            Ok(None)
        );
        pose[0][1] = 3809;
        assert!(capture
            .sample(pose, limits, Duration::from_secs(2))
            .is_err());
    }

    #[test]
    fn shoulder_and_jaw_retain_their_rest_edge() {
        let mut raw = [2047; 6];
        raw[1] = 172;
        let mut limits = [(1, 4094, 0); 6];
        limits[1] = (173, 3921, 535);
        let cal = arm_fixture(Side::Right, raw, limits).unwrap();
        assert_eq!(cal.hold_targets(raw).unwrap()[1], 173);
        raw[1] = 164;
        assert!(arm_fixture(Side::Right, raw, limits).is_err());
        assert_eq!(initial_range(Side::Right, 1, 173, 173, 3921), (173, 173));
        assert_eq!(initial_range(Side::Left, 5, 2047, 2017, 3572), (2022, 2047));
        assert_eq!(initial_range(Side::Right, 5, 2047, 533, 2077), (2047, 2072));
        assert_eq!(initial_range(Side::Right, 5, 2047, 533, 2050), (2047, 2050));
    }

    #[test]
    fn limits_require_continuous_stability() {
        let mut filter = Stable::default();
        for i in 0..230 {
            assert!(!filter.endpoint(200 + i, Duration::from_millis(i as u64 * 25)))
        }
        assert!(!filter.endpoint(440, Duration::from_secs(6)));
        assert!(!filter.endpoint(440, Duration::from_millis(8999)));
        assert!(filter.endpoint(440, Duration::from_secs(9)));
    }
    #[test]
    fn trajectory_is_bounded_and_cannot_wrap() {
        for i in 0..4096 {
            for limit in [0, 1000, 4095] {
                let n = next_step(i, limit);
                assert!(n.abs_diff(i) <= 50);
                assert!(n.abs_diff(limit) <= i.abs_diff(limit))
            }
        }
        assert!(return_verified([1000; 6], [1046; 6]).is_err());
    }
}
