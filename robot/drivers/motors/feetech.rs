//! Feetech wire protocol. Runtime control uses a single bounded SYNC_READ.
//! Stationary calibration addresses one motor at a time, with the former
//! Python bus's five retries for communication failures only.
use super::Arm;
use std::{
    fs::File,
    io::{self, Error, ErrorKind, Read, Write},
    time::{Duration, Instant},
};

fn checksum(data: &[u8]) -> u8 {
    !data.iter().copied().fold(0u8, u8::wrapping_add)
}
pub(super) fn packet(id: u8, op: u8, args: &[u8], buf: &mut [u8; 32]) -> usize {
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

    fn receive_one<const N: usize>(&mut self, id: u8) -> io::Result<[u8; N]> {
        let mut reply = [0; 44];
        // Error packets can have status but no register payload.
        read_reply(&mut self.port, &mut reply[..4])?;
        let len = reply[3] as usize + 4;
        if reply[..2] != [255, 255] || !(6..=reply.len()).contains(&len) {
            return Err(Error::new(ErrorKind::InvalidData, "invalid reply header"));
        }
        read_reply(&mut self.port, &mut reply[4..len])?;
        validate_reply(&reply[..len], id, N)?;
        let mut value = [0; N];
        value.copy_from_slice(&reply[5..5 + N]);
        Ok(value)
    }

    fn read_stationary<const N: usize>(&mut self, id: u8, register: u8) -> io::Result<[u8; N]> {
        let mut retries = 5;
        loop {
            self.send(id, 2, &[register, N as u8])
                .map_err(|e| context(id, register, e))?;
            match self.receive_one(id) {
                Err(e)
                    if retries > 0
                        && matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::TimedOut) =>
                {
                    if retries == 5 {
                        eprintln!("{}; retrying stationary read", context(id, register, e));
                    }
                    retries -= 1;
                    // Allow the old transaction to finish before send drains stale input.
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result.map_err(|e| context(id, register, e)),
            }
        }
    }

    // Feetech SYNC_READ requests each servo in ID order in one bus cycle.
    pub(super) fn read_all<const N: usize>(&mut self, register: u8) -> io::Result<[[u8; N]; 6]> {
        let first = self.side.first();
        if self.homing_reads {
            let mut values = [[0; N]; 6];
            for (i, value) in values.iter_mut().enumerate() {
                *value = self.read_stationary(first + i as u8, register)?;
            }
            return Ok(values);
        }
        let mut args = [register, N as u8, 0, 0, 0, 0, 0, 0];
        for (i, id) in args[2..].iter_mut().enumerate() {
            *id = first + i as u8;
        }
        self.send(254, 0x82, &args)?;
        let mut data = [0; 6 * 44];
        let mut values = [[0; N]; 6];
        let bytes = &mut data[..6 * (N + 6)];

        read_reply(&mut self.port, bytes)?;
        for (i, reply) in bytes.chunks_exact(N + 6).enumerate() {
            let id = first + i as u8;
            validate_reply(reply, id, N).map_err(|e| context(id, register, e))?;
            values[i].copy_from_slice(&reply[5..5 + N]);
        }
        Ok(values)
    }
}
