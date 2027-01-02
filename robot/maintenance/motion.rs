//! Kiosk calibration and QA orchestration. The hardware owner runs each
//! sweep and return under one supervised torque lease.
mod feedback;
mod paired;
use paired::{Pair, Watch};
mod return_ramp;
mod sweep;
use super::{checkpoint, wait, Report};
use crate::{
    calibration::{
        profile::Profile, shoulder_rest, ArmCalibration, LiftCalibration, Side,
        HOME_STABILITY_TICKS, JOINTS,
    },
    drivers::motors::{Arm, Base, LiftSensor},
};
use return_ramp::return_to_fixture;
pub(super) use return_ramp::return_verified;
pub(super) const FIXTURE_TOLERANCE: u16 = 45;
use serde_json::json;
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};
use sweep::search_limit;

fn joint_step(joint: usize) -> u16 {
    if joint == 1 {
        100
    } else {
        50
    }
}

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
    pair: Option<&Pair>,
    report: &mut Report<'_>,
    run: impl FnOnce(&mut Arm, &mut Report<'_>) -> io::Result<T>,
) -> io::Result<T> {
    checkpoint(report)?;
    arm.enable_checked(profile, &mut || checkpoint(report))
        .inspect_err(|_| {
            if let Some(pair) = pair {
                pair.stop();
            }
        })?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(arm, report)))
        .unwrap_or_else(|_| Err(io::Error::other("Powered calibration worker panicked")));
    if let (Some(pair), Err(error)) = (pair, &result) {
        pair.stop();
        eprintln!("Stopping both arm sweeps before torque release: {error}");
    }
    // Neither cancellation nor a failed sample may skip cleanup.
    let hold = arm.hold();
    if let (Some(pair), Err(_)) = (pair, &hold) {
        pair.stop();
    }
    let release = arm.release();
    if let Err(err) = release {
        if let Some(pair) = pair {
            pair.stop();
        }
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

pub(super) type SweepWait = fn(&mut Report<'_>, u64) -> io::Result<()>;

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

// Python places the shoulder part way through its travel while measuring
// the elbow, wrist and jaw. Apply the same physical displacement after
// right-shoulder recentering, in the currently commissioned coordinates.
fn shoulder_working_pose(side: Side, home: u16, lo: u16, hi: u16) -> io::Result<u16> {
    let working = match side {
        Side::Left => home.checked_sub(3800 - 2304),
        Side::Right => home.checked_add(1792 - 296),
    };
    working.filter(|v| (lo..=hi).contains(v)).ok_or_else(|| {
        io::Error::other("Measured shoulder travel does not include the supported working pose")
    })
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
    report: &mut Report<'_>,
) -> io::Result<(ArmCalibration, [u16; 6])> {
    report(json!({"stage":format!("Checking {} fixture", name(side))}))?;
    let mut arm = Arm::open_for_calibration(side)?;
    calibrate_open_arm(&mut arm, side, full, None, report, wait, None)
}

fn calibrate_open_arm(
    arm: &mut Arm,
    side: Side,
    full: bool,
    homed_frame: Option<(crate::calibration::homing::Envelope, [u16; 6])>,
    report: &mut Report<'_>,
    sample_wait: SweepWait,
    pair: Option<&Pair>,
) -> io::Result<(ArmCalibration, [u16; 6])> {
    let label = name(side);
    let envelope = arm.envelope()?;
    checkpoint(report)?;
    // A staggered worker can start much later than homing. Recheck
    // its frame and supported pose before any powered command.
    if let Some((expected, _)) = homed_frame {
        if envelope != expected || !arm.released()? {
            return Err(io::Error::other(format!(
                "{label} servo settings changed before arm sweep"
            )));
        }
    }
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
    if let Some((_, home)) = homed_frame {
        return_verified(home, start).map_err(|_| {
            io::Error::other(format!(
                "{label} arm moved out of the supported pose before the sweep"
            ))
        })?;
    }
    let mut cal = arm_fixture(side, start, envelope)?;
    let start = cal.hold_targets(start)?;
    let original = cal.clone();
    if full {
        let sweep = |a: &mut Arm, r: &mut Report<'_>| {
            let mut working = start;
            for index in 0..cal.motors.len() {
                if let Some(pair) = pair {
                    pair.enter(side, index, a, working, r)?;
                }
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
                    if home == end {
                        continue;
                    }
                    r(
                        json!({"stage":format!("{label} {} limit",JOINTS[index]),"detail":if positive{"Increasing"}else{"Decreasing"}}),
                    )?;
                    let context = |phase: &str, err: io::Error| {
                        io::Error::other(format!("{label} {} {phase}: {err}", JOINTS[index]))
                    };
                    let watch = pair.map(|pair| Watch {
                        pair,
                        side,
                        working,
                    });
                    let measured =
                        search_limit(a, index, end, r, sample_wait, watch).map_err(|e| {
                            context(if positive { "increasing" } else { "decreasing" }, e)
                        })?;
                    // A measured limit must lie on the surveyed side of home.
                    if (positive && measured <= home) || (!positive && measured >= home) {
                        return Err(context(
                            "limit",
                            io::Error::other("No travel from home in the search direction"),
                        ));
                    }
                    if positive {
                        hi = measured.min(end)
                    } else {
                        lo = measured.max(end)
                    }
                    if index == 1 {
                        working[1] = shoulder_working_pose(side, home, lo, hi)?;
                    }
                    let pose = return_to_fixture(a, index, working, r, sample_wait, watch)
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
                if let Some(pair) = pair {
                    pair.finish(side, index);
                }
            }
            // Bring the shoulder back to its supported starting point before
            // torque release. No mid-sweep pose is ever saved as home.
            let final_phase = cal.motors.len();
            if let Some(pair) = pair {
                pair.enter(side, final_phase, a, working, r)?;
            }
            let watch = pair.map(|pair| Watch {
                pair,
                side,
                working,
            });
            return_to_fixture(a, 1, start, r, sample_wait, watch).map_err(|e| {
                io::Error::other(format!("{label} shoulder_lift final return: {e}"))
            })?;
            return_verified(start, a.raw()?)
        };
        checkpoint(report)?;
        if homed_frame.is_some() {
            arm.with_sweep_acceleration(|a| powered(a, &original, pair, report, sweep))?;
        } else {
            powered(arm, &original, pair, report, sweep)?;
        }
    }
    let released = arm.raw()?;
    return_verified(start, released)?;
    verify_travel(&original, released)?;
    // Only homeFull translates the measured frame after torque-off.
    let observed = if homed_frame.is_some() {
        original.hold_targets(released)?
    } else {
        released
    };
    verify_travel(&cal, observed)?;
    if let Some(pair) = pair {
        pair.finish(side, cal.motors.len());
    }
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
                .all(|(a, b)| crate::calibration::homing::raw_stable(*a, *b));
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

pub(super) fn home_full(
    root: &Path,
    chip: Option<i32>,
    report: &mut Report<'_>,
    staggered_arms: bool,
) -> io::Result<()> {
    let mut ports = [
        Arm::open_for_calibration(Side::Left)?,
        Arm::open_for_calibration(Side::Right)?,
    ];
    home_full_ports(root, &mut ports, report, wait, staggered_arms, |r| {
        calibrate_lift(root, chip, true, r)
    })
}

// Python Sourccey.auto_calibrate measures Z before deriving either arm's
// offsets. Keep both ports exclusively owned through the two transactions.
fn home_full_ports(
    root: &Path,
    ports: &mut [Arm; 2],
    report: &mut Report<'_>,
    sample_wait: SweepWait,
    staggered_arms: bool,
    measure_lift: impl FnOnce(&mut Report<'_>) -> io::Result<LiftCalibration>,
) -> io::Result<()> {
    use super::homing;
    let support = homing::before_lift(ports, report, sample_wait)?;
    checkpoint(report)?;
    let lift = measure_lift(report)?;
    let (mut profile, home) = homing::after_lift(root, ports, support, lift, report, sample_wait)?;
    // The original bounds may exclude the unhomed pose. Only use the
    // powered fixture checks once both new frames have been verified.
    check_fixtures(report, |side| {
        let i = usize::from(side == Side::Right);
        let limits = ports[i].envelope()?;
        if limits != profile.arms[i].envelope() || !ports[i].released()? {
            return Err(io::Error::other("Servo settings changed after homing"));
        }
        arm_fixture(side, ports[i].raw()?, limits)
    })?;
    let sweep = |side, arm: &mut Arm, pair: Option<&Pair>, r: &mut Report<'_>| {
        let i = usize::from(side == Side::Right);
        if let (Side::Right, Some(pair)) = (side, pair) {
            pair.await_pan(r, sample_wait)?;
        }
        r(json!({"stage":format!("Checking {} fixture", name(side))}))?;
        calibrate_open_arm(
            arm,
            side,
            true,
            Some((profile.arms[i].envelope(), home[i])),
            r,
            sample_wait,
            pair,
        )
    };
    let [(left, l), (right, r)] = if staggered_arms {
        paired::run(ports, report, |side, arm, pair, r| {
            sweep(side, arm, Some(pair), r)
        })?
    } else {
        [
            sweep(Side::Left, &mut ports[0], None, report)?,
            sweep(Side::Right, &mut ports[1], None, report)?,
        ]
    };
    profile.arms = [left, right];
    let fixtures = [l, r];
    checkpoint(report)?;
    report(json!({"stage":"Committing verified calibration"}))?;
    homing::save_measured_ports(root, &mut profile, fixtures, ports, report)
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
        "full" => &[true],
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
        let (left, l) = calibrate_arm(Side::Left, full, report)?;
        let (right, r) = calibrate_arm(Side::Right, full, report)?;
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
    let profile = result.ok_or_else(|| io::Error::other("No calibration"))?;
    let (l, r) = reference.ok_or_else(|| io::Error::other("Missing arm fixtures"))?;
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
fn outputs(chip: Option<i32>) -> io::Result<Base> {
    Base::open(
        chip.ok_or_else(|| io::Error::other("RP1 GPIO chip must be configured"))?,
        false,
    )
}
const QA_TARGET_TOLERANCE: f64 = 0.9;
const PAN_SHORTFALL_TICKS: u16 = 22;
const PAN_MIN_PROGRESS: i32 = 7;

// The outbound and return windows overlap on a short pan jog. Require
// independent evidence of motion on each leg, even for a precise arrival.
fn pan_progress(from: u16, goal: u16, actual: u16) -> bool {
    let direction = (i32::from(goal) - i32::from(from)).signum();
    (i32::from(actual) - i32::from(from)) * direction >= PAN_MIN_PROGRESS
}

// Only allow a shortfall after the full wait. Never extend the overshoot
// allowance or pass on one transient encoder sample.
fn pan_settled_short(from: u16, goal: u16, samples: &[u16]) -> bool {
    let [.., a, b, c] = samples else { return false };
    let tail = [*a, *b, *c];
    tail.iter().max().unwrap() - tail.iter().min().unwrap() <= 2
        && tail.into_iter().all(|p| {
            pan_progress(from, goal, p)
                && (from.min(goal)..=from.max(goal)).contains(&p)
                && p.abs_diff(goal) <= PAN_SHORTFALL_TICKS
        })
}

fn arms(profile: &Profile, report: &mut Report<'_>) -> io::Result<()> {
    for (side, cal) in SIDES.into_iter().zip(&profile.arms) {
        let mut arm = Arm::open_for_calibration(side)?;
        // Buffer at most two moves per joint. Flush after powered() has
        // attempted hold and release, including on timeout or cancellation.
        let mut trace = Vec::with_capacity(12);
        let result = powered(&mut arm, cal, None, report, |a, r| {
            for (i, joint) in JOINTS.iter().enumerate() {
                r(json!({"stage":format!("{} arm · {joint}",name(side))}))?;
                let (raw, values) = a.feedback_with_ticks(cal)?;
                let start = values[i];
                let mut from = raw[i];
                let target = start
                    + if start > if i == 5 { 50. } else { 0. } {
                        -2.8
                    } else {
                        2.8
                    };
                for (phase, dest) in [("outbound", target), ("return", start)] {
                    checkpoint(r)?;
                    let goal = cal.ticks(i, dest)?;
                    let began = Instant::now();
                    let mut ticks = Vec::with_capacity(24);
                    let mut last = None;
                    let mut settled_short = false;
                    let leg = (|| -> io::Result<()> {
                        let mut goals = [None; 6];
                        goals[i] = Some(dest);
                        a.command(cal, goals)?;
                        for _ in 0..24 {
                            wait(r, 50)?;
                            let (raw, positions) = a.feedback_with_ticks(cal)?;
                            ticks.push(raw[i]);
                            let p = positions[i];
                            last = Some(p);
                            if (p - start).abs() > 6. {
                                return Err(io::Error::other("Unexpected joint travel"));
                            }
                            if (dest - p).abs() <= QA_TARGET_TOLERANCE
                                && (i != 0 || pan_progress(from, goal, raw[i]))
                            {
                                return Ok(());
                            }
                        }
                        if i == 0 && pan_settled_short(from, goal, &ticks) {
                            settled_short = true;
                            return Ok(());
                        }
                        Err(io::Error::other(format!(
                            "{} {} missed {phase} target",
                            name(side),
                            joint.replace('_', " ")
                        )))
                    })();
                    let status = leg
                        .as_ref()
                        .err()
                        .map_or_else(|| "passed".to_owned(), ToString::to_string);
                    let error = last.map_or_else(
                        || "unavailable".to_owned(),
                        |v| format!("{:.2}", (v - dest).abs()),
                    );
                    let policy = if i == 0 {
                        format!(" | min_progress={PAN_MIN_PROGRESS} shortfall_limit={PAN_SHORTFALL_TICKS} ticks settled_short={settled_short}")
                    } else {
                        String::new()
                    };
                    trace.push(format!(
                        "{} {joint} id={} {phase} {status} {}ms | ticks from={from} goal={goal} samples={ticks:?} | normalized target={dest:.2} error={error} tolerance={QA_TARGET_TOLERANCE:.2}{policy}",
                        name(side), side.first() + i as u8, began.elapsed().as_millis()
                    ));
                    leg?;
                    from = ticks.last().copied().unwrap_or(from);
                }
            }
            Ok(())
        });
        for line in trace {
            eprintln!("Maintenance qa {line}");
        }
        result?;
    }
    Ok(())
}
fn lift(profile: &Profile, chip: Option<i32>, report: &mut Report<'_>) -> io::Result<()> {
    let mut sensor = LiftSensor::open()?;
    let mut base = outputs(chip)?;
    let sign = if sensor.read_qa(&profile.lift)? > 0. {
        -1.
    } else {
        1.
    };
    for dir in [sign, -sign] {
        report(json!({"stage":if dir>0.{"Lift up"}else{"Lift down"}}))?;
        let before = sensor.read_qa(&profile.lift)?;
        let target = (before + dir * 7.).clamp(-100., 100.);
        let mut last = before;
        let jog = (|| -> io::Result<()> {
            for _ in 0..15 {
                checkpoint(report)?;
                let cur = sensor.read_qa(&profile.lift)?;
                last = cur;
                if !(-0.5..=15.).contains(&((cur - before) * dir)) {
                    return Err(io::Error::other("Lift travel outside envelope"));
                }
                base.lift(cur, target)?;
                wait(report, 20)?;
            }
            Ok(())
        })();
        // Stop immediately on a rejected sample or lease loss, too.
        base.stop_lift()?;
        eprintln!(
            "Maintenance qa lift normalized start={before:.2} target={target:.2} last={last:.2}"
        );
        jog?;
        wait(report, 150)?;
        let settled = sensor.read_qa(&profile.lift)?;
        eprintln!("Maintenance qa lift settled={settled:.2}");
        if !(0.5..=15.).contains(&((settled - before) * dir)) {
            return Err(io::Error::other("Lift feedback mismatch"));
        }
    }
    Ok(())
}
// Advanced calibration already measured the stops. Reconstructing factory
// ranges here can reject a valid elbow or overwrite a measured profile.
fn qa_pose(cal: &ArmCalibration, first: [u16; 6], second: [u16; 6]) -> io::Result<()> {
    verify_travel(cal, cal.resting_pose(first))?;
    verify_travel(cal, cal.resting_pose(second))?;
    if first
        .into_iter()
        .zip(second)
        .any(|(a, b)| a.abs_diff(b) > HOME_STABILITY_TICKS)
    {
        return Err(io::Error::other("Support both arms and retry QA"));
    }
    Ok(())
}

fn qa_calibration(root: &Path, chip: Option<i32>, report: &mut Report<'_>) -> io::Result<()> {
    let profile = match Profile::read(root) {
        Ok(profile) => profile,
        // Preserve the full factory sequence for uncommissioned robots only.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return calibrate(root, chip, "qa", report)
        }
        Err(e) => return Err(io::Error::other(format!("Check saved calibration: {e}"))),
    };
    report(json!({"stage":"Checking saved calibration"}))?;
    LiftSensor::open()?.read_qa(&profile.lift)?;
    for (side, cal) in SIDES.into_iter().zip(&profile.arms) {
        checkpoint(report)?;
        let mut arm = Arm::open_for_calibration(side)?;
        // Check offsets, range containment, operating mode, protection
        // settings, torque off and feedback before the separate jog test.
        arm.check_sweep_feedback(cal.envelope())?;
        let first = arm.raw()?;
        wait(report, 70)?;
        let second = arm.raw()?;
        eprintln!(
            "Maintenance qa {} pose ticks first={first:?} second={second:?}",
            name(side)
        );
        qa_pose(cal, first, second)
            .map_err(|e| io::Error::other(format!("{} arm: {e}", name(side))))?;
    }
    checkpoint(report)
}

// Wheel directions as observed on the QA stand. Correct the longitudinal
// pair here only, without remapping manual steering or Studio commands.
const QA_WHEEL_STEPS: [(&str, f64, f64, f64); 6] = [
    ("Forward", -0.8, 0., 0.),
    ("Backward", 0.8, 0., 0.),
    ("Left", 0., 0.8, 0.),
    ("Right", 0., -0.8, 0.),
    ("Rotate left", 0., 0., 0.8),
    ("Rotate right", 0., 0., -0.8),
];

pub fn qa(
    section: &str,
    root: &Path,
    chip: Option<i32>,
    report: &mut Report<'_>,
) -> io::Result<()> {
    match section {
        "calibration" => qa_calibration(root, chip, report),
        "arms" => arms(&Profile::read(root)?, report),
        "lift" => lift(&Profile::read(root)?, chip, report),
        "wheels" => {
            let mut base = outputs(chip)?;
            for (label, x, y, t) in QA_WHEEL_STEPS {
                report(
                    json!({"stage":label,"detail":"Watch wheel rotation. No encoder feedback."}),
                )?;
                // The 180 ms pulse is shorter than the 350 ms status poll.
                // Announce it during the stopped interval, before driving.
                wait(report, 450)?;
                for _ in 0..9 {
                    checkpoint(report)?;
                    base.drive(x, y, t)?;
                    wait(report, 20)?;
                }
                base.stop()?;
                wait(report, 200)?;
            }
            Ok(())
        }
        _ => Err(io::Error::other("Unknown motion test")),
    }
}

#[cfg(test)]
mod tests;
