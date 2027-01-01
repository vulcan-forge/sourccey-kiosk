//! Production Sourccey wiring. No device opens at module initialization.
//! Keep ownership on the motor worker and never auto-enable after reconnect.
use crate::calibration::ArmCalibration;
pub use crate::calibration::Side;
use std::{
    fs::File,
    io::{self, Error, ErrorKind},
};
mod base;
mod feetech;
mod homing;
pub use base::{body_velocity, wheels, Base, LiftSensor};

const MODEL: [u16; 6] = [777, 2825, 2825, 777, 777, 777];

fn invalid(msg: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, msg)
}
#[cfg(not(target_os = "linux"))]
fn unavailable() -> Error {
    Error::new(ErrorKind::Unsupported, "requires Raspberry Pi OS")
}

#[cfg(target_os = "linux")]
fn serial(side: Side) -> io::Result<File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(match side {
            Side::Left => "/dev/robotLeftArm",
            Side::Right => "/dev/robotRightArm",
        })?;
    let fd = file.as_raw_fd();
    // SAFETY: fd stays owned by file. termios is initialized by tcgetattr.
    unsafe {
        let mut cfg = std::mem::zeroed();
        if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) != 0 || libc::tcgetattr(fd, &mut cfg) != 0
        {
            return Err(Error::last_os_error());
        }
        libc::cfmakeraw(&mut cfg);
        cfg.c_cflag &= !(libc::CRTSCTS | libc::CSTOPB);
        cfg.c_cflag |= libc::CLOCAL | libc::CREAD;
        if libc::cfsetspeed(&mut cfg, libc::B1000000) != 0
            || libc::tcsetattr(fd, libc::TCSAFLUSH, &cfg) != 0
        {
            return Err(Error::last_os_error());
        }
    }
    Ok(file)
}
#[cfg(not(target_os = "linux"))]
fn serial(_: Side) -> io::Result<File> {
    Err(unavailable())
}

