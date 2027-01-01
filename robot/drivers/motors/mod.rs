//! Production Sourccey wiring. No device opens at module initialization.
//! Keep ownership on the motor worker and never auto-enable after reconnect.
use crate::calibration::ArmCalibration;
pub use crate::calibration::Side;
use std::{
    fs::File,
    io::{self, Error, ErrorKind, Read, Write},
    time::Instant,
};
mod base;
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

fn checksum(data: &[u8]) -> u8 {
    !data.iter().copied().fold(0u8, u8::wrapping_add)
}
fn packet(id: u8, op: u8, args: &[u8], buf: &mut [u8; 32]) -> usize {
    let n = args.len();
    buf[..5].copy_from_slice(&[255, 255, id, n as u8 + 2, op]);
    buf[5..5 + n].copy_from_slice(args);
    buf[5 + n] = checksum(&buf[2..5 + n]);
    n + 6
}
fn validate_reply(response: &[u8], id: u8, bytes: usize) -> io::Result<()> {
    if response.len() != bytes + 6
        || response[..5] != [255, 255, id, bytes as u8 + 2, 0]
        || checksum(&response[2..]) != 0
    {
        return Err(invalid("invalid Feetech response, checksum or servo fault"));
    }
    Ok(())
}
fn read_reply(port: &mut File, mut buf: &mut [u8]) -> io::Result<()> {
    let start = Instant::now();
    while !buf.is_empty() {
        if start.elapsed().as_millis() >= 20 {
            return Err(ErrorKind::TimedOut.into());
        }
        match port.read(buf) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(count) => buf = &mut buf[count..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                #[cfg(target_os = "linux")]
                {
                    use std::os::fd::AsRawFd;
                    let mut fd = libc::pollfd {
                        fd: port.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: a single live pollfd, owned port, bounded wait.
                    if unsafe { libc::poll(&mut fd, 1, 2) } < 0 {
                        return Err(Error::last_os_error());
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub struct Arm {
    side: Side,
    port: File,
    enabled: Option<ArmCalibration>,
    homing_reads: bool,
}
impl Arm {
    pub fn open(side: Side) -> io::Result<Self> {
        Ok(Self {
            side,
            port: serial(side)?,
            enabled: None,
            homing_reads: false,
        })
    }
    pub(crate) fn open_for_homing(side: Side) -> io::Result<Self> {
        let mut arm = Self::open(side)?;
        arm.homing_reads = true;
        Ok(arm)
    }
    fn send(&mut self, id: u8, op: u8, args: &[u8]) -> io::Result<()> {
        let mut msg = [0; 32];
        let n = packet(id, op, args, &mut msg);
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: discard stale input before the next transaction.
            if unsafe { libc::tcflush(self.port.as_raw_fd(), libc::TCIFLUSH) } != 0 {
                return Err(Error::last_os_error());
            }
        }
        self.port.write_all(&msg[..n])
    }
    // Feetech SYNC_READ requests each servo in ID order in one bus cycle.
    fn read_all<const N: usize>(&mut self, register: u8) -> io::Result<[[u8; N]; 6]> {
        let first = self.side.first();
        let mut args = [register, N as u8, 0, 0, 0, 0, 0, 0];
        for (i, id) in args[2..].iter_mut().enumerate() {
            *id = first + i as u8;
        }
        self.send(254, 0x82, &args)?;
        let mut data = [0; 6 * 44];
        let mut values = [[0; N]; 6];
        let bytes = &mut data[..6 * (N + 6)];
        match read_reply(&mut self.port, bytes) {
            // Only the stationary, torque-off commissioning path can afford
            // a longer transaction. Never replay a write or a servo fault.
            Err(e) if self.homing_reads && e.kind() == ErrorKind::TimedOut => {
                std::thread::sleep(std::time::Duration::from_millis(5));
                for (i, value) in values.iter_mut().enumerate() {
                    let id = first + i as u8;
                    self.send(id, 2, &[register, N as u8])?;
                    let reply = &mut bytes[..N + 6];
                    read_reply(&mut self.port, reply).map_err(|err| {
                        Error::new(
                            err.kind(),
                            format!("Motor {id}, register {register}: {err}"),
                        )
                    })?;
                    validate_reply(reply, id, N)?;
                    value.copy_from_slice(&reply[5..5 + N]);
                }
                return Ok(values);
            }
            result => result?,
        }
        for (i, reply) in bytes.chunks_exact(N + 6).enumerate() {
            validate_reply(reply, first + i as u8, N)?;
            values[i].copy_from_slice(&reply[5..5 + N]);
        }
        Ok(values)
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
        if self.read_all::<1>(40)? != [[on as u8]; 6] {
            return Err(invalid("torque change unconfirmed"));
        }
        Ok(())
    }
    pub fn release(&mut self) -> io::Result<()> {
        self.enabled = None;
        self.probe()?;
        self.set_torque(false)
    }
    pub fn hold(&mut self) -> io::Result<()> {
        if self.enabled.is_none() {
            return Err(invalid("arm disabled"));
        }
        let now = self.raw()?;
        self.goals(now.map(Some))
    }
    /// Only after local authorization. Refuse stale calibration, wrong mode,
    /// over-permissive protection, and unverified hardware. Never write EEPROM.
    pub fn enable(&mut self, c: &ArmCalibration) -> io::Result<()> {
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
        let now = self.raw()?;
        for (i, v) in now.iter().enumerate() {
            c.position(i, *v)?;
        }
        self.goals(now.map(Some))?;
        if self.read_all::<2>(42)?.map(u16::from_le_bytes) != now {
            return Err(invalid("hold goals not confirmed"));
        }
        if let Err(e) = self.set_torque(true) {
            let _ = self.set_torque(false);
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

#[cfg(test)]
mod tests {
    use super::*;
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
            let mut singles = 0;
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
                    0x82 if reg == 55 && writes.len() == 4 && !dropped => {
                        dropped = true;
                        continue;
                    }
                    0x82 => {}
                    2 => {
                        singles += 1;
                    }
                    _ => panic!(),
                }
                let ids = if hdr[2] == 254 {
                    &body[3..body.len() - 1]
                } else {
                    &hdr[2..3]
                };
                let mut out = vec![];
                for &id in ids {
                    let mut buf = [0; 32];
                    let size = packet(id, 0, &regs[(id - 1) as usize][reg..reg + n], &mut buf);
                    out.extend_from_slice(&buf[..size]);
                }
                source.write_all(&out).unwrap();
            }
            (writes, singles)
        });
        let mut arm = Arm {
            side: Side::Left,
            port,
            enabled: None,
            homing_reads: true,
        };
        let old = [(1, 4094, 0); 6];
        let mut new = old;
        new[1] = (53, 3800, -443);
        arm.check_home_settings(old, new).unwrap();
        arm.write_home(old, new, &mut || Ok(())).unwrap();
        assert_eq!(arm.envelope().unwrap(), new);
        arm.write_home(new, new, &mut || Ok(())).unwrap();
        drop(arm);
        let (writes, singles) = peer.join().unwrap();
        assert_eq!(writes, [55, 31, 9, 55]);
        assert!(singles >= 6);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn missing_homing_reply_falls_back_to_individual_reads_only() {
        let (mut source, port) = pair();
        let peer = std::thread::spawn(move || {
            let mut group = [0; 14];
            source.read_exact(&mut group).unwrap();
            assert_eq!(&group[4..7], &[0x82, 55, 1]);
            // Drop the group response entirely. Only READ_DATA may follow.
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
            homing_reads: true,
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
