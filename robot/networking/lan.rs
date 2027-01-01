//! Nonblocking, bounded ZeroMQ transport matching Studio's PUSH/PULL worker.
//! libzmq is supplied by Raspberry Pi OS. Each socket lives on a single thread.
use crate::networking::MAX_COMMAND_BYTES;
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    io, ptr,
    sync::{Arc, Mutex},
};

type Handle = *mut c_void;
#[repr(C, align(8))]
struct Message([u8; 64]);

// zmq_pollitem_t uses SOCKET on Windows and an int fd on Unix.
#[repr(C)]
struct PollItem {
    socket: Handle,
    #[cfg(windows)]
    fd: usize,
    #[cfg(not(windows))]
    fd: c_int,
    events: i16,
    revents: i16,
}
// A transport worker can return at most one allocation. It never touches
// the socket, host state or a driver lease, and never waits for the producer.
type Spare = Arc<Mutex<Option<Vec<u8>>>>;
struct Outgoing {
    bytes: Vec<u8>,
    spare: Spare,
}

unsafe extern "C" fn recycle(_: Handle, hint: Handle) {
    // SAFETY: msg_init_data owns this Box after success and calls us once
    // after the last reference is gone (including an unsent msg_close).
    let Outgoing { mut bytes, spare } = *unsafe { Box::from_raw(hint.cast::<Outgoing>()) };
    bytes.clear();
    if let Ok(mut slot) = spare.try_lock() {
        if slot.is_none() {
            *slot = Some(bytes);
        }
    };
}

