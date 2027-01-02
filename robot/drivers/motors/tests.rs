use super::feetech::{packet, validate_reply};
use super::*;
#[cfg(target_os = "linux")]
use std::io::{Read, Write};
#[test]
fn unsigned_current_and_position_validation() {
    for n in [0u16, 2, 75, 76, 375, 376, 1001] {
        assert_eq!(checked_current(1, n.to_le_bytes()).unwrap(), n);
    }
    for n in [0x8000u16, 0x8002, 0xffff] {
        assert!(checked_current(1, n.to_le_bytes()).is_err());
    }
    assert!(checked_positions([4095u16.to_le_bytes(); 6]).is_ok());
    assert!(checked_positions([4096u16.to_le_bytes(); 6]).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn calibration_resync_keeps_fragmented_reply_and_fault_without_reissuing() {
    for (fault, truncated_length) in [(false, 4), (true, 4), (true, 26)] {
        let (mut source, port) = pair();
        let peer = std::thread::spawn(move || {
            let mut request = [0; 8];
            for id in 1..=6 {
                source.read_exact(&mut request).unwrap();
                assert_eq!(&request[2..7], &[id, 4, 2, 55, 1]);
                let mut buf = [0; 32];
                if id == 1 {
                    source.write_all(&[0x81, 255, 3, 255]).unwrap();
                    let n = packet(6, 0, &[0], &mut buf);
                    source.write_all(&buf[..n]).unwrap();
                    let bad = packet(id, 0, &[0], &mut buf);
                    buf[bad - 1] ^= 1;
                    source.write_all(&buf[..bad]).unwrap();
                    // A truncated packet overlaps the beginning of the next reply.
                    let ack = packet(id, 0, &[], &mut buf);
                    source.write_all(&buf[..ack]).unwrap();
                    source
                        .write_all(&[255, 255, id, truncated_length, 0, 1])
                        .unwrap();
                }
                let n = if fault {
                    packet(id, 8, &[], &mut buf)
                } else {
                    packet(id, 0, &[1], &mut buf)
                };
                source.write_all(&buf[..3]).unwrap();
                source.write_all(&buf[3..n]).unwrap();
                if fault {
                    break;
                }
            }
            assert!(source.read_exact(&mut request).is_err());
        });
        let mut arm = Arm {
            side: Side::Left,
            port,
            enabled: None,
            calibration_reads: true,
        };
        let r = arm.read_all::<1>(55);
        drop(arm);
        peer.join().unwrap();
        if fault {
            assert!(r.unwrap_err().to_string().contains("servo fault 0x08"));
        } else {
            assert_eq!(r.unwrap(), [[1]; 6]);
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn simulated_pan(
    stop: u16,
    missing_goal: bool,
    torque: bool,
) -> (Arm, std::thread::JoinHandle<Vec<u16>>) {
    pan_bus(2047, stop, missing_goal, torque)
}

#[cfg(target_os = "linux")]
pub(crate) fn simulated_pan_return() -> (Arm, std::thread::JoinHandle<Vec<u16>>) {
    pan_bus(3093, 2059, false, true)
}

#[cfg(target_os = "linux")]
pub(crate) fn pan_bus(
    initial: u16,
    stop: u16,
    missing_goal: bool,
    torque: bool,
) -> (Arm, std::thread::JoinHandle<Vec<u16>>) {
    let (mut source, port) = pair();
    let mut pose = [2047; 6];
    pose[1] = 3800;
    let cal = ArmCalibration::from_fixture(Side::Left, pose, [(1, 4094, 0); 6]).unwrap();
    pose[0] = initial;
    let peer = std::thread::spawn(move || {
        let mut goals = pose;
        let mut commands = vec![];
        let mut released = false;
        let mut hdr = [0; 4];
        while source.read_exact(&mut hdr).is_ok() {
            let mut body = vec![0; hdr[3] as usize];
            source.read_exact(&mut body).unwrap();
            let reg = body[1];
            let n = body[2] as usize;
            let args = &body[3..body.len() - 1];
            if body[0] == 0x83 {
                for entry in args.chunks_exact(n + 1) {
                    let i = entry[0] as usize - 1;
                    if reg == 40 {
                        assert_eq!(entry[1], 0);
                        released = true;
                    } else {
                        assert_eq!(reg, 42);
                        let goal = u16::from_le_bytes([entry[1], entry[2]]);
                        if i == 0 {
                            commands.push(goal);
                        }
                        goals[i] = goal;
                        pose[i] = if i != 0 {
                            goal
                        } else if stop == 987 && goal == 988 {
                            // Simulate one tick of physical overshoot past the commanded bound.
                            stop
                        } else if initial > stop {
                            goal.max(stop)
                        } else {
                            goal.min(stop)
                        };
                    }
                }
                continue;
            }
            assert_eq!(body[0], 2);
            let id = hdr[2];
            let i = id as usize - 1;
            let value = match reg {
                40 => u16::from(!released && torque),
                42 if missing_goal && i == 0 => 2047,
                42 => goals[i],
                56 => pose[i],
                69 if i == 0 && pose[0] == 1048 => 42,
                69 => 2,
                _ => panic!("unexpected read {reg}"),
            };
            let mut buf = [0; 32];
            let size = packet(id, 0, &value.to_le_bytes()[..n], &mut buf);
            source.write_all(&buf[..size]).unwrap();
        }
        assert!(released);
        commands
    });
    (
        Arm {
            side: Side::Left,
            port,
            enabled: Some(cal),
            calibration_reads: true,
        },
        peer,
    )
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FollowerScenario {
    Quiet,
    CurrentTrip,
    Rc48,
    Rc49,
    Rc51,
    Rc52,
    FrozenReturn,
}

#[cfg(target_os = "linux")]
pub(crate) fn simulated_follower(
    side: Side,
    scenario: FollowerScenario,
) -> (Arm, std::thread::JoinHandle<()>) {
    follower_bus(side, scenario, None)
}

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(crate) struct LiftTrace {
    // The test can move the unpowered encoder independently of servo writes.
    pub(crate) shoulder: std::sync::atomic::AtomicU16,
    pub(crate) writes: std::sync::atomic::AtomicUsize,
    pub(crate) change_frame: std::sync::atomic::AtomicBool,
    pub(crate) miss_acceleration: std::sync::atomic::AtomicBool,
    pub(crate) pan_fault: std::sync::atomic::AtomicBool,
    pub(crate) wide_coast: std::sync::atomic::AtomicBool,
    pub(crate) first_pan: std::sync::OnceLock<std::time::Instant>,
    pub(crate) first_lift: std::sync::OnceLock<std::time::Instant>,
}

#[cfg(target_os = "linux")]
pub(crate) fn simulated_lift_arm(
    side: Side,
    trace: std::sync::Arc<LiftTrace>,
    scenario: FollowerScenario,
) -> (Arm, std::thread::JoinHandle<()>) {
    follower_bus(side, scenario, Some(trace))
}

#[cfg(target_os = "linux")]
fn follower_bus(
    side: Side,
    scenario: FollowerScenario,
    lift: Option<std::sync::Arc<LiftTrace>>,
) -> (Arm, std::thread::JoinHandle<()>) {
    use std::sync::atomic::Ordering::SeqCst;
    let (mut source, port) = pair();
    let peer = std::thread::spawn(move || {
        let mut edge_writes = 0;
        let mut midpoint_reads = 0;
        let mut pose = [2047; 6];
        pose[1] = if side == Side::Left { 3800 } else { 296 };
        let mut frame = ArmCalibration::homed(side, pose, [(1, 4094, 0); 6])
            .unwrap()
            .envelope();
        // Pan already has a negative homing offset at fixture start.
        let mut old = [(1, 4094, 0); 6];
        old[0].2 = -1902;
        frame[0].2 = old[0].2;
        let mut encoders = crate::calibration::homing::translated(pose, old, frame);
        if lift.is_some() {
            // Saved offsets on .141 after RC50 homed before lifting.
            let offsets = match side {
                Side::Left => [-1992, -509, 1987, -1839, 170, 1488],
                Side::Right => [1971, 535, -442, 10, 792, -1645],
            };
            for (m, offset) in frame.iter_mut().zip(offsets) {
                m.2 = offset;
            }
            if scenario == FollowerScenario::Rc51 {
                // .141 immediately before the RC51 post-lift homing step.
                frame[1].2 = if side == Side::Left { -465 } else { 536 };
            } else if scenario == FollowerScenario::Rc52 {
                frame[1].2 = if side == Side::Left { -467 } else { 583 };
            }
        } else if side == Side::Left {
            encoders[1] += 2;
        }
        let mut regs = [[0u8; 72]; 6];
        for (i, r) in regs.iter_mut().enumerate() {
            let (lo, hi, offset) = frame[i];
            for (reg, val) in [
                (3, MODEL[i]),
                (9, lo),
                (11, hi),
                (16, 1),
                (28, 1),
                (31, homing::offset_word(offset)),
                (56, encoders[i]),
                (69, 2),
            ] {
                r[reg..reg + 2].copy_from_slice(&val.to_le_bytes());
            }
            r[36] = 1;
            r[55] = 1;
            if i == 2 {
                r[41] = 30;
            }
        }
        let mut hdr = [0; 4];
        while source.read_exact(&mut hdr).is_ok() {
            let mut body = vec![0; hdr[3] as usize];
            source.read_exact(&mut body).unwrap();
            let reg = body[1] as usize;
            let n = body[2] as usize;
            match body[0] {
                2 => {
                    let id = hdr[2];
                    if let Some(trace) = &lift {
                        // Inject a holding-joint fault on the first powered pan
                        // sample. Neither bus should finish a sweep after this.
                        if (id, reg, n) == (side.first() + 1, 69, 2)
                            && trace.first_pan.get().is_some()
                            && regs[1][40] == 1
                            && trace.pan_fault.swap(false, SeqCst)
                        {
                            regs[1][69..71].copy_from_slice(&376u16.to_le_bytes());
                        }
                        if trace.change_frame.swap(false, SeqCst) {
                            assert_eq!(regs[1][40], 0);
                            regs[1][31] ^= 1;
                        }
                        let raw = trace.shoulder.load(SeqCst);
                        if raw != 0 {
                            assert_eq!(regs[1][40], 0);
                            regs[1][56..58].copy_from_slice(&raw.to_le_bytes());
                            trace.shoulder.store(0, SeqCst);
                        }
                    }
                    let r = &regs[(id - side.first()) as usize];
                    let mut buf = [0; 44];
                    let size = packet(id, 0, &r[reg..reg + n], &mut buf);
                    source.write_all(&buf[..size]).unwrap();
                    // RC51 logged 3929 at goal 3921 and 3936 after stopping.
                    // Model a preceding sample one tick short of the goal.
                    // The encoder keeps moving without another goal write.
                    if scenario == FollowerScenario::Rc51
                        && side == Side::Right
                        && edge_writes == 1
                        && id == side.first() + 1
                        && (reg, n) == (56, 2)
                    {
                        regs[1][56..58].copy_from_slice(&3929u16.to_le_bytes());
                    }
                    // RC52 logged the final target, 1644 and current 10. Model a
                    // sample just before the crossing and a subsequent correction.
                    if scenario == FollowerScenario::Rc52
                        && side == Side::Right
                        && id == side.first() + 1
                        && (reg, n) == (56, 2)
                        && regs[1][40] == 1
                        && regs[1][42..44] == 1669u16.to_le_bytes()
                    {
                        midpoint_reads += 1;
                        let next: u16 = if midpoint_reads != 1 {
                            1669
                        } else if lift
                            .as_ref()
                            .is_some_and(|trace| trace.wide_coast.load(SeqCst))
                        {
                            1579 // Synthetic RC53 boundary, 90 ticks past goal.
                        } else {
                            1644 // Recorded on RC52.
                        };
                        regs[1][56..58].copy_from_slice(&next.to_le_bytes());
                    }
                }
                0x83 => {
                    if let Some(trace) = &lift {
                        trace.writes.fetch_add(1, SeqCst);
                    }
                    for entry in body[3..body.len() - 1].chunks_exact(n + 1) {
                        let i = (entry[0] - side.first()) as usize;
                        if reg == 42
                            && i >= 2
                            && regs[i][40] == 1
                            && body[3..body.len() - 1].len() == 3
                        {
                            if scenario == FollowerScenario::Rc52 && side == Side::Right {
                                assert!(
                                    midpoint_reads >= 5,
                                    "distal motion before shoulder settled"
                                );
                            }
                            let shoulder = u16::from_le_bytes([regs[1][56], regs[1][57]]);
                            let expected = if side == Side::Left {
                                2304
                            } else {
                                frame[1].0 + 1496
                            };
                            assert_eq!(
                                shoulder, expected,
                                "shoulder posture during distal joint search"
                            );
                        }
                        let r = &mut regs[i];
                        let word = |i: usize| u16::from_le_bytes([r[i], r[i + 1]]);
                        match reg {
                            41 => {
                                assert!(matches!(i, 1 | 2));
                                assert_eq!((r[40], r[55], n), (0, 1, 1));
                                if lift
                                    .as_ref()
                                    .is_some_and(|t| t.miss_acceleration.swap(false, SeqCst))
                                {
                                    continue;
                                }
                            }
                            40 => {
                                if entry[1] == 1 && lift.is_some() && matches!(i, 1 | 2) {
                                    assert_eq!(r[41], 180);
                                }
                                assert_eq!(r[55], 1);
                                if side == Side::Right && i == 1 && r[40] == 1 && entry[1] == 0 {
                                    let rest = word(9) - 1;
                                    r[56..58].copy_from_slice(&rest.to_le_bytes());
                                }
                            }
                            42 => {
                                let goal = u16::from_le_bytes([entry[1], entry[2]]);
                                assert!((word(9)..=word(11)).contains(&goal));
                                if r[40] == 0 {
                                    if i == 1 && lift.is_some() {
                                        let rest = if side == Side::Left { 3800 } else { 173 };
                                        assert_eq!((word(56), goal), (rest, rest));
                                    }
                                    assert!(word(56).abs_diff(goal) <= 8);
                                    r[42..44].copy_from_slice(&goal.to_le_bytes());
                                    continue;
                                }
                                if let Some(trace) = &lift {
                                    if word(56) != goal && body[3..body.len() - 1].len() == 3 {
                                        match i {
                                            0 => {
                                                trace
                                                    .first_pan
                                                    .get_or_init(std::time::Instant::now);
                                            }
                                            1 => {
                                                trace
                                                    .first_lift
                                                    .get_or_init(std::time::Instant::now);
                                            }
                                            _ => (),
                                        }
                                    }
                                }
                                // Stops just short of commanded travel. Keep the
                                // unswept home side free on lift and gripper.
                                let (mut low, mut high, _) = frame[i];
                                if (i != 1 || side == Side::Left) && (i != 5 || side == Side::Right)
                                {
                                    low += 10;
                                }
                                if (i != 1 || side == Side::Right) && (i != 5 || side == Side::Left)
                                {
                                    high -= 10;
                                }
                                if side == Side::Left && i == 0 {
                                    // .141 RC47 stopped at 1048 with raw current 42/75.
                                    low = 1048;
                                }
                                use FollowerScenario::*;
                                let actual = if i == 1
                                    && matches!(scenario, Rc48 | Rc49 | Rc51 | Rc52 | FrozenReturn)
                                {
                                    // The search, hold and interval zero all request the same
                                    // edge, but RC49's encoder continued coasting on .141.
                                    let (bound, readings, first) = match (side, scenario) {
                                        (Side::Left, Rc48) => (53, [43; 3], 118),
                                        (Side::Right, Rc48) => (3921, [3931; 3], 3856),
                                        (Side::Right, Rc51) => (3921, [3920, 3936, 3936], 3860),
                                        (Side::Right, Rc52) => (3921, [3930; 3], 3855),
                                        (Side::Left, Rc52) => (53, [47, 46, 46], 121),
                                        (Side::Left, _) => (53, [52, 51, 42], 126),
                                        (Side::Right, _) => (3921, [3922, 3923, 3932], 3848),
                                    };
                                    if goal == bound {
                                        edge_writes += 1;
                                        readings[(edge_writes - 1).min(2)]
                                    } else if word(56) == readings[2] {
                                        assert_eq!(edge_writes, 3);
                                        assert_eq!(goal, first);
                                        if scenario == FrozenReturn {
                                            word(56)
                                        } else {
                                            goal
                                        }
                                    } else if scenario == Rc52
                                        && side == Side::Right
                                        && goal == 1669
                                    {
                                        1674
                                    } else if edge_writes == 0 && scenario != Rc48 {
                                        // Delayed tracking before the stop exercises partial
                                        // commands and the early feedback path on both buses.
                                        goal.clamp(
                                            word(56).saturating_sub(48),
                                            word(56).saturating_add(48),
                                        )
                                    } else {
                                        goal
                                    }
                                } else {
                                    goal.clamp(low, high)
                                };
                                let current: u16 = if i == 1
                                    && matches!(scenario, Rc49 | Rc51 | Rc52 | FrozenReturn)
                                {
                                    if scenario == Rc52 && goal == 1669 {
                                        10
                                    } else if edge_writes == 1 {
                                        u16::from(scenario == Rc51 && side == Side::Right)
                                    } else {
                                        3
                                    }
                                } else if scenario == CurrentTrip && actual != goal {
                                    if i == 1 {
                                        376
                                    } else {
                                        76
                                    }
                                } else if side == Side::Left && i == 0 && actual == 1048 {
                                    42
                                } else {
                                    2
                                };
                                r[69..71].copy_from_slice(&current.to_le_bytes());
                                r[56..58].copy_from_slice(&actual.to_le_bytes());
                            }
                            55 => assert_eq!(r[40], 0),
                            9 | 31 => {
                                assert_eq!((r[40], r[55]), (0, 0));
                                if reg == 31 {
                                    let signed = |v: u16| {
                                        i32::from(v & 2047) * if v & 2048 != 0 { -1 } else { 1 }
                                    };
                                    let shifted = (i32::from(word(56)) + signed(word(31))
                                        - signed(u16::from_le_bytes([entry[1], entry[2]])))
                                    .rem_euclid(4096)
                                        as u16;
                                    r[56..58].copy_from_slice(&shifted.to_le_bytes());
                                }
                            }
                            _ => panic!("unexpected register {reg}"),
                        }
                        r[reg..reg + n].copy_from_slice(&entry[1..]);
                    }
                }
                _ => panic!("unexpected operation"),
            }
        }
        assert!(regs.iter().all(|r| r[40] == 0 && r[55] == 1));
        assert_eq!((regs[1][41], regs[2][41]), (0, 30));
    });
    (
        Arm {
            side,
            port,
            enabled: None,
            calibration_reads: true,
        },
        peer,
    )
}

#[cfg(target_os = "linux")]
pub(super) fn pair() -> (File, File) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty creates two descriptors; configure the slave as
    // raw and nonblocking and transfer each to one owning File.
    unsafe {
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null()
            ),
            0
        );
        let mut cfg = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(slave, &mut cfg), 0);
        libc::cfmakeraw(&mut cfg);
        assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &cfg), 0);
        assert_eq!(libc::fcntl(slave, libc::F_SETFL, libc::O_NONBLOCK), 0);
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    }
}