pub struct Arm {
    side: Side,
    port: File,
    enabled: Option<ArmCalibration>,
    calibration_reads: bool,
}
impl Arm {
    pub fn open(side: Side) -> io::Result<Self> {
        Ok(Self {
            side,
            port: serial(side)?,
            enabled: None,
            calibration_reads: false,
        })
    }
    pub(crate) fn open_for_calibration(side: Side) -> io::Result<Self> {
        let mut arm = Self::open(side)?;
        arm.calibration_reads = true;
        Ok(arm)
    }
    pub fn probe(&mut self) -> io::Result<[u16; 6]> {
        let result = self.read_all::<2>(3)?.map(u16::from_le_bytes);
        if result != MODEL {
            return Err(invalid("unexpected Sourccey servo models"));
        }
        Ok(result)
    }
    pub(crate) fn raw(&mut self) -> io::Result<[u16; 6]> {
        let values = self.read_all::<2>(56)?.map(u16::from_le_bytes);
        if values.iter().any(|x| *x > 4095) {
            return Err(invalid("invalid servo position"));
        }
        Ok(values)
    }
    pub fn feedback(&mut self, c: &ArmCalibration) -> io::Result<[f64; 6]> {
        if c.side != self.side {
            return Err(invalid("wrong calibration side"));
        }
        let mut out = [0.; 6];
        for (i, value) in self.raw()?.into_iter().enumerate() {
            out[i] = c.position(i, value)?;
        }
        Ok(out)
    }
    pub(crate) fn current(&mut self, index: usize) -> io::Result<u16> {
        let raw = u16::from_le_bytes(self.read_all::<2>(69)?[index]);
        if raw == u16::MAX {
            return Err(invalid("invalid servo current"));
        }
        Ok(raw & 0x7fff)
    }
    pub(crate) fn step(&mut self, index: usize, goal: u16) -> io::Result<()> {
        let Some(c) = &self.enabled else {
            return Err(invalid("arm disabled"));
        };
        let m = c.motors[index];
        if goal < m.range_min || goal > m.range_max || self.raw()?[index].abs_diff(goal) > 110 {
            return Err(invalid("invalid calibration step"));
        }
        let mut targets = [None; 6];
        targets[index] = Some(goal);
        self.goals(targets)
    }
    // Read-only commissioning diagnostic. Exercise the same serial deadlines
    // and register widths as the sweep without sending any actuator command.
    pub(crate) fn check_sweep_feedback(&mut self) -> io::Result<()> {
        if self.enabled.is_some() || !self.calibration_reads {
            return Err(invalid("Expected idle calibration port"));
        }
        self.read_calibration::<28>(9, false)?;
        if self.read_calibration::<1>(40, true)? != [[0]; 6] {
            return Err(invalid("Torque changed during calibration check"));
        }
        self.read_calibration::<2>(42, true)?;
        self.read_calibration::<2>(56, true)?;
        self.read_calibration::<2>(69, true)?;
        Ok(())
    }
    pub(crate) fn verify_step(&mut self, index: usize, goal: u16) -> io::Result<()> {
        let saved = u16::from_le_bytes(self.read_all::<2>(42)?[index]);
        let torque = self.read_all::<1>(40)?;
        if saved != goal || torque != [[1]; 6] {
            return Err(io::Error::other(format!(
                "Unconfirmed step: goal {goal}, read {saved}, torque {torque:?}"
            )));
        }
        Ok(())
    }
    pub(crate) fn envelope(&mut self) -> io::Result<[(u16, u16, i16); 6]> {
        self.probe()?;
        let regs = self.read_all::<24>(9)?;
        let mut result = [(0, 0, 0); 6];
        for (i, b) in regs.iter().enumerate() {
            let low = u16::from_le_bytes([b[0], b[1]]);
            let high = u16::from_le_bytes([b[2], b[3]]);
            let offset = u16::from_le_bytes([b[22], b[23]]);
            if low >= high || high > 4095 || offset > 4095 {
                return Err(invalid("invalid servo limits"));
            }
            result[i] = (
                low,
                high,
                (offset & 2047) as i16 * if offset & 2048 != 0 { -1 } else { 1 },
            );
        }
        Ok(result)
    }
    fn goals(&mut self, values: [Option<u16>; 6]) -> io::Result<()> {
        let mut args = [0; 20];
        args[..2].copy_from_slice(&[42, 2]);
        let mut n = 2;
        for (i, value) in values.into_iter().enumerate() {
            if let Some(v) = value {
                args[n] = self.side.first() + i as u8;
                args[n + 1..n + 3].copy_from_slice(&v.to_le_bytes());
                n += 3;
            }
        }
        if n == 2 {
            return Err(invalid("empty servo command"));
        }
        self.send(254, 0x83, &args[..n])
    }
    pub(crate) fn released(&mut self) -> io::Result<bool> {
        let values = self.read_all::<1>(40)?;
        if values.iter().any(|v| v[0] > 1) {
            return Err(invalid("unexpected torque state"));
        }
        Ok(values == [[0]; 6])
    }
    fn set_torque(&mut self, on: bool) -> io::Result<()> {
        let mut args = [0; 14];
        args[..2].copy_from_slice(&[40, 1]);
        for i in 0..6 {
            args[2 + i * 2] = self.side.first() + i as u8;
            args[3 + i * 2] = on as u8;
        }
        self.send(254, 0x83, &args)?;
        // During a transition, enabled alone cannot tell us if torque is on.
        let confirmed = if self.calibration_reads {
            self.read_calibration::<1>(40, true)?
        } else {
            self.read_all::<1>(40)?
        };
        if confirmed != [[on as u8]; 6] {
            return Err(invalid("torque change unconfirmed"));
        }
        Ok(())
    }
    pub fn release(&mut self) -> io::Result<()> {
        // An active arm was already identified by enable(). A failed extra
        // probe must not prevent torque-off during error cleanup.
        if self.enabled.take().is_none() {
            self.probe()?;
        }
        self.set_torque(false)
    }
    pub fn hold(&mut self) -> io::Result<()> {
        if self.enabled.is_none() {
            return Err(invalid("arm disabled"));
        }
        let raw = self.raw()?;
        let now = self
            .enabled
            .as_ref()
            .ok_or_else(|| invalid("arm disabled"))?
            .hold_targets(raw)?;
        self.goals(now.map(Some))
    }
    /// Only after local authorization. Refuse stale calibration, wrong mode,
    /// over-permissive protection, and unverified hardware. Never write EEPROM.
    pub fn enable(&mut self, c: &ArmCalibration) -> io::Result<()> {
        self.enable_checked(c, &mut || Ok(()))
    }