struct Api {
    poll: unsafe extern "C" fn(*mut PollItem, c_int, std::os::raw::c_long) -> c_int,
    _lib: Library,
    new: unsafe extern "C" fn() -> Handle,
    term: unsafe extern "C" fn(Handle) -> c_int,
    socket: unsafe extern "C" fn(Handle, c_int) -> Handle,
    close: unsafe extern "C" fn(Handle) -> c_int,
    set: unsafe extern "C" fn(Handle, c_int, *const c_void, usize) -> c_int,
    get: unsafe extern "C" fn(Handle, c_int, *mut c_void, *mut usize) -> c_int,
    bind: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    send: unsafe extern "C" fn(Handle, *const c_void, usize, c_int) -> c_int,
    init_data: unsafe extern "C" fn(
        *mut Message,
        Handle,
        usize,
        unsafe extern "C" fn(Handle, Handle),
        Handle,
    ) -> c_int,
    send_msg: unsafe extern "C" fn(*mut Message, Handle, c_int) -> c_int,
    init: unsafe extern "C" fn(*mut Message) -> c_int,
    recv: unsafe extern "C" fn(*mut Message, Handle, c_int) -> c_int,
    data: unsafe extern "C" fn(*mut Message) -> *const u8,
    gets: unsafe extern "C" fn(*const Message, *const c_char) -> *const c_char,
    more: unsafe extern "C" fn(*const Message) -> c_int,
    release: unsafe extern "C" fn(*mut Message) -> c_int,
    errno: unsafe extern "C" fn() -> c_int,
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
}
impl Api {
    fn load() -> io::Result<Self> {
        #[cfg(not(windows))]
        let path = "libzmq.so.5";
        #[cfg(windows)]
        let path = std::env::var("VULCAN_TEST_ZMQ")
            .map_err(|_| io::Error::other("set VULCAN_TEST_ZMQ for Windows fixture tests"))?;
        // SAFETY: the signatures match libzmq 4.x. The table owns the library
        // until after all C resources have been released.
        unsafe {
            let lib = Library::new(path).map_err(io::Error::other)?;
            macro_rules! sym {
                ($s:literal) => {
                    *lib.get(concat!("zmq_", $s, "\0").as_bytes())
                        .map_err(io::Error::other)?
                };
            }
            Ok(Self {
                poll: sym!("poll"),
                new: sym!("ctx_new"),
                term: sym!("ctx_term"),
                socket: sym!("socket"),
                close: sym!("close"),
                set: sym!("setsockopt"),
                get: sym!("getsockopt"),
                bind: sym!("bind"),
                send: sym!("send"),
                init: sym!("msg_init"),
                init_data: sym!("msg_init_data"),
                send_msg: sym!("msg_send"),
                recv: sym!("msg_recv"),
                data: sym!("msg_data"),
                gets: sym!("msg_gets"),
                more: sym!("msg_more"),
                release: sym!("msg_close"),
                errno: sym!("errno"),
                strerror: sym!("strerror"),
                _lib: lib,
            })
        }
    }
    fn error(&self) -> io::Error {
        unsafe {
            let n = (self.errno)();
            if n == 11 || n == 10035 {
                return io::ErrorKind::WouldBlock.into();
            }
            io::Error::other(
                CStr::from_ptr((self.strerror)(n))
                    .to_string_lossy()
                    .to_string(),
            )
        }
    }
}
pub struct Socket {
    api: Api,
    ctx: Handle,
    socket: Handle,
    spare: Option<Spare>,
    draining: bool,
    input: bool,
}
impl Socket {
    pub fn commands(address: &str) -> io::Result<Self> {
        Self::bind(address, true, MAX_COMMAND_BYTES)
    }
    pub fn observations(address: &str) -> io::Result<Self> {
        Self::bind(address, false, 0)
    }
    pub fn preview(address: &str) -> io::Result<Self> {
        Self::bind(address, true, 416)
    }
    fn bind(address: &str, input: bool, max_bytes: usize) -> io::Result<Self> {
        let url = CString::new(address)?;
        let api = Api::load()?;
        unsafe {
            let ctx = (api.new)();
            if ctx.is_null() {
                return Err(api.error());
            }
            let mut s = Self {
                api,
                ctx,
                socket: ptr::null_mut(),
                spare: None,
                draining: false,
                input,
            };
            s.socket = (s.api.socket)(ctx, if input { 7 } else { 8 });
            if s.socket.is_null() {
                return Err(s.api.error());
            }
            for (key, value) in [(17, 0i32), (23, 1), (24, 4), (39, 1)] {
                // linger, snd/rcv HWM, immediate
                if (s.api.set)(s.socket, key, ptr::from_ref(&value).cast(), 4) != 0 {
                    return Err(s.api.error());
                }
            }
            let size = max_bytes as i64;
            if input && (s.api.set)(s.socket, 22, ptr::from_ref(&size).cast(), 8) != 0 {
                return Err(s.api.error());
            }
            if (s.api.bind)(s.socket, url.as_ptr()) != 0 {
                return Err(s.api.error());
            }
            Ok(s)
        }
    }
    /// Avoid building multi-camera packets while disconnected or backpressured.
    pub fn writable(&self) -> io::Result<bool> {
        let mut events = 0i32;
        let mut size = std::mem::size_of_val(&events);
        // ZMQ_EVENTS is a 32-bit mask, ZMQ_POLLOUT is bit 1.
        if unsafe {
            (self.api.get)(
                self.socket,
                15,
                ptr::from_mut(&mut events).cast(),
                &mut size,
            )
        } != 0
        {
            return Err(self.api.error());
        }
        Ok(events & 2 != 0)
    }
    /// Only on the observation worker. Wake on a completed peer handshake,
    /// without busy-polling or waiting for the next scheduled video frame.
    pub fn wait_writable(&self, ms: u16) -> io::Result<bool> {
        assert!(!self.input);
        let mut item = PollItem {
            socket: self.socket,
            fd: 0,
            events: 2,
            revents: 0,
        };
        // SAFETY: one initialized item, owned socket and finite timeout.
        if unsafe { (self.api.poll)(&mut item, 1, ms.into()) } < 0 {
            // A signal may interrupt poll. Check readiness without retrying.
            return self.writable();
        }
        Ok(item.revents & 2 != 0)
    }
    pub fn send(&self, data: &[u8]) -> io::Result<bool> {
        assert!(!self.input);
        let n = unsafe { (self.api.send)(self.socket, data.as_ptr().cast(), data.len(), 1) };
        if n >= 0 {
            return Ok(true);
        }
        let e = self.api.error();
        if e.kind() == io::ErrorKind::WouldBlock {
            Ok(false)
        } else {
            Err(e)
        }
    }
    /// Transfer the already encoded protocol-3 packet directly to libzmq.
    /// The caller can immediately reuse the replacement, never the in-flight bytes.
    pub fn send_camera(&mut self, packet: &mut Vec<u8>) -> io::Result<bool> {
        assert!(!self.input);
        if packet.len() < 4096 {
            return self.send(packet);
        }
        let spare = self.spare.get_or_insert_with(Spare::default);
        let available = spare
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .unwrap_or_default();
        let mut outgoing = Box::new(Outgoing {
            bytes: std::mem::replace(packet, available),
            spare: spare.clone(),
        });
        let len = outgoing.bytes.len();
        let data = outgoing.bytes.as_mut_ptr().cast();
        let hint = Box::into_raw(outgoing);
        let mut msg = Message([0; 64]);
        // SAFETY: the allocation stays pinned by the owned Vec. On init failure
        // ownership never transferred. On success always close the message,
        // saving errno first because close can overwrite it.
        unsafe {
            if (self.api.init_data)(&mut msg, data, len, recycle, hint.cast()) != 0 {
                let error = self.api.error();
                *packet = Box::from_raw(hint).bytes;
                return Err(error);
            }
            let result = (self.api.send_msg)(&mut msg, self.socket, 1);
            let error = (result < 0).then(|| self.api.error());
            (self.api.release)(&mut msg);
            match error {
                None => Ok(true),
                Some(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
                Some(e) => Err(e),
            }
        }
    }
    pub fn release_spare(&mut self) {
        self.spare = None;
    }
    /// Never trust a driver id supplied by the payload. Treat multipart
    /// envelopes as one invalid command, including the trailing frame.
    pub fn receive(
        &mut self,
        buf: &mut [u8; MAX_COMMAND_BYTES],
    ) -> io::Result<Option<(usize, std::net::IpAddr)>> {
        assert!(self.input);
        let mut msg = Message([0; 64]);
        unsafe {
            if (self.api.init)(&mut msg) != 0 {
                return Err(self.api.error());
            }
            let n = (self.api.recv)(&mut msg, self.socket, 1);
            let result = if n < 0 {
                let e = self.api.error();
                if e.kind() == io::ErrorKind::WouldBlock {
                    Ok(None)
                } else {
                    Err(e)
                }
            } else {
                let previous = self.draining;
                self.draining = (self.api.more)(&msg) != 0;
                let sender = (self.api.gets)(&msg, c"Peer-Address".as_ptr());
                if previous || self.draining || n == 0 || n as usize > buf.len() || sender.is_null()
                {
                    Ok(None)
                } else if let Some(peer) = CStr::from_ptr(sender)
                    .to_str()
                    .ok()
                    .and_then(|s| s.parse().ok())
                {
                    ptr::copy_nonoverlapping(
                        (self.api.data)(&mut msg),
                        buf.as_mut_ptr(),
                        n as usize,
                    );
                    Ok(Some((n as usize, peer)))
                } else {
                    Ok(None)
                }
            };
            (self.api.release)(&mut msg);
            result
        }
    }
}
#[test]
#[cfg(target_os = "linux")]
fn backpressure_recycles_unsent_camera_storage() {
    let mut socket = Socket::observations("inproc://no-camera-reader").unwrap();
    let mut packet = vec![42; 131072];
    let allocation = packet.as_ptr();
    assert!(!socket.send_camera(&mut packet).unwrap());
    assert!(packet.is_empty());
    let spare = socket.spare.as_ref().unwrap().lock().unwrap();
    let recycled = spare.as_ref().unwrap();
    assert!(recycled.is_empty());
    assert_eq!(recycled.as_ptr(), allocation);
    drop(spare);
    socket.release_spare();
    assert!(socket.spare.is_none());
}

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe {
            if !self.socket.is_null() {
                (self.api.close)(self.socket);
            }
            (self.api.term)(self.ctx);
        }
    }
}

