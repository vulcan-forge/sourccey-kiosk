use std::io;

pub(crate) trait Bus {
    fn read<const N: usize>(&self, addr: u8, reg: u8) -> io::Result<[u8; N]>;
    fn write(&self, addr: u8, bytes: &[u8]) -> io::Result<()>;
}

#[cfg(target_os = "linux")]
pub(crate) use linux::Device;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        os::fd::AsRawFd,
    };
    // Linux i2c-dev UAPI. One ioctl holds the bus over the register
    // selection and repeated start, including when sharing it with the IMU.
    #[repr(C)]
    struct Message {
        address: u16,
        flags: u16,
        len: u16,
        data: *mut u8,
    }
    #[repr(C)]
    struct Transfer {
        msgs: *mut Message,
        nmsgs: u32,
    }

    pub(crate) struct Device(File);
    impl Device {
        pub(crate) fn open() -> io::Result<Self> {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/i2c-1")
                .map(Self)
        }
        fn transfer(&self, msgs: &mut [Message]) -> io::Result<()> {
            let mut transfer = Transfer {
                msgs: msgs.as_mut_ptr(),
                nmsgs: msgs.len() as u32,
            };
            // SAFETY: both buffers and the message array outlive this synchronous ioctl.
            let count = unsafe { libc::ioctl(self.0.as_raw_fd(), 0x0707, &mut transfer) };
            if count < 0 {
                Err(io::Error::last_os_error())
            } else if count as usize != msgs.len() {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "short I2C transaction",
                ))
            } else {
                Ok(())
            }
        }
    }
    impl Bus for Device {
        fn read<const N: usize>(&self, addr: u8, mut reg: u8) -> io::Result<[u8; N]> {
            assert!(N > 0 && N <= 32);
            let mut result = [0; N];
            self.transfer(&mut [
                Message {
                    address: addr.into(),
                    flags: 0,
                    len: 1,
                    data: &mut reg,
                },
                Message {
                    address: addr.into(),
                    flags: 1,
                    len: N as u16,
                    data: result.as_mut_ptr(),
                },
            ])?;
            Ok(result)
        }
        fn write(&self, addr: u8, bytes: &[u8]) -> io::Result<()> {
            assert!(!bytes.is_empty() && bytes.len() <= 32);
            self.transfer(&mut [Message {
                address: addr.into(),
                flags: 0,
                len: bytes.len() as u16,
                data: bytes.as_ptr().cast_mut(),
            }])
        }
    }
}