    pub(crate) fn enable_checked(
        &mut self,
        c: &ArmCalibration,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        if self.enabled.is_some() || c.side != self.side {
            return Err(invalid("invalid arm enable"));
        }
        self.probe()?;
        let settings = self.read_all::<28>(9)?;
        for (i, m) in c.motors.iter().enumerate() {
            let bytes = settings[i];
            let word = |reg: usize| u16::from_le_bytes([bytes[reg - 9], bytes[reg - 8]]);
            let offset = m.homing_offset.unsigned_abs() | (u16::from(m.homing_offset < 0) << 11);
            let (torque, current) = match i {
                1 | 2 => (2000, 4200),
                5 => (500, 400),
                _ => (1500, 1500),
            };
            if word(9) > m.range_min
                || word(11) < m.range_max
                || word(11) > 4095
                || word(31) != offset
                || bytes[33 - 9] != 0
                || !(1..=torque).contains(&word(16))
                || !(1..=current).contains(&word(28))
                || !(1..=25).contains(&bytes[36 - 9])
            {
                return Err(invalid("servo EEPROM conflicts with commissioning profile"));
            }
        }
        let now = c.hold_targets(self.raw()?)?;
        check()?;
        self.goals(now.map(Some))?;
        let goals = if self.calibration_reads {
            self.read_calibration::<2>(42, true)?
        } else {
            self.read_all::<2>(42)?
        };
        if goals.map(u16::from_le_bytes) != now {
            return Err(invalid("hold goals not confirmed"));
        }
        // Do not energize against a stale goal after delayed setup reads.
        if self.calibration_reads {
            let fresh = self
                .read_calibration::<2>(56, true)?
                .map(u16::from_le_bytes);
            c.hold_targets(fresh)?;
            if fresh
                .into_iter()
                .zip(now)
                .any(|(v, g)| v.abs_diff(g) > crate::calibration::HOME_STABILITY_TICKS)
            {
                return Err(invalid("Pose changed before torque enable"));
            }
        }
        // A delayed read must not outlive operator consent.
        check()?;
        if let Err(e) = self.set_torque(true) {
            if let Err(off) = self.set_torque(false) {
                return Err(io::Error::other(format!(
                    "{e}. Torque release unconfirmed: {off}"
                )));
            }
            return Err(e);
        }
        self.enabled = Some(c.clone());
        Ok(())
    }
    pub fn command(&mut self, c: &ArmCalibration, goals: [Option<f64>; 6]) -> io::Result<()> {
        if self.enabled.as_ref() != Some(c) {
            return Err(invalid("arm disabled or calibration changed"));
        }
        let positions = self.feedback(c)?;
        let mut ticks = [None; 6];
        for (i, goal) in goals.iter().enumerate() {
            if let Some(target) = goal {
                if (target - positions[i]).abs() > 3.0 {
                    return Err(invalid("arm step exceeds native trial limit"));
                }
                ticks[i] = Some(c.ticks(i, *target)?);
            }
        }
        self.goals(ticks)
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) use tests::simulated_pan;

#[cfg(test)]
mod tests {
    use super::feetech::{packet, validate_reply};
    use super::*;
    #[cfg(target_os = "linux")]
    use std::io::{Read, Write};
    #[cfg(target_os = "linux")]
    pub(crate) fn simulated_pan(
        stop: u16,
        missing_goal: bool,
        torque: bool,
    ) -> (Arm, std::thread::JoinHandle<Vec<u16>>) {
        let (mut source, port) = pair();
        let mut pose = [2047; 6];
        pose[1] = 3800;
        let cal = ArmCalibration::from_fixture(Side::Left, pose, [(1, 4094, 0); 6]).unwrap();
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
                            pose[i] = if i == 0 { goal.min(stop) } else { goal };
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
                    69 => 5,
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
    fn pair() -> (File, File) {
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
                if id == 2 && pending.first() == Some(&(writes.len(), reg)) {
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
        arm.step(0, 2097).unwrap();
        assert_eq!(arm.raw().unwrap()[0], 2097);
        assert_eq!(arm.current(0).unwrap(), 0);
        arm.verify_step(0, 2097).unwrap();
        arm.step(0, 2047).unwrap();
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
}