/// A Linux event counter coalesces kiosk and relay notifications. The queue
/// owns the data. No signal is lost between the queue check and entering poll.
#[cfg(target_os = "linux")]
pub mod wake {
    use super::*;
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd},
        sync::Arc,
    };
    #[derive(Clone)]
    pub struct Wake(Arc<File>);
    impl Wake {
        pub fn new() -> io::Result<Self> {
            // SAFETY: create one nonblocking descriptor owned by File.
            let raw = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(Arc::new(unsafe { File::from_raw_fd(raw) })))
        }
        pub fn notify(&self) {
            // EAGAIN means a wake is already pending. Even a missed wake is
            // bounded by the next hardware tick or earlier lease deadline.
            let _ = self.0.as_ref().write_all(&1u64.to_ne_bytes());
        }
        pub fn wait(&self, commands: Option<&Socket>, timeout: u16) -> io::Result<()> {
            if timeout == 0 {
                return Ok(());
            }
            let fd = self.0.as_raw_fd();
            let result = if let Some(s) = commands {
                debug_assert!(s.input);
                let mut items = [
                    PollItem {
                        socket: s.socket,
                        fd: 0,
                        events: 1,
                        revents: 0,
                    },
                    PollItem {
                        socket: ptr::null_mut(),
                        fd,
                        events: 1,
                        revents: 0,
                    },
                ];
                // SAFETY: both descriptors stay live and neither changes owner.
                let n = unsafe { (s.api.poll)(items.as_mut_ptr(), 2, timeout.into()) };
                if n < 0 && unsafe { (s.api.errno)() } != libc::EINTR {
                    return Err(s.api.error());
                }
                n > 0 && items[1].revents & 1 != 0
            } else {
                let mut poll = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: the event counter is held for the duration of poll.
                let n = unsafe { libc::poll(&mut poll, 1, timeout.into()) };
                if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return Err(io::Error::last_os_error());
                }
                n > 0
            };
            if result {
                self.0.as_ref().read_exact(&mut [0; 8])?;
            }
            Ok(())
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn pending_notifications_coalesce_with_and_without_lan() {
            let wake = Wake::new().unwrap();
            let cmd = Socket::commands("inproc://control-wake").unwrap();
            for socket in [None, Some(&cmd)] {
                wake.notify();
                wake.clone().notify();
                wake.wait(socket, 100).unwrap();
                assert_eq!(
                    wake.0.as_ref().read(&mut [0; 8]).unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
            }
        }
    }
}
