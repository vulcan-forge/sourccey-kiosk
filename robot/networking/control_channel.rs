//! Dedicated connector-bound LAN commands. Socket I/O stays on this worker.
//! Only the service's existing single hardware owner may dispatch a command.
use super::{connector::Connector, Action, MAX_COMMAND_BYTES};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream},
    sync::{oneshot, Semaphore},
    time::timeout,
};

const CLIENTS: usize = 8;
const IO: Duration = Duration::from_millis(100);
type Wake = Arc<dyn Fn() + Send + Sync>;
type Receipt = [u8; 13];

struct Pending {
    peer: IpAddr,
    at: Instant,
    received: u64,
    bytes: Vec<u8>,
    result: oneshot::Sender<(Receipt, Vec<u8>)>,
}

pub struct ControlChannel {
    address: SocketAddr,
    queue: Receiver<Pending>,
    shutdown: oneshot::Sender<()>,
}

impl ControlChannel {
    pub fn bind(
        address: SocketAddr,
        connector: &Connector,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let profile = connector.profile();
        let binding: Arc<str> = ["device", "boot", "revision"]
            .map(|key| profile[key].as_str().unwrap())
            .join(":")
            .into();
        let wake: Wake = Arc::new(wake);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _entered = runtime.enter();
            let socket = TcpSocket::new_v4()?;
            #[cfg(unix)]
            socket.set_reuseaddr(true)?;
            socket.bind(address)?;
            socket.listen(CLIENTS as u32)?
        };
        let address = listener.local_addr()?;
        let (send, queue) = sync_channel(CLIENTS);
        let (shutdown, mut exit) = oneshot::channel();
        thread::Builder::new()
            .name("native-control".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let slots = Arc::new(Semaphore::new(CLIENTS));
                    loop {
                        let connection = tokio::select! {
                            biased;
                            _=&mut exit=>break,
                            result=listener.accept()=>result,
                        };
                        let Ok((socket, peer)) = connection else {
                            break;
                        };
                        if !matches!(peer.ip(),IpAddr::V4(ip) if ip.is_private() || ip.is_loopback()){
                            continue;
                        }
                        let Ok(permit) = slots.clone().try_acquire_owned() else {
                            continue;
                        };
                        let (send, binding, wake) = (send.clone(), binding.clone(), wake.clone());
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _ = serve(socket, peer.ip(), &binding, send, wake).await;
                        });
                    }
                });
            })?;
        Ok(Self {
            address,
            queue,
            shutdown,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub fn available(&self) -> bool {
        !self.shutdown.is_closed()
    }

    /// One nonblocking dispatch at a time. Recheck freshness, binding,
    /// replay ID, local grants, readiness and ownership on the hardware thread.
    pub fn dispatch(
        &self,
        connector: &mut Connector,
        mut accept: impl FnMut(&Action, IpAddr, u64) -> bool,
    ) {
        for _ in 0..4 {
            let Ok(item) = self.queue.try_recv() else {
                break;
            };
            if item.result.is_closed() || item.at.elapsed() >= IO {
                continue;
            }
            let now = wall();
            let mut stop = false;
            let ok = connector.receive(&item.bytes, now).is_ok_and(|command| {
                stop = command.stop;
                accept(&command, item.peer, now)
            });
            let mut ack = [0; 13];
            ack[0] = u8::from(ok);
            ack[1..9].copy_from_slice(&item.received.to_be_bytes());
            ack[9..].copy_from_slice(
                &(item.at.elapsed().as_micros().min(u32::MAX as u128) as u32).to_be_bytes(),
            );
            let _ = item.result.send((ack, item.bytes));
            if stop {
                break;
            }
        }
    }
}

fn wall() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

async fn serve(
    mut socket: TcpStream,
    peer: IpAddr,
    binding: &str,
    send: SyncSender<Pending>,
    wake: Wake,
) -> io::Result<()> {
    socket.set_nodelay(true)?;
    let mut bytes = Vec::with_capacity(512);
    timeout(Duration::from_millis(750), async {
        if usize::from(socket.read_u16().await?) != binding.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        bytes.resize(binding.len(), 0);
        socket.read_exact(&mut bytes).await?;
        if bytes != binding.as_bytes() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        socket.write_u8(1).await
    })
    .await??;
    loop {
        // Stay asleep between commands. A partial length or body cannot
        // hold the hardware thread, another connection or a motion lease.
        let first = socket.read_u8().await?;
        timeout(IO, async {
            let size = u16::from_be_bytes([first, socket.read_u8().await?]) as usize;
            if !(1..=MAX_COMMAND_BYTES).contains(&size) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            bytes.resize(size, 0);
            socket.read_exact(&mut bytes).await.map(|_| ())
        })
        .await??;
        let (result, answer) = oneshot::channel();
        let pending = Pending {
            peer,
            at: Instant::now(),
            received: wall(),
            bytes,
            result,
        };
        send.try_send(pending)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        wake();
        let (ack, buffer) = timeout(IO, answer)
            .await?
            .map_err(|_| io::ErrorKind::TimedOut)?;
        bytes = buffer;
        timeout(IO, socket.write_all(&ack)).await??;
    }
}
