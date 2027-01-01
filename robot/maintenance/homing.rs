//! Local commissioning only. No motion, torque release or automatic recovery.
use super::{checkpoint, wait, Report};
use crate::{
    calibration::{
        homing::{raw_stable, translated, Envelope},
        profile::Profile,
        ArmCalibration, LiftCalibration, Side,
    },
    drivers::motors::Arm,
};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

type Pose = [[u16; 6]; 2];
type Frames = [Envelope; 2];

trait Port {
    fn frame(&mut self) -> io::Result<Envelope>;
    fn pose(&mut self) -> io::Result<[u16; 6]>;
    fn program(
        &mut self,
        from: Envelope,
        to: Envelope,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<()>;
}
impl Port for Arm {
    fn frame(&mut self) -> io::Result<Envelope> {
        if !self.released()? {
            return Err(io::Error::other(
                "Support both arms and release torque before homing.",
            ));
        }
        self.envelope()
    }
    fn pose(&mut self) -> io::Result<[u16; 6]> {
        self.raw()
    }
    fn program(
        &mut self,
        from: Envelope,
        to: Envelope,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        self.write_home(from, to, check)
    }
}

fn verify(pose: Pose, reference: Pose, expected: &Profile) -> io::Result<()> {
    for i in 0..2 {
        if pose[i]
            .iter()
            .zip(reference[i])
            .any(|(a, b)| a.abs_diff(b) > crate::calibration::HOME_STABILITY_TICKS)
            || expected.arms[i]
                .observation(pose[i])
                .iter()
                .any(Option::is_none)
        {
            return Err(io::Error::other(
                "Home pose changed or outside verified travel. Check arm alignment.",
            ));
        }
    }
    Ok(())
}

fn commit<P: Port>(
    root: &Path,
    ports: &mut [P; 2],
    old: Frames,
    pose: Pose,
    profile: &Profile,
    report: &mut Report<'_>,
) -> io::Result<()> {
    let target = profile.arms.each_ref().map(|arm| arm.envelope());
    let predicted = std::array::from_fn(|i| translated(pose[i], old[i], target[i]));
    verify(predicted, predicted, profile)?;
    checkpoint(report)?;
    fs::create_dir_all(root)?;
    let journal = root.join(crate::calibration::homing::PENDING);
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&journal)?;
    file.write_all(&serde_json::to_vec(
        &json!({"original":old,"target":target,"pose":pose}),
    )?)?;
    file.sync_all()?;
    drop(file);
    File::open(root)?.sync_all()?;
    let mut touched = [false; 2];
    let mut rename_attempted = false;
    let result = (|| {
        for i in 0..2 {
            report(
                json!({"stage":if i==0 {"Setting left arm home"}else{"Setting right arm home"}}),
            )?;
            if ports[i].frame()? != old[i]
                || ports[i]
                    .pose()?
                    .iter()
                    .zip(pose[i])
                    .any(|(a, b)| !raw_stable(*a, b))
            {
                return Err(io::Error::other("Arm changed before homing"));
            }
            touched[i] = true;
            ports[i].program(old[i], target[i], &mut || checkpoint(report))?;
        }
        for _ in 0..2 {
            checkpoint(report)?;
            if [ports[0].frame()?, ports[1].frame()?] != target {
                return Err(io::Error::other("Home settings changed"));
            }
            verify([ports[0].pose()?, ports[1].pose()?], predicted, profile)?;
        }
        profile.save(root, &mut || {
            checkpoint(report)?;
            rename_attempted = true;
            Ok(())
        })
    })();
    if let Err(error) = result {
        // Rename or directory sync may have committed the new profile.
        // Preserve the journal and do not roll hardware back in that case.
        if rename_attempted {
            return Err(error);
        }
        // Never enable torque to recover. Do not overwrite a foreign frame.
        let mut restored = true;
        for i in (0..2).rev() {
            if !touched[i] {
                continue;
            }
            let port = &mut ports[i];
            let restore = (|| {
                let now = port.frame()?;
                for (j, &(lo, hi, n)) in now.iter().enumerate() {
                    let (a, b, c) = old[i][j];
                    let (x, y, z) = target[i][j];
                    if ((lo, hi) != (a, b) && (lo, hi) != (x, y)) || (n != c && n != z) {
                        return Err(io::Error::other("Unknown servo frame"));
                    }
                }
                port.program(now, old[i], &mut || Ok(()))?;
                if port.frame()? != old[i] {
                    return Err(io::Error::other("Rollback mismatch"));
                }
                Ok(())
            })();
            restored &= restore.is_ok();
        }
        if !restored {
            return Err(io::Error::other(format!(
                "{error}. Recovery incomplete. Check homing-pending.json before use."
            )));
        }
        fs::remove_file(&journal)?;
        return Err(error);
    }
    fs::remove_file(&journal)?;
    File::open(root)?.sync_all()
}

