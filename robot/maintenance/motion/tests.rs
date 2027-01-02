use super::*;
#[cfg(target_os = "linux")]
use crate::drivers::motors::{simulated_follower, FollowerScenario};
#[test]
fn qa_labels_match_wheel_polarity_in_front_then_rear_order() {
    let commands = QA_WHEEL_STEPS.map(|(label, x, y, theta)| {
        (
            label,
            crate::drivers::motors::wheels(x, y, theta, crate::drivers::motors::INVERT_FORWARD)
                .unwrap(),
        )
    });
    assert_eq!(
        commands,
        [
            ("Forward", [-0.8, 0.8, -0.8, 0.8]),
            ("Backward", [0.8, -0.8, 0.8, -0.8]),
            ("Left", [-0.8, -0.8, 0.8, 0.8]),
            ("Right", [0.8, 0.8, -0.8, -0.8]),
            ("Rotate left", [0.8; 4]),
            ("Rotate right", [-0.8; 4]),
        ]
    );
}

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
fn qa_replays_rc58_right_pan_return_and_mirrored_left() {
    let samples = [
        2021, 2021, 2022, 2023, 2025, 2027, 2027, 2027, 2029, 2029, 2029, 2029, 2029, 2031, 2031,
        2031, 2031, 2031, 2031, 2031, 2031, 2031, 2031, 2031,
    ];
    assert!(pan_progress(2042, 2013, 2022));
    assert!(pan_settled_short(2022, 2042, &samples));
    assert!(pan_settled_short(2074, 2054, &samples.map(|p| 4096 - p)));
}

#[test]
fn qa_pan_requires_real_motion_on_both_legs_and_bounded_settling() {
    assert!(pan_settled_short(2000, 2029, &[2007; 24]));
    assert!(!pan_settled_short(2000, 2030, &[2007; 24]));
    assert!(!pan_settled_short(2000, 2028, &[2006; 24]));
    assert!(!pan_settled_short(2022, 2042, &[2022; 24]));
    assert!(!pan_settled_short(2022, 2042, &[2013; 24]));
    assert!(!pan_settled_short(2022, 2042, &[2031, 2031, 2025]));
    assert!(!pan_settled_short(2022, 2042, &[2054; 24]));
    assert!(!pan_progress(2007, 2000, 2007));
    assert!(pan_progress(2007, 2000, 2000));
}

#[test]
fn qa_accepts_rc53_measured_elbows_but_rejects_drift_and_outside_samples() {
    for (side, rest, lo, hi, offset, elbow) in [
        (Side::Left, 3800, 692, 3475, 2040, 2036),
        (Side::Right, 173, 603, 3308, -390, 2045),
    ] {
        let mut cal = shoulder_fixture(side, rest).unwrap();
        cal.motors[2].range_min = lo;
        cal.motors[2].range_max = hi;
        cal.motors[2].homing_offset = offset;
        let mut pose = [2047; 6];
        pose[1] = rest;
        pose[2] = elbow;
        assert!(arm_fixture(side, pose, cal.envelope())
            .unwrap_err()
            .to_string()
            .contains("insufficient programmed travel"));
        qa_pose(&cal, pose, pose).unwrap();
        let mut moved = pose;
        moved[2] += HOME_STABILITY_TICKS + 1;
        assert!(qa_pose(&cal, pose, moved).is_err());
        moved[2] = hi + 1;
        assert!(qa_pose(&cal, moved, moved).is_err());
    }
}

#[test]
fn rc62_right_shoulder_starts_and_passes_saved_pose_qa_without_changing_limits() {
    let cal = shoulder_fixture(Side::Right, 173).unwrap();
    let mut first = [2047; 6];
    first[1] = 147;
    let mut fresh = first;
    fresh[1] = 146;
    for raw in [first, fresh] {
        let normalized = cal.resting_pose(raw);
        assert!(cal.observation(normalized).iter().all(Option::is_some));
        assert_eq!(cal.hold_targets(normalized).unwrap()[1], 173);
        assert_eq!(cal.travel_faults(raw)[1].unwrap().ticks, raw[1]);
    }
    qa_pose(&cal, first, fresh).unwrap();
    cal.verify_hold_pose(first, fresh).unwrap();
    assert_eq!(cal.ticks(1, -100.).unwrap(), 173);
    assert_eq!(cal.envelope()[1], (173, 3921, 541));
}

