//! LD19 framing, checksum recovery and one bounded revolution.
#![cfg(any(target_os = "linux", test))]
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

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

// The LD19 reports millimetres and 1/100 degrees. Keep the wire precision
// (millidegrees after interpolation) until a subscriber requests a scan.
#[derive(Clone, Copy)]
struct Point {
    millidegrees: u32,
    millimetres: u16,
    intensity: u8,
}

impl serde::Serialize for Point {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (
            f64::from(self.millidegrees) / 1000.,
            f64::from(self.millimetres) / 1000.,
            self.intensity,
        )
            .serialize(serializer)
    }
}
#[derive(serde::Serialize)]
pub(crate) struct Scan {
    timestamp_ns: u64,
    sensor_timestamp_ms: u16,
    rotation_hz: f64,
    points: Box<[Point]>,
}
impl Scan {
    pub(crate) fn json(&self) -> Value {
        // QA needs indexed point access. Streaming serializes Scan directly.
        serde_json::to_value(self).expect("numeric scan")
    }
}

// Angle numerator, with 11 interpolation intervals per 12-point packet.
const TURN: u32 = 36_000 * 11;
fn angle(start: u32, span: u32, index: usize) -> u32 {
    (start * 11 + span * index as u32) % TURN
}
fn millidegrees(numerator: u32) -> u32 {
    (numerator * 10 + 5) / 11
}

#[derive(Default)]
pub(crate) struct Receiver {
    pending: Vec<u8>,
    previous: Option<u32>,
    points: Vec<Point>,
    sync: bool,
    speed: u64,
    count: u64,
}
impl Receiver {
    // Retain at most 46 bytes of fragmented input, even after noise.
    pub(crate) fn feed(&mut self, data: &[u8]) -> Option<Scan> {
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
                let angle = angle(start as u32, span as u32, i);
                if self.previous.is_some_and(|p| angle + TURN / 2 < p) {
                    if self.sync && self.points.len() >= 100 && self.count > 0 {
                        scan = Some(Scan {
                            timestamp_ns: crate::telemetry::timestamp_ns(),
                            sensor_timestamp_ms: word(44),
                            rotation_hz: (self.speed as f64 / self.count as f64 / 360. * 1000.)
                                .round()
                                / 1000.,
                            points: self.points.as_slice().into(),
                        });
                    }
                    self.sync = true;
                    self.points.clear();
                    self.speed = 0;
                    self.count = 0;
                }
                if self.sync && self.points.len() < 720 {
                    self.points.push(Point {
                        millidegrees: millidegrees(angle),
                        millimetres: word(6 + i * 3),
                        intensity: self.pending[8 + i * 3],
                    });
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
        configure(&file)?;
        Ok(file)
    }
    fn configure(file: &File) -> io::Result<()> {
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
                // This is a receive-only link. TCSAFLUSH first drains output,
                // which can block indefinitely in the CP210x driver even on
                // O_NONBLOCK. Drop only input collected under the old settings.
                || libc::tcsetattr(fd, libc::TCSANOW, &t) < 0
                || libc::tcflush(fd, libc::TCIFLUSH) < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    #[test]
    fn receive_only_setup_flushes_stale_input_then_accepts_new_bytes() {
        use std::{io::Write, os::fd::FromRawFd, ptr};
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty returns two new owned descriptors on success.
        let (mut source, port) = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null()
                ),
                0
            );
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        let mut reader = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(format!("/proc/self/fd/{}", port.as_raw_fd()))
            .unwrap();
        configure(&reader).unwrap();
        source.write_all(&[0x55; 94]).unwrap();
        let mut ready = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: reader remains open for this bounded wait.
        assert_eq!(unsafe { libc::poll(&mut ready, 1, 500) }, 1);
        configure(&reader).unwrap();
        let mut bytes = [0; 188];
        assert_eq!(read(&mut reader, &mut bytes).unwrap(), 0);
        // A nonblocking read can return just one USB-sized fragment.
        source.write_all(&[0x54; 188]).unwrap();
        let mut received = 0;
        for _ in 0..8 {
            let n = read(&mut reader, &mut bytes).unwrap();
            assert!(bytes[..n].iter().all(|&b| b == 0x54));
            received += n;
            if received >= 94 {
                break;
            }
        }
        assert!(received >= 94);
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
pub(crate) fn fixture() -> Scan {
    Scan {
        timestamp_ns: 1,
        sensor_timestamp_ms: 0,
        rotation_hz: 10.,
        points: Box::new([Point {
            millidegrees: 1000,
            millimetres: 2000,
            intensity: 3,
        }]),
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
        let scan = rx.feed(&packet(0)).unwrap().json();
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
    #[test]
    fn compact_points_preserve_protocol_rounding() {
        for n in 0..TURN {
            let original = (f64::from(n) / 11. / 100. * 1000.).round() as u32;
            assert_eq!(millidegrees(n), original);
        }
        assert_eq!(angle(35999, 2, 11), 11);
        assert_eq!(angle(36000, 2, 0), 0);
        let p = Point {
            millidegrees: 12345,
            millimetres: 65535,
            intensity: 255,
        };
        let scan = Scan {
            timestamp_ns: 11,
            sensor_timestamp_ms: 23,
            rotation_hz: 10.,
            points: vec![p; 720].into_boxed_slice(),
        };
        let json = scan.json();
        assert_eq!(json["points"][719], json!([12.345, 65.535, 255]));
        let json_bytes =
            json["points"].as_array().unwrap().len() * 4 * std::mem::size_of::<Value>();
        let compact_bytes = std::mem::size_of_val(&*scan.points);
        eprintln!(
            "720 cached LiDAR points: {json_bytes} JSON value bytes, {compact_bytes} compact bytes"
        );
        assert!(compact_bytes * 10 <= json_bytes);
    }
}