fn open_ports() -> io::Result<[Arm; 2]> {
    Ok([
        Arm::open_for_calibration(Side::Left)?,
        Arm::open_for_calibration(Side::Right)?,
    ])
}

// Only the raw encoder is meaningful until homing. Check a full second
// of support with torque off, independent of the previous travel limits.
fn stable_pose(
    ports: &mut [Arm; 2],
    report: &mut Report<'_>,
    sample_wait: super::motion::SweepWait,
    after_lift: bool,
) -> io::Result<Pose> {
    checkpoint(report)?;
    let mut first = [ports[0].pose()?, ports[1].pose()?];
    report(
        json!({"stage":"Checking supported home pose","detail":"Keep both arms still. Torque is off."}),
    )?;
    // The lift may stop before the hanging shoulders finish settling.
    // Restart the one-second window on movement, for up to four seconds.
    let mut steady = 0;
    for _ in 0..if after_lift { 40 } else { 10 } {
        sample_wait(report, 100)?;
        if !ports[0].released()? || !ports[1].released()? {
            return Err(io::Error::other(
                "Torque changed while checking the supported pose",
            ));
        }
        let now = [ports[0].pose()?, ports[1].pose()?];
        if now
            .iter()
            .flatten()
            .zip(first.iter().flatten())
            .any(|(a, b)| !raw_stable(*a, *b))
        {
            if !after_lift {
                break;
            }
            first = now;
            steady = 0;
            continue;
        }
        steady += 1;
        if steady == 10 {
            return Ok(if after_lift { now } else { first });
        }
    }
    Err(io::Error::other(
        "Hold the illustrated pose steady and try again.",
    ))
}

fn defaults(old: Frames, pose: Pose, lift: LiftCalibration) -> io::Result<Profile> {
    Ok(Profile {
        arms: [
            ArmCalibration::homed(Side::Left, pose[0], old[0])?,
            ArmCalibration::homed(Side::Right, pose[1], old[1])?,
        ],
        lift,
    })
}

fn prepare(root: &Path, report: &mut Report<'_>) -> io::Result<([Arm; 2], Frames, Pose, Profile)> {
    checkpoint(report)?;
    let mut ports = open_ports()?;
    let old = [ports[0].frame()?, ports[1].frame()?];
    let first = stable_pose(&mut ports, report, wait, false)?;
    let lift = super::motion::calibrate_lift(root, None, false, report)?;
    Ok((ports, old, first, defaults(old, first, lift)?))
}

pub(super) struct SupportedArms {
    frames: Frames,
    pose: Pose,
}

// No home writes before Z moves. The supported pose is only a check for
// displacement during the lift. It never supplies a homing offset.
pub(super) fn before_lift(
    ports: &mut [Arm; 2],
    report: &mut Report<'_>,
    sample_wait: super::motion::SweepWait,
) -> io::Result<SupportedArms> {
    checkpoint(report)?;
    let frames = [ports[0].frame()?, ports[1].frame()?];
    for (port, frame) in ports.iter_mut().zip(frames) {
        checkpoint(report)?;
        port.check_home_settings(frame, frame)?;
        port.check_sweep_feedback(frame)?;
    }
    let pose = stable_pose(ports, report, sample_wait, false)?;
    Ok(SupportedArms { frames, pose })
}

