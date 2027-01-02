//! Production Sourccey wiring. No device opens at module initialization.
//! Keep ownership on the motor worker and never auto-enable after reconnect.
use crate::calibration::ArmCalibration;
pub use crate::calibration::Side;
use std::{
    fs::File,
    io::{self, Error, ErrorKind},
};
mod base;
#[cfg(target_os = "linux")]
pub mod commissioning;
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

fn checked_positions(words: [[u8; 2]; 6]) -> io::Result<[u16; 6]> {
    let values = words.map(u16::from_le_bytes);
    if values.iter().any(|x| *x > 4095) {
        return Err(invalid("invalid servo position"));
    }
    Ok(values)
}

// Present_Current is unsigned, unlike Present_Speed. Never strip bit 15
// and turn an invalid high sample into a plausible low-current reading.
fn checked_current(id: u8, bytes: [u8; 2]) -> io::Result<u16> {
    let raw = u16::from_le_bytes(bytes);
    if raw & 0x8000 != 0 {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!("Feetech motor {id}, register 69: invalid current {raw}"),
        ));
    }
    Ok(raw)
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
    // After maintenance a single missed grouped read used to remove an
    // arm until restart. Retry only startup timeouts, never a servo fault.
    pub(crate) fn startup_pose(&mut self) -> io::Result<[u16; 6]> {
        for attempt in 0..=2 {
            match self.probe().and_then(|_| self.raw()) {
                Err(e) if e.kind() == ErrorKind::TimedOut && attempt < 2 => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                result => return result,
            }
        }
        unreachable!()
    }
    pub fn probe(&mut self) -> io::Result<[u16; 6]> {
        let result = self.read_all::<2>(3)?.map(u16::from_le_bytes);
        if result != MODEL {
            return Err(invalid("unexpected Sourccey servo models"));
        }
        Ok(result)
    }
    pub(crate) fn raw(&mut self) -> io::Result<[u16; 6]> {
        checked_positions(self.read_all::<2>(56)?)
    }
    pub fn feedback(&mut self, c: &ArmCalibration) -> io::Result<[f64; 6]> {
        self.feedback_with_ticks(c).map(|(_, values)| values)
    }
    // Preserve the same encoder sample for QA diagnostics without extra bus reads.
    pub(crate) fn feedback_with_ticks(
        &mut self,
        c: &ArmCalibration,
    ) -> io::Result<([u16; 6], [f64; 6])> {
        if c.side != self.side {
            return Err(invalid("wrong calibration side"));
        }
        let mut out = [0.; 6];
        let raw = self.raw()?;
        for (i, value) in c.resting_pose(raw).into_iter().enumerate() {
            out[i] = c.position(i, value)?;
        }
        Ok((raw, out))
    }
    pub(crate) fn currents(&mut self) -> io::Result<[u16; 6]> {
        let mut values = [0; 6];
        for (i, word) in self.read_all::<2>(69)?.into_iter().enumerate() {
            values[i] = checked_current(self.side.first() + i as u8, word)?;
        }
        Ok(values)
    }
    fn sweep_acceleration(&mut self) -> io::Result<[u8; 2]> {
        let first = self.side.first();
        Ok([
            self.read_motor::<1>(first + 1, 41, None)?[0],
            self.read_motor::<1>(first + 2, 41, None)?[0],
        ])
    }

    // Register 41 is volatile SRAM on the two STS3250s. Never unlock
    // EEPROM, write a motion command, or change a protection limit here.
    fn set_sweep_acceleration(&mut self, values: [u8; 2]) -> io::Result<()> {
        if self.enabled.is_some() || !self.released()? {
            return Err(invalid(
                "Torque must be off to set calibration acceleration",
            ));
        }
        let first = self.side.first();
        self.send(
            254,
            0x83,
            &[41, 1, first + 1, values[0], first + 2, values[1]],
        )?;
        if self.sweep_acceleration()? != values {
            return Err(invalid("Calibration acceleration readback failed"));
        }
        Ok(())
    }

    pub(crate) fn with_sweep_acceleration(
        &mut self,
        run: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        // SourcceyFollower.configure applies 180 to shoulder_lift and
        // elbow_flex. Scope that setting to this supervised sweep.
        const PYTHON_ACCELERATION: [u8; 2] = [180; 2];
        if !self.calibration_reads || self.enabled.is_some() {
            return Err(invalid("Expected idle calibration port"));
        }
        self.probe()?;
        let saved = self.sweep_acceleration()?;
        if saved == PYTHON_ACCELERATION {
            if !self.released()? {
                return Err(invalid("Torque changed before calibration sweep"));
            }
            return run(self);
        }
        let result = self
            .set_sweep_acceleration(PYTHON_ACCELERATION)
            .and_then(|()| run(self));
        // A missed readback can follow a successful write. Restore on
        // setup failure and on all exits from the powered operation.
        if let Err(restore) = self.set_sweep_acceleration(saved) {
            let cause = result.err().map(|e| format!("{e}. ")).unwrap_or_default();
            return Err(io::Error::other(format!(
                "{cause}Could not restore acceleration: {restore}"
            )));
        }
        result
    }

    /// Turn a measured endpoint into a legal hold/return goal. A raw
    /// encoder can coast past a programmed limit. Never send that sample
    /// as a target or silently clamp an ordinary control command.
    pub(crate) fn calibration_goal(&self, index: usize, raw: u16) -> io::Result<u16> {
        let c = self
            .enabled
            .as_ref()
            .ok_or_else(|| invalid("arm disabled"))?;
        let m = c.motors[index];
        if !self.calibration_reads || raw > 4095 {
            return Err(invalid("Invalid calibration feedback"));
        }
        Ok(raw.clamp(m.range_min, m.range_max))
    }
    pub(crate) fn step(
        &mut self,
        index: usize,
        goal: u16,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(c) = &self.enabled else {
            return Err(invalid("arm disabled"));
        };
        let m = c.motors[index];
        if !self.calibration_reads || goal < m.range_min || goal > m.range_max {
            return Err(invalid("invalid calibration step"));
        }
        let position = self.step_word(index, 56)?;
        if position > 4095 || position.abs_diff(goal) > 110 {
            return Err(invalid("invalid calibration step"));
        }
        let mut targets = [None; 6];
        targets[index] = Some(goal);
        check()?;
        self.goals(targets)
    }
    // Check the same model-specific protection limits before motion and
    // during the read-only commissioning test, against the active frame.
    fn verify_settings(&mut self, frame: crate::calibration::homing::Envelope) -> io::Result<()> {
        let settings = self.read_all::<28>(9)?;
        for (i, (lo, hi, n)) in frame.into_iter().enumerate() {
            let bytes = settings[i];
            let word = |reg: usize| u16::from_le_bytes([bytes[reg - 9], bytes[reg - 8]]);
            let offset = homing::offset_word(n);
            let (torque, current) = match i {
                1 | 2 => (2000, 4200),
                5 => (500, 400),
                _ => (1500, 1500),
            };
            if word(9) > lo
                || word(11) < hi
                || word(11) > 4095
                || word(31) != offset
                || bytes[33 - 9] != 0
                || !(1..=torque).contains(&word(16))
                || !(1..=current).contains(&word(28))
                || !(1..=25).contains(&bytes[36 - 9])
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Feetech motor {}: servo EEPROM conflicts with commissioning profile",
                        self.side.first() + i as u8
                    ),
                ));
            }
        }
        if self.calibration_reads {
            // Read once before torque enable. Do not change the installed
            // controller tune or add register reads to the motion loop.
            let id = self.side.first() + 1;
            let [accel, _, _, t0, t1, v0, v1] = self.read_motor(id, 41, None)?;
            let b = settings[1];
            eprintln!(
                "Shoulder {id} P/I/D {}/{}/{}, dead zones {}/{}, acceleration {accel}, goal time {}, velocity {}",
                b[21 - 9], b[23 - 9], b[22 - 9], b[26 - 9], b[27 - 9],
                u16::from_le_bytes([t0, t1]), u16::from_le_bytes([v0, v1])
            );
        }
        Ok(())
    }

    // Read-only commissioning diagnostic. Exercise the same serial deadlines
    // and register widths as the sweep without sending any actuator command.
    pub(crate) fn check_sweep_feedback(
        &mut self,
        frame: crate::calibration::homing::Envelope,
    ) -> io::Result<()> {
        if self.enabled.is_some() || !self.calibration_reads {
            return Err(invalid("Expected idle calibration port"));
        }
        self.verify_settings(frame)?;
        if self.read_calibration::<1>(40, true)? != [[0]; 6] {
            return Err(invalid("Torque changed during calibration check"));
        }
        self.read_calibration::<2>(42, true)?;
        checked_positions(self.read_calibration::<2>(56, true)?)?;
        for (i, word) in self
            .read_calibration::<2>(69, true)?
            .into_iter()
            .enumerate()
        {
            checked_current(self.side.first() + i as u8, word)?;
        }
        Ok(())
    }
    pub(crate) fn verify_step(&mut self, index: usize, goal: u16) -> io::Result<()> {
        let saved = self.step_word(index, 42)?;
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
    pub(crate) fn enabled(&self) -> bool {
        self.enabled.is_some()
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
        let cal = self
            .enabled
            .as_ref()
            .ok_or_else(|| invalid("arm disabled"))?;
        let now = cal.hold_targets(cal.resting_pose(raw))?;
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
        self.verify_settings(c.envelope())?;
        let first = self.raw()?;
        let now = c.hold_targets(c.resting_pose(first))?;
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
        {
            let fresh = if self.calibration_reads {
                checked_positions(self.read_calibration::<2>(56, true)?)?
            } else {
                self.raw()?
            };
            c.verify_hold_pose(first, fresh)?;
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
pub(crate) use tests::{
    pan_bus, simulated_follower, simulated_lift_arm, simulated_pan, simulated_pan_return,
    FollowerScenario, LiftTrace,
};

#[cfg(test)]
mod tests;
