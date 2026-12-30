//! LD19 framing, checksum recovery and one bounded revolution.
#![cfg(any(target_os = "linux", test))]
use serde_json::{json, Value};

fn crc(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |mut sum, &byte| {
        sum ^= byte;
        for _ in 0..8 {
            sum = if sum & 128 == 0 {
                sum << 1
            } else {
                (sum << 1) ^ 0x4d
            };
        }
        sum
    })
}

#[derive(Default)]
pub(crate) struct Receiver {
    pending: Vec<u8>,
    previous: Option<f64>,
    points: Vec<(f64, f64, u8)>,
    sync: bool,
    speed: u64,
    count: u64,
}
impl Receiver {
    // Retain at most 46 bytes of fragmented input, even after noise.
    pub(crate) fn feed(&mut self, data: &[u8]) -> Option<Value> {
        let mut scan = None;
        for &byte in data {
            if self.pending.is_empty() && byte != 0x54 {
                continue;
            }
            self.pending.push(byte);
            if self.pending.len() == 2 && byte != 0x2c {
                self.pending.truncate(usize::from(byte == 0x54));
            }
            if self.pending.len() != 47 {
                continue;
            }
            if crc(&self.pending[..46]) != self.pending[46] {
                let skip = 1 + self.pending[1..]
                    .windows(2)
                    .position(|pair| pair == [0x54, 0x2c])
                    .unwrap_or(if byte == 0x54 { 45 } else { 46 });
                self.pending.drain(..skip);
                continue;
            }
            let word = |i: usize| u16::from_le_bytes([self.pending[i], self.pending[i + 1]]);
            let (start, end) = (word(4) as i32, word(42) as i32);
            let span = (end - start).rem_euclid(36000);
            if start > 36000 || end > 36000 || span > 18000 || word(2) == 0 {
                self.pending.clear();
                continue;
            }
            for i in 0..12 {
                let angle = ((start as f64 + span as f64 * i as f64 / 11.) % 36000.) / 100.;
                if self.previous.is_some_and(|p| angle < p - 180.) {
                    if self.sync && self.points.len() >= 100 && self.count > 0 {
                        scan = Some(
                            json!({"timestamp_ns":crate::telemetry::timestamp_ns(),"sensor_timestamp_ms":word(44),
                           "rotation_hz":(self.speed as f64/self.count as f64/360.*1000.).round()/1000.,"points":self.points}),
                        );
                    }
                    self.sync = true;
                    self.points.clear();
                    self.speed = 0;
                    self.count = 0;
                }
                if self.sync && self.points.len() < 720 {
                    self.points.push((
                        (angle * 1000.).round() / 1000.,
                        word(6 + i * 3) as f64 / 1000.,
                        self.pending[8 + i * 3],
                    ));
                }
                self.previous = Some(angle);
            }
            if self.sync {
                self.speed += word(2) as u64;
                self.count += 1;
            }
            self.pending.clear();
        }
        scan
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod serial {
    use std::{
        fs::{File, OpenOptions},
        io::{self, Read},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    };
    pub(crate) fn open() -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open("/dev/lidarFront")?;
        let fd = file.as_raw_fd();
        // SAFETY: fd is live and the termios buffer is initialized before use.
        unsafe {
            let mut attrs = std::mem::MaybeUninit::<libc::termios>::uninit();
            if libc::tcgetattr(fd, attrs.as_mut_ptr()) < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut t = attrs.assume_init();
            libc::cfmakeraw(&mut t);
            t.c_cflag &= !(libc::CSTOPB | libc::CRTSCTS);
            t.c_cflag |= libc::CLOCAL | libc::CREAD;
            t.c_cc[libc::VMIN] = 94;
            t.c_cc[libc::VTIME] = 0;
            if libc::cfsetspeed(&mut t, libc::B230400) < 0
                || libc::tcsetattr(fd, libc::TCSAFLUSH, &t) < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(file)
    }
    pub(crate) fn read(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        let mut fd = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid descriptor with a bounded timeout.
        let ready = unsafe { libc::poll(&mut fd, 1, 100) };
        if ready < 0 {
            return Err(io::Error::last_os_error());
        }
        if ready == 0 {
            return Ok(0);
        }
        if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        match file.read(buffer)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            n => Ok(n),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(step: u16) -> [u8; 47] {
        let mut p = [0; 47];
        p[0] = 0x54;
        p[1] = 0x2c;
        p[2..4].copy_from_slice(&3600u16.to_le_bytes());
        p[4..6].copy_from_slice(&(step * 3000).to_le_bytes());
        p[42..44].copy_from_slice(&(step * 3000 + 2750).to_le_bytes());
        p[6..9].copy_from_slice(&[0xe8, 3, 20]);
        p[46] = crc(&p[..46]);
        p
    }
    #[test]
    fn recovers_crc_noise_fragmented_and_completes_only_full_revolution() {
        let mut rx = Receiver::default();
        rx.feed(&[0x54, 0x54, 0x2c, 3, 4, 5]);
        let mut corrupt = packet(0);
        corrupt[30] ^= 1;
        assert!(rx.feed(&corrupt).is_none());
        for step in (0..12).cycle().take(24) {
            for chunk in packet(step).chunks(3) {
                assert!(rx.feed(chunk).is_none());
            }
        }
        let scan = rx.feed(&packet(0)).unwrap();
        assert_eq!(scan["points"].as_array().unwrap().len(), 144);
        assert_eq!(scan["rotation_hz"], 10.);
        assert_eq!(scan["points"][0], json!([0., 1., 20]));
        for _ in 0..1000 {
            rx.feed(&packet(1));
        }
        assert_eq!(rx.points.len(), 720);
        rx.feed(&[0x54; 4096]);
        assert!(rx.pending.len() < 47);
    }
}