pub(super) fn after_lift(
    root: &Path,
    ports: &mut [Arm; 2],
    support: SupportedArms,
    lift: LiftCalibration,
    report: &mut Report<'_>,
    sample_wait: super::motion::SweepWait,
) -> io::Result<(Profile, Pose)> {
    checkpoint(report)?;
    let old = support.frames;
    if [ports[0].frame()?, ports[1].frame()?] != old {
        return Err(io::Error::other(
            "Servo settings changed during lift calibration",
        ));
    }
    let pose = stable_pose(ports, report, sample_wait, true)?;
    // Torque is off and frames are unchanged. A seam crossing is a small
    // displacement here. Never use circular distance for powered travel.
    for (&before, &after) in support.pose.iter().flatten().zip(pose.iter().flatten()) {
        let delta = before.abs_diff(after);
        if delta.min(4096 - delta) > super::motion::FIXTURE_TOLERANCE {
            return Err(io::Error::other(
                "Arm moved out of the supported pose during lift. Check support and retry.",
            ));
        }
    }
    let profile = defaults(old, pose, lift)?;
    for (i, arm) in profile.arms.iter().enumerate() {
        eprintln!(
            "Post-lift {:?} shoulder at {}, homing offset {} -> {}",
            arm.side, pose[i][1], old[i][1].2, arm.motors[1].homing_offset
        );
    }
    commit(root, ports, old, pose, &profile, report)?;
    let home = std::array::from_fn(|i| translated(pose[i], old[i], profile.arms[i].envelope()));
    Ok((profile, home))
}

