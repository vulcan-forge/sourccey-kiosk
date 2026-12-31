//! Bounded exports of dequeued raw V4L2 buffers. Only the capture owner
//! issues QBUF. A busy encoder cannot starve USB of the last two buffers.
use std::sync::Arc;

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
use linux::Mapping;
#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
type Mapping = Vec<u8>;

#[derive(Clone)]
pub(crate) struct Lease(Arc<Mapping>);

impl Lease {
    #[cfg(all(test, not(all(target_os = "linux", target_pointer_width = "64"))))]
    pub(crate) fn synthetic(pixels: Arc<Vec<u8>>) -> Self {
        Self(pixels)
    }
    // No slice can escape the CPU synchronization window.
    pub(crate) fn read(&self, consume: impl FnOnce(&[u8]) -> bool) -> bool {
        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        {
            self.0.read(consume)
        }
        #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
        {
            consume(&self.0)
        }
    }
}

#[cfg(any(test, all(target_os = "linux", target_pointer_width = "64")))]
pub(super) struct Pool<T> {
    entries: Vec<(Arc<T>, bool)>,
    held: usize,
}

#[cfg(any(test, all(target_os = "linux", target_pointer_width = "64")))]
impl<T> Pool<T> {
    fn new(values: Vec<T>) -> Option<Self> {
        (4..=8).contains(&values.len()).then(|| Self {
            entries: values.into_iter().map(|v| (Arc::new(v), false)).collect(),
            held: 0,
        })
    }

    fn take(&mut self, index: usize) -> Option<Arc<T>> {
        if self.held >= self.entries.len() - 2 {
            return None;
        }
        let (mapping, held) = self.entries.get_mut(index)?;
        if *held {
            return None;
        }
        *held = true;
        self.held += 1;
        Some(mapping.clone())
    }

    pub(super) fn reclaim(
        &mut self,
        mut queue: impl FnMut(u32, &T) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        for (index, (mapping, held)) in self.entries.iter_mut().enumerate() {
            // get_mut requires all encoder, slot and pending references
            // to have gone away. Never poll or wait on a worker.
            if *held && Arc::get_mut(mapping).is_some() {
                queue(index as u32, mapping)?;
                *held = false;
                self.held -= 1;
            }
        }
        Ok(())
    }
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod linux {
    use super::super::{v4l2, yuyv::SIZE};
    use super::{Lease, Pool};
    use std::{
        io,
        os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        ptr::NonNull,
        sync::atomic::{AtomicBool, Ordering},
    };

    #[repr(C)]
    #[derive(Default)]
    struct Export {
        kind: u32,
        index: u32,
        plane: u32,
        flags: u32,
        fd: i32,
        reserved: [u32; 11],
    }
    const _: () = assert!(std::mem::size_of::<Export>() == 64);

    pub(crate) struct Mapping {
        fd: OwnedFd,
        ptr: NonNull<u8>,
        failed: AtomicBool,
    }

    // SAFETY: an exported mapping remains alive through its OwnedFd and
    // Arc until the last lease drops. The only CPU view is read-only,
    // bracketed by dma-buf sync, after dequeue and before sole-owner QBUF.
    unsafe impl Send for Mapping {}
    unsafe impl Sync for Mapping {}

    impl Drop for Mapping {
        fn drop(&mut self) {
            unsafe {
                libc::munmap(self.ptr.as_ptr().cast(), SIZE);
            }
        }
    }
    impl Mapping {
        fn export(video: RawFd, index: u32) -> io::Result<Self> {
            let mut request = Export {
                kind: 1,
                index,
                flags: libc::O_CLOEXEC as u32,
                fd: -1,
                ..Default::default()
            };
            v4l2::call(video, 16, &mut request)?;
            if request.fd < 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // Successful EXPBUF transfers a fresh descriptor to the caller.
            let fd = unsafe { OwnedFd::from_raw_fd(request.fd) };
            let addr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    SIZE,
                    libc::PROT_READ,
                    libc::MAP_SHARED,
                    fd.as_raw_fd(),
                    0,
                )
            };
            if addr == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let Some(ptr) = NonNull::new(addr.cast::<u8>()) else {
                unsafe {
                    libc::munmap(addr, SIZE);
                }
                return Err(io::ErrorKind::InvalidData.into());
            };
            Ok(Self {
                fd,
                ptr,
                failed: AtomicBool::new(false),
            })
        }

        fn sync(&self, flags: u64) -> bool {
            // DMA_BUF_IOCTL_SYNC = _IOW('b', 0, __u64). Retry transient
            // failures only within a bounded interval on the encoder worker.
            for _ in 0..16 {
                if unsafe { libc::ioctl(self.fd.as_raw_fd(), 0x40086200 as _, &flags) } == 0 {
                    return true;
                }
                if !matches!(
                    io::Error::last_os_error().kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    break;
                }
            }
            false
        }

        pub(crate) fn reusable(&self) -> bool {
            !self.failed.load(Ordering::Acquire)
        }

        pub(super) fn read(&self, consume: impl FnOnce(&[u8]) -> bool) -> bool {
            if !self.sync(1) {
                self.failed.store(true, Ordering::Release);
                return false;
            }
            struct End<'a>(&'a Mapping);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    if !self.0.sync(5) {
                        self.0.failed.store(true, Ordering::Release);
                    }
                }
            }
            let guard = End(self);
            // SAFETY: the driver accepted the requested mapping length,
            // DQBUF reported exactly SIZE bytes and a live lease prevents
            // QBUF while the closure borrows this read-only slice.
            let ok = consume(unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), SIZE) });
            drop(guard);
            ok && self.reusable()
        }
    }

    impl Pool<Mapping> {
        pub(crate) fn export(fd: RawFd, count: u32) -> Option<Self> {
            if !(4..=8).contains(&count) {
                return None;
            }
            let mappings = (0..count)
                .map(|index| Mapping::export(fd, index))
                .collect::<io::Result<Vec<_>>>()
                .ok()?;
            Self::new(mappings)
        }

        /// # Safety
        /// The capture owner must have dequeued this index from the
        /// exporting device with exactly SIZE valid bytes. Requeue it
        /// only through reclaim, after all clones of this lease are gone.
        pub(crate) unsafe fn lease(&mut self, index: usize) -> Option<Lease> {
            self.take(index).map(Lease)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_consumers_leave_two_queued_and_only_release_once() {
        assert!(Pool::new(vec![0; 3]).is_none());
        let mut p = Pool::new(vec![1, 2, 3, 4]).unwrap();
        let first = p.take(0).unwrap();
        let worker = first.clone();
        assert!(p.take(0).is_none());
        let second = p.take(1).unwrap();
        assert!(p.take(2).is_none());
        drop(first);
        drop(second);
        let mut queued = Vec::new();
        p.reclaim(|i, _| {
            queued.push(i);
            Ok(())
        })
        .unwrap();
        assert_eq!(queued, [1]);
        assert_eq!(*worker, 1);
        drop(worker);
        assert!(p
            .reclaim(|_, _| Err(std::io::ErrorKind::BrokenPipe.into()))
            .is_err());
        p.reclaim(|i, _| {
            queued.push(i);
            Ok(())
        })
        .unwrap();
        p.reclaim(|_, _| panic!("double QBUF")).unwrap();
        assert_eq!(queued, [1, 0]);
        let held = p.take(2).unwrap();
        drop(p);
        assert_eq!(*held, 3);
    }
}