// Run the real driver against a raw pseudo-terminal. Each stage
// loses a reply once. A repeated goal or torque write fails the test.
#[cfg(target_os = "linux")]
#[test]
fn calibration_recovers_fixture_enable_sweep_return_and_release_reads() {
    let (mut source, port) = pair();
    let pose: [u16; 6] = [2047, 3800, 2047, 2047, 2047, 2047];
    let peer = std::thread::spawn(move || {
        let mut regs = [[0u8; 72]; 6];
        for (i, r) in regs.iter_mut().enumerate() {
            r[3..5].copy_from_slice(&MODEL[i].to_le_bytes());
            r[9] = 1;
            r[11..13].copy_from_slice(&4094u16.to_le_bytes());
            for reg in [16, 28, 36] {
                r[reg] = 1;
            }
            r[56..58].copy_from_slice(&pose[i].to_le_bytes());
        }
        let mut writes = Vec::new();
        let mut pending = vec![
            (0, 3),
            (0, 9),
            (1, 40),
            (1, 56),
            (1, 9),
            (2, 42),
            (3, 40),
            (4, 56),
            (4, 69),
            (4, 42),
            (5, 56),
            (6, 40),
        ];
        let mut hdr = [0; 4];
        while source.read_exact(&mut hdr).is_ok() {
            let mut body = vec![0; hdr[3] as usize];
            source.read_exact(&mut body).unwrap();
            let reg = body[1] as usize;
            let n = body[2] as usize;
            if body[0] == 0x83 {
                assert!(matches!(reg, 40 | 42));
                writes.push((reg, body[4]));
                for entry in body[3..body.len() - 1].chunks_exact(n + 1) {
                    let r = &mut regs[entry[0] as usize - 1];
                    r[reg..reg + n].copy_from_slice(&entry[1..]);
                    if reg == 42 {
                        r[56..58].copy_from_slice(&entry[1..]);
                    }
                }
                continue;
            }
            assert_eq!(body[0], 2);
            let id = hdr[2];
            // The sweep echoes only the commanded motor's goal.
            let drop_id = if (writes.len(), reg) == (4, 42) { 1 } else { 2 };
            if id == drop_id && pending.first() == Some(&(writes.len(), reg)) {
                pending.remove(0);
                continue;
            }
            let mut buf = [0; 44];
            let size = packet(id, 0, &regs[(id - 1) as usize][reg..reg + n], &mut buf);
            source.write_all(&buf[..size]).unwrap();
        }
        assert!(pending.is_empty(), "{pending:?}");
        writes
    });
    let mut arm = Arm {
        side: Side::Left,
        port,
        enabled: None,
        calibration_reads: true,
    };
    let envelope = arm.envelope().unwrap();
    arm.release().unwrap();
    assert_eq!(arm.raw().unwrap(), pose);
    let cal = ArmCalibration::from_fixture(Side::Left, pose, envelope).unwrap();
    arm.enable(&cal).unwrap();
    assert!(arm
        .step(0, 2097, &mut || Err(io::Error::other("cancelled")))
        .is_err());
    arm.step(0, 2097, &mut || Ok(())).unwrap();
    assert_eq!(arm.raw().unwrap()[0], 2097);
    assert_eq!(arm.currents().unwrap()[0], 0);
    arm.verify_step(0, 2097).unwrap();
    arm.step(0, 2047, &mut || Ok(())).unwrap();
    assert_eq!(arm.raw().unwrap(), pose);
    arm.release().unwrap();
    drop(arm);
    assert_eq!(
        peer.join().unwrap(),
        [(40, 0), (42, 255), (40, 1), (42, 49), (42, 255), (40, 0)]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn startup_recovers_timeout_and_failed_release_clears_enable() {
    let (mut source, port) = pair();
    let peer = std::thread::spawn(move || {
        let mut req = [0; 14];
        for (i, reg) in [3, 3, 56].into_iter().enumerate() {
            source.read_exact(&mut req).unwrap();
            assert_eq!(&req[4..7], &[0x82, reg, 2]);
            if i == 0 {
                continue;
            }
            let mut buf = [0; 48];
            for (j, model) in MODEL.into_iter().enumerate() {
                let val = if reg == 3 { model } else { 2047 };
                packet(1 + j as u8, 0, &val.to_le_bytes(), &mut buf[j * 8..]);
            }
            source.write_all(&buf).unwrap();
        }
        let mut write = [0; 20];
        source.read_exact(&mut write).unwrap();
        assert_eq!(&write[4..9], &[0x83, 40, 1, 1, 0]);
        source.read_exact(&mut req).unwrap();
        assert_eq!(&req[4..7], &[0x82, 40, 1]);
        assert!(source.read_exact(&mut req).is_err());
    });
    let mut arm = Arm {
        side: Side::Left,
        port,
        enabled: None,
        calibration_reads: false,
    };
    assert_eq!(arm.startup_pose().unwrap(), [2047; 6]);
    arm.enabled = Some(
        ArmCalibration::from_fixture(
            Side::Left,
            [2047, 3800, 2047, 2047, 2047, 2047],
            [(1, 4094, 0); 6],
        )
        .unwrap(),
    );
    assert!(arm.release().is_err());
    assert!(!arm.enabled());
    assert!(arm.hold().is_err());
    drop(arm);
    peer.join().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn short_runtime_fault_is_reported_before_the_rest_of_the_batch() {
    let (mut source, port) = pair();
    let peer = std::thread::spawn(move || {
        let mut req = [0; 14];
        source.read_exact(&mut req).unwrap();
        assert_eq!(&req[4..7], &[0x82, 56, 2]);
        let mut buf = [0; 32];
        let n = packet(1, 0, &[1, 8], &mut buf);
        source.write_all(&buf[..n]).unwrap();
        let n = packet(2, 8, &[], &mut buf);
        source.write_all(&buf[..n]).unwrap();
        assert!(source.read_exact(&mut req).is_err());
    });
    let mut arm = Arm {
        side: Side::Left,
        port,
        enabled: None,
        calibration_reads: false,
    };
    assert!(arm
        .raw()
        .unwrap_err()
        .to_string()
        .contains("motor 2, register 56: servo fault 0x08"));
    drop(arm);
    peer.join().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn powered_read_aborts_on_fault_or_deadline_and_runtime_does_not_retry() {
    for (calibration_reads, fault) in [(true, true), (true, false), (false, false)] {
        let (mut source, port) = pair();
        let peer = std::thread::spawn(move || {
            let mut count = 0;
            let mut request = vec![0; if calibration_reads { 8 } else { 14 }];
            while source.read_exact(&mut request).is_ok() {
                count += 1;
                assert!(count <= 6);
                if !calibration_reads {
                    assert_eq!(&request[4..7], &[0x82, 56, 2]);
                    continue;
                }
                assert_eq!(&request[2..7], &[7, 4, 2, 56, 2]);
                if fault {
                    let mut buf = [0; 32];
                    let n = packet(7, 8, &[], &mut buf);
                    source.write_all(&buf[..n]).unwrap();
                }
            }
            count
        });
        let cal = ArmCalibration::from_fixture(
            Side::Right,
            [2047, 296, 2047, 2047, 2047, 2047],
            [(1, 4094, 0); 6],
        )
        .unwrap();
        let mut arm = Arm {
            side: Side::Right,
            port,
            enabled: Some(cal),
            calibration_reads,
        };
        let err = arm.raw().unwrap_err();
        drop(arm);
        let count = peer.join().unwrap();
        if calibration_reads {
            assert!(err.to_string().contains("motor 7, register 56"));
        }
        if fault {
            assert!(err.to_string().contains("servo fault 0x08"));
        } else {
            assert_eq!(err.kind(), ErrorKind::TimedOut);
        }
        if !calibration_reads || fault {
            assert_eq!(count, 1);
        } else {
            assert!((1..6).contains(&count));
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn cancellation_after_unlock_relocks_and_preserves_the_frame() {
    let (mut arm, peer) = simulated_follower(Side::Left, FollowerScenario::Quiet);
    let old = arm.envelope().unwrap();
    assert_eq!(old[0].2, -1902);
    arm.check_sweep_feedback(old).unwrap();
    let mut changed = old;
    changed[0].2 = -1901;
    assert!(arm.check_sweep_feedback(changed).is_err());
    let mut unlocked = false;
    let mut checks = 0;
    let err = arm
        .write_home(old, changed, &mut || {
            checks += 1;
            if checks == 3 {
                unlocked = true;
                return Err(io::Error::other("cancelled"));
            }
            Ok(())
        })
        .unwrap_err();
    assert!(unlocked);
    assert_eq!(err.to_string(), "cancelled");
    assert_eq!(arm.check_home_settings(old, changed).unwrap(), [[1]; 6]);
    // Change just the coordinate frame across the 4095/0 encoder seam.
    changed[0].2 = 200;
    arm.write_home(old, changed, &mut || Ok(())).unwrap();
    assert_eq!(arm.raw().unwrap()[0], 4041);
    arm.write_home(changed, old, &mut || Ok(())).unwrap();
    assert_eq!(arm.raw().unwrap()[0], 2047);
    drop(arm);
    peer.join().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn homing_survives_dropped_lock_readback_without_replaying_writes() {
    let (mut source, port) = pair();
    let peer = std::thread::spawn(move || {
        let mut regs = [[0u8; 64]; 6];
        for (i, r) in regs.iter_mut().enumerate() {
            r[3..5].copy_from_slice(&MODEL[i].to_le_bytes());
            r[9] = 1;
            r[11..13].copy_from_slice(&4094u16.to_le_bytes());
            r[55] = 1;
        }
        let mut writes = Vec::new();
        let mut dropped = false;
        let mut corrupted = false;
        loop {
            let mut hdr = [0; 4];
            if source.read_exact(&mut hdr).is_err() {
                break;
            }
            let mut body = vec![0; hdr[3] as usize];
            source.read_exact(&mut body).unwrap();
            let reg = body[1] as usize;
            let n = body[2] as usize;
            match body[0] {
                0x83 => {
                    assert_eq!(body[3], 2);
                    assert!(matches!(reg, 9 | 31 | 55));
                    writes.push(reg);
                    regs[1][reg..reg + n].copy_from_slice(&body[4..4 + n]);
                    continue;
                }
                2 => {}
                _ => panic!("unexpected calibration instruction"),
            }
            let id = hdr[2];
            let mut buf = [0; 32];
            let size = packet(id, 0, &regs[(id - 1) as usize][reg..reg + n], &mut buf);
            let out = &mut buf[..size];
            if id == 2 && reg == 55 && writes.len() == 4 {
                if !dropped {
                    dropped = true;
                    continue;
                }
                if !corrupted {
                    corrupted = true;
                    out[size - 1] ^= 1;
                }
            }
            source.write_all(out).unwrap();
        }
        (writes, corrupted)
    });
    let mut arm = Arm {
        side: Side::Left,
        port,
        enabled: None,
        calibration_reads: true,
    };
    let old = [(1, 4094, 0); 6];
    let mut new = old;
    new[1] = (53, 3800, -443);
    arm.check_home_settings(old, new).unwrap();
    arm.write_home(old, new, &mut || Ok(())).unwrap();
    assert_eq!(arm.envelope().unwrap(), new);
    arm.write_home(new, new, &mut || Ok(())).unwrap();
    drop(arm);
    let (writes, corrupted) = peer.join().unwrap();
    assert_eq!(writes, [55, 31, 9, 55]);
    assert!(corrupted);
}

#[test]
#[cfg(target_os = "linux")]
fn homing_stops_on_servo_fault_or_exhausted_read_retries() {
    for fault in [false, true] {
        let (mut source, port) = pair();
        let peer = std::thread::spawn(move || {
            let mut count = 0;
            let mut one = [0; 8];
            while source.read_exact(&mut one).is_ok() {
                assert_eq!(&one[2..7], &[7, 4, 2, 55, 1]);
                count += 1;
                assert!(count <= 6);
                let mut buf = [0; 32];
                let n = if fault {
                    packet(7, 8, &[], &mut buf)
                } else {
                    packet(7, 0, &[1], &mut buf)
                };
                if !fault {
                    buf[n - 1] ^= 1;
                }
                source.write_all(&buf[..n]).unwrap();
            }
            count
        });
        let mut arm = Arm {
            side: Side::Right,
            port,
            enabled: None,
            calibration_reads: true,
        };
        let err = arm.read_all::<1>(55).unwrap_err().to_string();
        drop(arm);
        assert_eq!(peer.join().unwrap(), if fault { 1 } else { 6 });
        assert!(err.contains("motor 7, register 55"));
        assert!(err.contains(if fault {
            "servo fault 0x08"
        } else {
            "checksum mismatch"
        }));
    }
}

#[test]
#[cfg(target_os = "linux")]
fn missing_homing_reply_retries_individual_reads_only() {
    let (mut source, port) = pair();
    let peer = std::thread::spawn(move || {
        let mut first = [0; 8];
        source.read_exact(&mut first).unwrap();
        assert_eq!(&first[2..7], &[1, 4, 2, 55, 1]);
        // Drop the first response. Only READ_DATA may follow.
        for id in 1..=6 {
            let mut one = [0; 8];
            source.read_exact(&mut one).unwrap();
            assert_eq!(&one[2..7], &[id, 4, 2, 55, 1]);
            let mut buf = [0; 32];
            let n = packet(id, 0, &[id % 2], &mut buf);
            source.write_all(&buf[..n]).unwrap();
        }
        source
    });
    let mut arm = Arm {
        side: Side::Left,
        port,
        enabled: None,
        calibration_reads: true,
    };
    assert_eq!(
        arm.read_all::<1>(55).unwrap(),
        [[1], [0], [1], [0], [1], [0]]
    );
    drop(peer.join().unwrap());
}
#[test]
fn serial_frames() {
    let mut b = [0; 32];
    let n = packet(1, 2, &[56, 2], &mut b);
    assert_eq!(&b[..n], &[255, 255, 1, 4, 2, 56, 2, 190]);
    let n = packet(1, 0, &[9, 3], &mut b);
    validate_reply(&b[..n], 1, 2).unwrap();
    assert!(validate_reply(&b[..n], 2, 2).is_err());
    assert!(validate_reply(&b[..n - 1], 1, 2).is_err());
    for index in 0..n {
        let mut bad = b;
        bad[index] ^= 1;
        assert!(validate_reply(&bad[..n], 1, 2).is_err());
    }
    let n = packet(1, 8, &[9, 3], &mut b);
    assert!(validate_reply(&b[..n], 1, 2).is_err());
}