pub(super) fn check_home(root: &Path, report: &mut Report<'_>) -> io::Result<()> {
    let (mut ports, old, first, profile) = prepare(root, report)?;
    let target = profile.arms.each_ref().map(|arm| arm.envelope());
    let predicted = std::array::from_fn(|i| translated(first[i], old[i], target[i]));
    verify(predicted, predicted, &profile)?;
    for i in 0..2 {
        checkpoint(report)?;
        let locks = ports[i].check_home_settings(old[i], target[i])?;
        // Exercise the readback sequence for each motor without unlocking
        // EEPROM, writing settings, or creating a calibration journal.
        for _ in 0..6 {
            checkpoint(report)?;
            let port = &mut ports[i];
            port.check_sweep_feedback(old[i])?;
            if port.check_home_settings(old[i], target[i])? != locks {
                return Err(io::Error::other(
                    "Servo settings changed during homing check",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn home(root: &Path, report: &mut Report<'_>) -> io::Result<()> {
    let (mut ports, old, first, profile) = prepare(root, report)?;
    commit(root, &mut ports, old, first, &profile, report)
}

pub(super) fn save_measured_ports(
    root: &Path,
    profile: &mut Profile,
    fixtures: Pose,
    ports: &mut [Arm; 2],
    report: &mut Report<'_>,
) -> io::Result<()> {
    let old = [ports[0].frame()?, ports[1].frame()?];
    let pose = [ports[0].pose()?, ports[1].pose()?];
    // The first arm was released throughout the second sweep. Never
    // adopt a shifted pose as a new reference for the EEPROM transaction.
    for (i, label) in ["left", "right"].iter().enumerate() {
        super::motion::return_verified(fixtures[i], pose[i])
            .map_err(|e| io::Error::other(format!("{label} arm before save: {e}")))?;
    }
    for (arm, frame) in profile.arms.iter_mut().zip(old) {
        for (m, (lo, hi, n)) in arm.motors.iter().zip(frame) {
            if m.range_min < lo || m.range_max > hi || m.homing_offset != n {
                return Err(io::Error::other(
                    "Measured travel does not match the commissioned frame",
                ));
            }
        }
        arm.center_shoulder()?;
    }
    for (i, arm) in profile.arms.iter().enumerate() {
        let predicted = translated(pose[i], old[i], arm.envelope());
        if let Some(j) = arm.observation(predicted).iter().position(Option::is_none) {
            return Err(io::Error::other(format!(
                "{:?} {} settled outside measured travel after release ({} ticks). Check support before retrying.",
                arm.side, crate::calibration::JOINTS[j], predicted[j]
            )));
        }
    }
    commit(root, ports, old, pose, profile, report)
}
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::calibration::{homing::PENDING, ArmCalibration, LiftCalibration};
    struct Mock {
        old: Envelope,
        frame: Envelope,
        raw: [u16; 6],
        fail: bool,
        offline: bool,
    }
    impl Port for Mock {
        fn frame(&mut self) -> io::Result<Envelope> {
            if self.offline && self.frame != self.old {
                return Err(io::Error::other("link lost"));
            }
            Ok(self.frame)
        }
        fn pose(&mut self) -> io::Result<[u16; 6]> {
            Ok(translated(self.raw, self.old, self.frame))
        }
        fn program(
            &mut self,
            from: Envelope,
            to: Envelope,
            check: &mut dyn FnMut() -> io::Result<()>,
        ) -> io::Result<()> {
            assert_eq!(self.frame, from);
            check()?;
            self.frame = to;
            if self.fail {
                self.fail = false;
                return Err(io::Error::other("write interrupted"));
            }
            Ok(())
        }
    }
    #[test]
    fn verifies_both_arms_or_rolls_back_and_interlocks_unconfirmed_recovery() {
        for case in [
            "pass",
            "cancel",
            "late_cancel",
            "rollback",
            "offline",
            "changed",
        ] {
            let root = std::env::temp_dir().join(format!(
                "home-{}-{}-{case}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let mut pose = [[2047; 6]; 2];
            pose[0][1] = 3813;
            pose[1][1] = 172;
            let mut old = [[(1, 4094, 0); 6]; 2];
            old[0][1] = (53, 3800, -456);
            old[1][1] = (173, 3921, 541);
            let profile = Profile {
                arms: [
                    ArmCalibration::homed(Side::Left, pose[0], old[0]).unwrap(),
                    ArmCalibration::homed(Side::Right, pose[1], old[1]).unwrap(),
                ],
                lift: LiftCalibration::factory(),
            };
            let mut ports = std::array::from_fn(|i| Mock {
                old: old[i],
                frame: old[i],
                raw: pose[i],
                fail: i == 1 && matches!(case, "rollback" | "offline"),
                offline: i == 1 && case == "offline",
            });
            if case == "changed" {
                ports[1].raw[0] += 20;
            }
            let result = commit(&root, &mut ports, old, pose, &profile, &mut |v| {
                if (case == "cancel" && v["stage"] == "Setting right arm home")
                    || (case == "late_cancel"
                        && root.read_dir().is_ok_and(|mut files| {
                            files.any(|e| {
                                e.unwrap()
                                    .path()
                                    .extension()
                                    .is_some_and(|ext| ext == "tmp")
                            })
                        }))
                {
                    Err(io::Error::other("cancelled"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(result.is_ok(), case == "pass", "{case} {result:?}");
            if case == "pass" {
                assert_eq!(Profile::read(&root).unwrap(), profile);
                fs::remove_file(root.join("profile.json")).unwrap();
            } else {
                assert!(!root.join("profile.json").exists());
                if case != "offline" {
                    assert_eq!(ports.map(|p| p.frame), old);
                }
            }
            assert_eq!(root.join(PENDING).exists(), case == "offline");
            if case == "offline" {
                fs::remove_file(root.join(PENDING)).unwrap();
            }
            fs::remove_dir(root).unwrap();
        }
    }
}
