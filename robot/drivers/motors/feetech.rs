//! Feetech wire protocol. Runtime control uses a single bounded SYNC_READ.
//! Calibration addresses one motor at a time with up to five retries.
//! Powered samples share a single deadline across all motors and attempts.
use super::Arm;
use std::{
    fs::File,
    io::{self, Error, ErrorKind, Read, Write},
    time::{Duration, Instant},
};

fn checksum(data: &[u8]) -> u8 {
    !data.iter().copied().fold(0u8, u8::wrapping_add)
}
pub(super) fn packet(id: u8, op: u8, args: &[u8], buf: &mut [u8]) -> usize {
    let n = args.len();
    buf[..5].copy_from_slice(&[255, 255, id, n as u8 + 2, op]);
    buf[5..5 + n].copy_from_slice(args);
    buf[5 + n] = checksum(&buf[2..5 + n]);
    n + 6
}

pub(super) fn validate_reply(response: &[u8], id: u8, bytes: usize) -> io::Result<()> {
    let reason = if response.len() < 6 || response[..2] != [255, 255] {
        "invalid header"
    } else if response[3] as usize + 4 != response.len() {
        "invalid frame length"
    } else if checksum(&response[2..]) != 0 {
        "checksum mismatch"
    } else if response[2] != id {
        "unexpected motor ID"
    } else if response[4] != 0 {
        // Only a valid packet from the requested motor can report a fault.
        return Err(Error::other(format!("servo fault 0x{:02X}", response[4])));
    } else if response.len() != bytes + 6 {
        "unexpected payload length"
    } else {
        return Ok(());
    };
    Err(Error::new(ErrorKind::InvalidData, reason))
}

fn context(id: u8, register: u8, err: Error) -> Error {
    Error::new(
        err.kind(),
        format!("Feetech motor {id}, register {register}: {err}"),
    )
}

const READ_TIMEOUT: Duration = Duration::from_millis(20);
const POWERED_ATTEMPT: Duration = Duration::from_millis(6);

fn read_reply(port: &mut File, mut buf: &mut [u8], deadline: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        if Instant::now() >= deadline {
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
                    let ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .clamp(1, 2) as i32;
                    // SAFETY: a single live pollfd, owned port, bounded wait.
                    if unsafe { libc::poll(&mut fd, 1, ms) } < 0 {
                        return Err(Error::last_os_error());
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Arm {
    pub(super) fn send(&mut self, id: u8, op: u8, args: &[u8]) -> io::Result<()> {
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

    fn receive_one<const N: usize>(&mut self, id: u8, deadline: Instant) -> io::Result<[u8; N]> {
        let mut reply = [0; 44];
        // Error packets can have status but no register payload.
        read_reply(&mut self.port, &mut reply[..4], deadline)?;
        let len = reply[3] as usize + 4;
        if reply[..2] != [255, 255] || !(6..=reply.len()).contains(&len) {
            return Err(Error::new(ErrorKind::InvalidData, "invalid reply header"));
        }
        read_reply(&mut self.port, &mut reply[4..len], deadline)?;
        validate_reply(&reply[..len], id, N)?;
        let mut value = [0; N];
        value.copy_from_slice(&reply[5..5 + N]);
        Ok(value)
    }

    fn read_motor<const N: usize>(
        &mut self,
        id: u8,
        register: u8,
        budget: Option<Instant>,
    ) -> io::Result<[u8; N]> {
        let mut retries = 5;
        loop {
            let now = Instant::now();
            if budget.is_some_and(|end| now >= end) {
                return Err(context(
                    id,
                    register,
                    Error::new(ErrorKind::TimedOut, "powered sample timed out"),
                ));
            }
            let deadline = match budget {
                Some(end) => end.min(now + POWERED_ATTEMPT),
                None => now + READ_TIMEOUT,
            };
            self.send(id, 2, &[register, N as u8])
                .map_err(|e| context(id, register, e))?;
            match self.receive_one(id, deadline) {
                Err(e)
                    if retries > 0
                        && matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::TimedOut) =>
                {
                    let pause = Duration::from_millis(if budget.is_some() { 2 } else { 5 });
                    if budget.is_some_and(|end| Instant::now() + pause >= end) {
                        return Err(context(id, register, e));
                    }
                    if retries == 5 {
                        let phase = if budget.is_some() {
                            "powered"
                        } else {
                            "stationary"
                        };
                        eprintln!("{}; retrying {phase} read", context(id, register, e));
                    }
                    retries -= 1;
                    // Only repeat READ_DATA for the same ID and register.
                    // Allow stale traffic to settle before send flushes input.
                    std::thread::sleep(pause);
                }
                result => return result.map_err(|e| context(id, register, e)),
            }
        }
    }

    pub(super) fn read_calibration<const N: usize>(
        &mut self,
        register: u8,
        powered: bool,
    ) -> io::Result<[[u8; N]; 6]> {
        let budget = powered.then(|| Instant::now() + READ_TIMEOUT);
        let first = self.side.first();
        let mut values = [[0; N]; 6];
        for (i, value) in values.iter_mut().enumerate() {
            let id = first + i as u8;
            *value = self.read_motor(id, register, budget)?;
            if budget.is_some_and(|end| Instant::now() >= end) {
                return Err(context(
                    id,
                    register,
                    Error::new(ErrorKind::TimedOut, "powered sample timed out"),
                ));
            }
        }
        Ok(values)
    }

    pub(super) fn read_all<const N: usize>(&mut self, register: u8) -> io::Result<[[u8; N]; 6]> {
        if self.calibration_reads {
            return self.read_calibration(register, self.enabled.is_some());
        }
        let first = self.side.first();
        let mut args = [register, N as u8, 0, 0, 0, 0, 0, 0];
        for (i, id) in args[2..].iter_mut().enumerate() {
            *id = first + i as u8;
        }
        self.send(254, 0x82, &args)?;
        let mut data = [0; 6 * 44];
        let mut values = [[0; N]; 6];
        let bytes = &mut data[..6 * (N + 6)];

        read_reply(&mut self.port, bytes, Instant::now() + READ_TIMEOUT)?;
        for (i, reply) in bytes.chunks_exact(N + 6).enumerate() {
            let id = first + i as u8;
            validate_reply(reply, id, N).map_err(|e| context(id, register, e))?;
            values[i].copy_from_slice(&reply[5..5 + N]);
        }
        Ok(values)
    }
}