#[test]
fn qa_accepts_rc56_hanging_shoulders_without_masking_drift() {
    for (side, home, observed, edge, outside) in [
        (Side::Right, 173, 163, 73, 72),
        (Side::Left, 3800, 3810, 3900, 3901),
    ] {
        let cal = shoulder_fixture(side, home).unwrap();
        let mut raw = [2047; 6];
        raw[1] = observed;
        qa_pose(&cal, raw, raw).unwrap();
        let mut settled = raw;
        settled[1] = edge;
        qa_pose(&cal, settled, settled).unwrap();
        assert!(qa_pose(&cal, raw, settled).is_err());
        settled[1] = outside;
        assert!(qa_pose(&cal, settled, settled).is_err());
    }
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
#[cfg(target_os = "linux")]
fn recorded_rc47_pan_and_partial_last_step_return_without_pushing_past_stop() {
    for (start, stop, last_goal) in [(2058, 1048, 988), (2047, 1048, 997), (2058, 987, 988)] {
        let (mut arm, peer) = crate::drivers::motors::pan_bus(start, stop, false, true);
        let origin = [2047, 3800, 2047, 2047, 2047, 2047];
        let sample: SweepWait = |r, _| checkpoint(r);
        let result = search_limit(&mut arm, 0, 988, &mut |_| Ok(()), sample, None);
        assert_eq!(result.unwrap(), stop);
        let pose = return_to_fixture(&mut arm, 0, origin, &mut |_| Ok(()), sample, None).unwrap();
        assert_eq!(pose, origin);
        arm.release().unwrap();
        drop(arm);
        let commands = peer.join().unwrap();
        assert_eq!(commands.iter().min(), Some(&last_goal));
        assert!(commands.iter().all(|v| (988..=3103).contains(v)));
        assert_eq!(commands.last(), Some(&2047));
    }
}

#[test]
#[cfg(target_os = "linux")]
fn recorded_left_pan_round_trips_through_feetech_bus() {
    let (mut arm, peer) = crate::drivers::motors::simulated_pan_return();
    let origin = [2047, 3800, 2047, 2047, 2047, 2047];
    let result = return_to_fixture(&mut arm, 0, origin, &mut |_| Ok(()), wait, None);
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
    check_follower_limits(FollowerScenario::Quiet);
}

#[test]
#[cfg(target_os = "linux")]
fn both_arms_sweep_matches_python_on_current_trips() {
    check_follower_limits(FollowerScenario::CurrentTrip);
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "real-time shoulder timing on a simulated Feetech bus"]
fn timed_rc48_shoulder_climb_and_return() {
    let (mut arm, peer) = simulated_follower(Side::Left, FollowerScenario::Rc48);
    let envelope = arm.envelope().unwrap();
    arm.release().unwrap();
    let raw = arm.raw().unwrap();
    let cal = arm_fixture(Side::Left, raw, envelope).unwrap();
    let mut working = cal.hold_targets(raw).unwrap();
    working[1] = 2304;
    arm.enable(&cal).unwrap();
    let stop = search_limit(&mut arm, 1, 53, &mut |_| Ok(()), wait, None).unwrap();
    assert_eq!(stop, 43);
    let returned = return_to_fixture(&mut arm, 1, working, &mut |_| Ok(()), wait, None).unwrap();
    assert_eq!(returned, working);
    arm.release().unwrap();
    drop(arm);
    peer.join().unwrap();
}

#[test]
#[cfg(target_os = "linux")]
fn recorded_rc48_shoulder_overshoot_returns_and_saves_both_arms() {
    check_follower_limits(FollowerScenario::Rc48);
}

#[cfg(target_os = "linux")]
mod advanced {
    use super::*;
    use crate::drivers::motors::{simulated_lift_arm, LiftTrace};
    use std::{
        cell::Cell,
        fs,
        sync::{atomic::Ordering::SeqCst, Arc},
    };

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Case {
        SettledAfterLift,
        Rc51Crossing,
        Rc52Return,
        Rc52Paired,
        Rc52Cancel,
        Rc52LeftFault,
        Rc52RightFault,
        Rc52Timed,
        Rc53WideCoast,
        RetryOutsidePriorFrame,
        LiftFault,
        CancelAfterLift,
        UnstableAfterLift,
        LostSupport,
        ChangedRightFrame,
        ChangedRightPose,
        LateReleaseDrift,
        GradualSettling,
    }

    fn replay(case: Case) {
        use Case::*;
        let root = std::env::temp_dir().join(format!(
            "sourccey-advanced-{}-{case:?}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let left = Arc::new(LiftTrace::default());
        let right = Arc::new(LiftTrace::default());
        left.pan_fault.store(case == Rc52LeftFault, SeqCst);
        right.pan_fault.store(case == Rc52RightFault, SeqCst);
        right.wide_coast.store(case == Rc53WideCoast, SeqCst);
        let paired = matches!(
            case,
            Rc52Paired | Rc52Cancel | Rc52LeftFault | Rc52RightFault | Rc52Timed | Rc53WideCoast
        );
        let (scenario, before, homed) = if paired || case == Rc52Return {
            (FollowerScenario::Rc52, [-467, 583], [-466, 562])
        } else if case == Rc51Crossing {
            (FollowerScenario::Rc51, [-465, 536], [-465, 535])
        } else {
            (FollowerScenario::Rc49, [-509, 535], [-487, 513])
        };
        let (a, lp) = simulated_lift_arm(Side::Left, left.clone(), scenario);
        let (b, rp) = simulated_lift_arm(Side::Right, right.clone(), scenario);
        let mut ports = [a, b];
        let frames = [ports[0].envelope().unwrap(), ports[1].envelope().unwrap()];
        assert_eq!(frames[0][1], (53, 3800, before[0]));
        assert_eq!(frames[1][1], (173, 3921, before[1]));
        let mut stale_pose = ports[0].raw().unwrap();
        assert_eq!(stale_pose[1], 3800);
        stale_pose[1] = 3822;
        // Reproduce the old failure and prove that normal arming stays strict.
        assert!(arm_fixture(Side::Left, stale_pose, frames[0])
            .unwrap_err()
            .to_string()
            .contains("22 above maximum"));
        if case == RetryOutsidePriorFrame {
            left.shoulder.store(3822, SeqCst);
        }

        let old_lift = LiftCalibration::from_stops(719, 237).unwrap();
        let old = Profile {
            arms: std::array::from_fn(|i| {
                let mut pose = ports[i].raw().unwrap();
                pose[1] = if i == 0 { 3800 } else { 173 };
                arm_fixture(SIDES[i], pose, frames[i]).unwrap()
            }),
            lift: old_lift,
        };
        old.save(&root, &mut || Ok(())).unwrap();
        let original = fs::read(root.join("profile.json")).unwrap();
        let measured = LiftCalibration::from_stops(720, 236).unwrap();
        let lifted = Cell::new(false);
        let mut settling_samples = 0;
        let mut stages = Vec::new();
        let writes = || left.writes.load(SeqCst) + right.writes.load(SeqCst);
        let result = home_full_ports(
            &root,
            &mut ports,
            &mut |event| {
                if lifted.get() && case == CancelAfterLift && event.is_null() {
                    return Err(io::Error::other("lease cancelled"));
                }
                if event.is_null()
                    && lifted.get()
                    && stages
                        .last()
                        .is_some_and(|s| s == "Checking supported home pose")
                {
                    settling_samples += 1;
                    match case {
                        UnstableAfterLift => left.shoulder.store(
                            if settling_samples % 2 == 1 {
                                3840
                            } else {
                                3822
                            },
                            SeqCst,
                        ),
                        GradualSettling => left.shoulder.store(
                            match settling_samples {
                                1 => 3810,
                                2 => 3821,
                                _ => 3822,
                            },
                            SeqCst,
                        ),
                        _ => (),
                    }
                }
                if let Some(stage) = event["stage"].as_str() {
                    stages.push(stage.to_owned());
                    if stage == "right shoulder_pan limit" && case == Rc52Cancel {
                        return Err(io::Error::other("operator stopped paired sweep"));
                    }
                    if stage == "Checking right fixture" && case == ChangedRightPose {
                        right.shoulder.store(273, SeqCst);
                    }
                    if stage == "Committing verified calibration" && case == LateReleaseDrift {
                        left.shoulder.store(3810, SeqCst);
                    }
                    if stage == "Checking right fixture" && case == ChangedRightFrame {
                        right.change_frame.store(true, SeqCst);
                    }
                    if stage == "Checking left fixture" {
                        let interim = Profile::read(&root)?;
                        assert_eq!(interim.lift, measured);
                        assert_eq!(interim.arms[0].envelope()[1], (53, 3800, homed[0]));
                        assert_eq!(interim.arms[1].envelope()[1], (173, 3921, homed[1]));
                    }
                }
                Ok(())
            },
            if case == Rc52Timed {
                wait
            } else {
                |r, _| checkpoint(r)
            },
            paired,
            |r| {
                assert!(!lifted.replace(true));
                assert_eq!(writes(), 0);
                assert_eq!(fs::read(root.join("profile.json"))?, original);
                if case == LiftFault {
                    return Err(io::Error::other("lift stopped"));
                }
                r(json!({"stage":"Lift complete"}))?;
                left.shoulder.store(
                    match case {
                        LostSupport => 3550,
                        GradualSettling | Rc51Crossing => 3800,
                        Rc52Paired | Rc52Timed | Rc52Cancel | Rc52Return | Rc52LeftFault
                        | Rc52RightFault | Rc53WideCoast => 3801,
                        _ => 3822,
                    },
                    SeqCst,
                );
                right.shoulder.store(
                    if scenario == FollowerScenario::Rc52 {
                        152
                    } else if case == Rc51Crossing {
                        172
                    } else {
                        151
                    },
                    SeqCst,
                );
                Ok(measured.clone())
            },
        );
        assert!(lifted.get());
        let saved = Profile::read(&root).unwrap();
        if matches!(
            case,
            SettledAfterLift
                | Rc51Crossing
                | RetryOutsidePriorFrame
                | GradualSettling
                | Rc52Return
                | Rc52Paired
                | Rc52Timed
                | Rc53WideCoast
        ) {
            result.unwrap();
            let index = |key: &str| stages.iter().position(|s| s == key).unwrap();
            assert!(index("Lift complete") < index("Setting left arm home"));
            assert!(index("Setting right arm home") < index("left shoulder_pan limit"));
            assert_eq!(stages.iter().filter(|s| s.ends_with(" limit")).count(), 20);
            assert!(index("left shoulder_lift limit") < index("Checking right fixture"));
            if paired {
                for joint in JOINTS {
                    let left = format!("left {joint} limit");
                    let right = format!("right {joint} limit");
                    assert!(
                        stages.iter().rposition(|stage| stage == &left).unwrap() < index(&right)
                    );
                }
                if case == Rc52Timed {
                    let offset = right
                        .first_pan
                        .get()
                        .unwrap()
                        .duration_since(*left.first_lift.get().unwrap());
                    eprintln!(
                        "First right pan command followed first left lift command by {offset:?}"
                    );
                    assert!((Duration::from_secs(3)..=Duration::from_secs(6)).contains(&offset));
                    assert!(index("right shoulder_pan limit") < index("left elbow_flex limit"));
                }
            } else {
                assert!(index("left gripper limit") < index("Checking right fixture"));
            }
            assert_eq!(saved.lift, measured);
            assert_eq!(saved.arms[0].envelope()[1], (53, 3800, homed[0]));
            assert_eq!(saved.arms[1].envelope()[1], (173, 3921, homed[1]));
            assert_eq!(saved.arms[0].envelope()[0], (1048, 3093, -1992));
            for (port, arm) in ports.iter_mut().zip(&saved.arms) {
                assert_eq!(port.envelope().unwrap(), arm.envelope());
                assert!(arm
                    .observation(port.raw().unwrap())
                    .iter()
                    .all(Option::is_some));
                port.feedback(arm).unwrap();
            }
        } else if matches!(case, Rc52Cancel | Rc52LeftFault | Rc52RightFault) {
            let err = result.unwrap_err().to_string();
            if case == Rc52Cancel {
                assert!(err.contains("operator stopped paired sweep"), "{err}");
            } else {
                assert!(err.contains("Excess holding current"), "{err}");
                assert_eq!(right.first_pan.get().is_some(), case == Rc52RightFault);
                assert!(right.first_lift.get().is_none());
            }
            assert!(!stages
                .iter()
                .any(|s| s == "Committing verified calibration"));
            assert_eq!(saved.arms[0].envelope()[0].0, 988);
            assert_eq!(saved.arms[1].envelope()[1].2, homed[1]);
        } else if matches!(
            case,
            ChangedRightFrame | ChangedRightPose | LateReleaseDrift
        ) {
            let expected = match case {
                ChangedRightFrame => "right servo settings changed",
                ChangedRightPose => "right arm moved out",
                LateReleaseDrift => "Left shoulder_lift settled outside measured travel",
                _ => unreachable!(),
            };
            let err = result.unwrap_err().to_string();
            assert!(err.contains(expected), "{err}");
            if case != LateReleaseDrift {
                assert!(!stages.iter().any(|s| s == "right shoulder_pan limit"));
            }
            assert_eq!(saved.arms[0].envelope()[0].0, 988);
        } else {
            let expected = match case {
                LiftFault => "lift stopped",
                CancelAfterLift => "lease cancelled",
                UnstableAfterLift => "pose steady",
                LostSupport => "out of the supported pose",
                _ => unreachable!(),
            };
            let err = result.unwrap_err().to_string();
            assert!(err.contains(expected), "{err}");
            assert_eq!(writes(), 0);
            assert_eq!(fs::read(root.join("profile.json")).unwrap(), original);
            assert_eq!(
                [ports[0].envelope().unwrap(), ports[1].envelope().unwrap()],
                frames
            );
        }
        assert!(!root.join(crate::calibration::homing::PENDING).exists());
        assert!(ports.iter_mut().all(|port| port.released().unwrap()));
        drop(ports);
        lp.join().unwrap();
        rp.join().unwrap();
        fs::remove_file(root.join("profile.json")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn rc50_sweep_requires_acceleration_readback_and_restores_both_servos() {
        let trace = Arc::new(LiftTrace::default());
        let (mut arm, peer) = simulated_lift_arm(Side::Left, trace.clone(), FollowerScenario::Rc49);
        trace.miss_acceleration.store(true, SeqCst);
        let err = arm
            .with_sweep_acceleration(|_| panic!("unverified acceleration"))
            .unwrap_err();
        assert!(err.to_string().contains("acceleration readback"));
        assert!(arm.released().unwrap());
        let err = arm
            .with_sweep_acceleration(|_| Err(io::Error::other("cancelled")))
            .unwrap_err();
        assert_eq!(err.to_string(), "cancelled");
        assert!(arm.released().unwrap());
        drop(arm);
        peer.join().unwrap();
    }

    #[test]
    fn rc53_paired_wide_coast_returns_and_reloads_without_widening_limits() {
        replay(Case::Rc53WideCoast);
    }

    #[test]
    fn rc52_right_midpoint_coast_and_stable_return_serial_and_paired() {
        replay(Case::Rc52Return);
        replay(Case::Rc52Paired);
    }

    #[test]
    fn rc52_paired_fault_on_either_bus_releases_both_and_retains_defaults() {
        replay(Case::Rc52LeftFault);
        replay(Case::Rc52RightFault);
    }

    #[test]
    fn rc52_cancellation_at_right_pan_releases_both_without_committing_limits() {
        replay(Case::Rc52Cancel);
    }

    #[test]
    #[ignore = "wall-clock calibration using simulated lift and Feetech ports"]
    fn rc52_timed_paired_sweeps() {
        replay(Case::Rc52Timed);
    }

    #[test]
    fn rc51_post_lift_offsets_right_crossing_and_full_profile_reload() {
        replay(Case::Rc51Crossing);
    }

    #[test]
    fn rc50_homes_after_lift_sweeps_both_arms_and_reloads() {
        replay(Case::SettledAfterLift);
    }

    #[test]
    fn rc50_rechecks_right_frame_and_pose_after_left_sweep() {
        replay(Case::ChangedRightFrame);
        replay(Case::ChangedRightPose);
    }

    #[test]
    fn rc50_waits_for_gradual_settling_and_uses_the_fresh_sample() {
        replay(Case::GradualSettling);
    }

    #[test]
    fn rc50_does_not_commit_out_of_bounds_release_drift() {
        replay(Case::LateReleaseDrift);
    }

    #[test]
    fn rc50_retries_from_unhomed_3822_without_widening_travel() {
        replay(Case::RetryOutsidePriorFrame);
    }

    #[test]
    fn rc50_failed_lift_lease_loss_and_unstable_pose_never_write() {
        for case in [
            Case::LiftFault,
            Case::CancelAfterLift,
            Case::UnstableAfterLift,
            Case::LostSupport,
        ] {
            replay(case);
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
fn recorded_rc49_coasting_shoulder_returns_and_saves_both_arms() {
    check_follower_limits(FollowerScenario::Rc49);
}

#[test]
#[cfg(target_os = "linux")]
fn rc51_right_shoulder_crosses_target_between_reads_and_saves_both_arms() {
    check_follower_limits(FollowerScenario::Rc51);
}

#[test]
#[cfg(target_os = "linux")]
fn recorded_rc49_frozen_after_retreat_still_releases_torque() {
    let (mut arm, peer) = simulated_follower(Side::Left, FollowerScenario::FrozenReturn);
    let frame = (arm.envelope().unwrap(), arm.raw().unwrap());
    let err = calibrate_open_arm(
        &mut arm,
        Side::Left,
        true,
        Some(frame),
        &mut |_| Ok(()),
        |report, _| checkpoint(report),
        None,
    )
    .err()
    .unwrap()
    .to_string();
    assert!(
        err.contains("No encoder progress on return") && err.contains("goal 126"),
        "{err}"
    );
    assert!(arm.released().unwrap());
    drop(arm);
    peer.join().unwrap();
}

#[cfg(target_os = "linux")]
fn check_follower_limits(scenario: FollowerScenario) {
    let shoulder_overshoot = matches!(
        scenario,
        FollowerScenario::Rc48 | FollowerScenario::Rc49 | FollowerScenario::Rc51
    );
    let (left, lp) = simulated_follower(Side::Left, scenario);
    let (right, rp) = simulated_follower(Side::Right, scenario);
    let mut ports = [left, right];
    let mut stages = Vec::new();
    let mut sweep = |index: usize| {
        let side = SIDES[index];
        let frame = (
            ports[index].envelope().unwrap(),
            ports[index].raw().unwrap(),
        );
        let (cal, home) = calibrate_open_arm(
            &mut ports[index],
            side,
            true,
            Some(frame),
            &mut |v| {
                if let Some(stage) = v["stage"].as_str() {
                    stages.push(stage.to_owned());
                }
                Ok(())
            },
            |report, _| checkpoint(report),
            None,
        )
        .unwrap();
        assert!(ports[index].released().unwrap());
        return_verified(home, ports[index].raw().unwrap()).unwrap();
        (cal, home)
    };
    let (left, l) = sweep(0);
    let (right, r) = sweep(1);
    // Recorded from the Python _detect_mechanical_limits loop with the
    // same simulated stops, then its 25-tick jaw allowance. Compare the
    // right shoulder in the Python frame before either side is recentered.
    let ranges = |arm: &ArmCalibration| arm.envelope().map(|(lo, hi, _)| (lo, hi));
    let mut right_ranges = ranges(&right);
    let shift = 296 - r[1];
    right_ranges[1].0 += shift;
    right_ranges[1].1 += shift;
    assert_eq!(
        ranges(&left),
        [
            (1048, 3093),
            (if shoulder_overshoot { 53 } else { 63 }, 3800),
            (527, 3648),
            (876, 3223),
            (860, 3219),
            (2022, 3562)
        ]
    );
    assert_eq!(
        right_ranges,
        [
            (990, 3098),
            (296, if shoulder_overshoot { 4044 } else { 4034 }),
            (486, 3546),
            (903, 3219),
            (864, 3224),
            (543, 2072)
        ]
    );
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
    super::super::homing::save_measured_ports(&root, &mut profile, [l, r], &mut ports, &mut |_| {
        Ok(())
    })
    .unwrap();
    let saved = Profile::read(&root).unwrap();
    assert_eq!(saved, profile);
    assert!(!root.join(crate::calibration::homing::PENDING).exists());
    for (port, arm) in ports.iter_mut().zip(&saved.arms) {
        assert_eq!(port.envelope().unwrap(), arm.envelope());
        assert!(port.released().unwrap());
        port.feedback(arm).unwrap();
    }
    let (low, high, _) = saved.arms[0].envelope()[0];
    assert_eq!((low, high), (1048, 3093));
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
        let result = search_limit(&mut arm, 0, 2147, &mut |_| Ok(()), wait, None);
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
fn shoulder_working_pose_tracks_physical_displacement() {
    assert_eq!(
        shoulder_working_pose(Side::Left, 3800, 53, 3800).unwrap(),
        2304
    );
    assert_eq!(
        shoulder_working_pose(Side::Right, 296, 296, 4044).unwrap(),
        1792
    );
    assert_eq!(
        shoulder_working_pose(Side::Right, 173, 173, 3921).unwrap(),
        1669
    );
    assert!(shoulder_working_pose(Side::Left, 3800, 2320, 3800).is_err());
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
fn fixture_verification_still_rejects_arm_drift() {
    assert!(return_verified([1000; 6], [1046; 6]).is_err());
}
