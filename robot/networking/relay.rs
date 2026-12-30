//! Optional paired Vulcan App transport. All network I/O runs on a dedicated
//! thread. A transport acknowledgement is never a hardware acknowledgement.
#[path = "relay/codec.rs"]
mod codec;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    io::{self, Read},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig, Message},
    MaybeTlsStream, WebSocketStream,
};

const CHANNELS: [&str; 3] = ["actions", "observations", "events"];
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Result<T> = std::result::Result<T, ()>;
struct Credentials {
    host: String,
    robot: String,
    token: String,
}
impl Credentials {
    fn parse(v: &Value) -> Option<Self> {
        let host = v["relay_http_base_url"]
            .as_str()?
            .strip_prefix("https://")?;
        let token = v["device_auth_token"].as_str()?;
        let robot = v["owned_robot_id"].as_str()?;
        if !matches!(
            host,
            "app.vulcanrobotics.ai" | "app.staging.vulcanrobotics.ai"
        ) || v["relay_ws_base_url"] != format!("wss://{host}")
            || v["protocol"] != "vulcan-robot/v1"
            || robot.is_empty()
            || token.is_empty()
            || token.len() > 4096
            || !token.bytes().all(|c| c.is_ascii_graphic())
        {
            return None;
        }
        Some(Self {
            host: host.to_owned(),
            token: token.to_owned(),
            robot: robot.to_owned(),
        })
    }
    fn load() -> Option<Self> {
        let path = std::env::var_os("VULCAN_DEVICE_CREDENTIALS_PATH")?;
        let mut opts = std::fs::File::options();
        opts.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let f = opts.open(path).ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file() || meta.len() > 16384 {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return None;
            }
        }
        Self::parse(&serde_json::from_reader(f.take(16385)).ok()?)
    }
    fn session(&self, v: &Value) -> Option<String> {
        let id = v["session_id"].as_str()?;
        if v["protocol"] != "vulcan-robot/v1"
            || v["status"] != "ready"
            || v["robot_id"] != self.robot
            || v["relay"]["channels"] != json!(CHANNELS)
            || id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        Some(id.to_owned())
    }
    async fn active(&self, http: &reqwest::Client) -> Option<String> {
        let mut response = http
            .get(format!("https://{}/api/v1/robot/session/active", self.host))
            .bearer_auth(&self.token)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if buf.len() + chunk.len() > 16384 {
                return None;
            }
            buf.extend(chunk);
        }
        self.session(&serde_json::from_slice(&buf).ok()?)
    }
    async fn open(&self, id: &str, channel: &str) -> Result<Socket> {
        let mut req = format!(
            "wss://{}/ws/robot/{channel}?session_id={id}&role=robot",
            self.host
        )
        .into_client_request()
        .map_err(|_| ())?;
        req.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", self.token).parse().map_err(|_| ())?,
        );
        let config = WebSocketConfig::default()
            .max_message_size(Some(131072))
            .max_frame_size(Some(131072));
        let (mut s, _) = connect_async_with_config(req, Some(config), true)
            .await
            .map_err(|_| ())?;
        let hello = next(&mut s).await?;
        if hello["type"] != "robot.channel_ready.v1"
            || hello["role"] != "robot"
            || hello["channel"] != channel
            || hello["session_id"] != id
        {
            return Err(());
        }
        Ok(s)
    }
}

#[derive(Default)]
struct Mailbox {
    generation: AtomicU64,
    pending: Mutex<Option<(u64, bool, Vec<u8>)>>,
}
impl Mailbox {
    fn push(&self, id: u64, cmd: (bool, Vec<u8>)) -> bool {
        // Only the network thread may wait here. The control thread uses
        // try_lock and never performs I/O while holding the guard.
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        if id == 0
            || self.generation.load(Ordering::Acquire) != id
            || pending
                .as_ref()
                .is_some_and(|(g, stop, _)| *g == id && *stop)
        {
            return false;
        }
        *pending = Some((id, cmd.0, cmd.1));
        true
    }
    fn take(&self) -> Option<(u64, Vec<u8>)> {
        let (generation, _, raw) = self.pending.try_lock().ok()?.take()?;
        (self.generation.load(Ordering::Acquire) == generation).then_some((generation, raw))
    }
}
struct Frame {
    generation: u64,
    time: u64,
    status: String,
    raw: Vec<u8>,
}
#[derive(Clone)]
pub struct Relay {
    state: Arc<Mailbox>,
    frames: mpsc::Sender<Frame>,
    _running: watch::Sender<()>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
impl Relay {
    pub fn start() -> io::Result<Self> {
        let credentials = Credentials::load()
            .ok_or_else(|| io::Error::other("Missing or invalid hosted pairing"))?;
        let state = Arc::new(Mailbox::default());
        let (frames, mut rx) = mpsc::channel(1);
        let (running, mut close) = watch::channel(());
        let shared = Arc::clone(&state);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("hosted-app".into())
            .spawn(move || {
                rt.block_on(async {
                    tokio::select! {
                      _=close.changed()=>{},
                      _=serve(credentials,&shared,&mut rx)=>{}
                    }
                });
                shared.generation.store(0, Ordering::Release);
            })?;
        Ok(Self {
            state,
            frames,
            _running: running,
        })
    }
    pub fn generation(&self) -> Option<u64> {
        let g = self.state.generation.load(Ordering::Acquire);
        (g != 0).then_some(g)
    }
    pub fn recv(&self) -> Option<(u64, Vec<u8>)> {
        self.state.take()
    }
    pub fn publish(&self, packet: &[u8], telemetry: &Value) {
        if packet.len() > 4 * 1024 * 1024 {
            return;
        }
        let Some(generation) = self.generation() else {
            return;
        };
        let Ok(slot) = self.frames.try_reserve() else {
            return;
        };
        let Some(time) = telemetry["host_time_ms"].as_u64() else {
            return;
        };
        let status = format!(
            r#"{{"type":"robot.status.v1","host_time_ms":{time},"telemetry":{telemetry}}}"#
        );
        if status.len() <= 131072 {
            slot.send(Frame {
                generation,
                time,
                status,
                raw: packet.to_vec(),
            })
        }
    }
}

async fn next(s: &mut Socket) -> Result<Value> {
    loop {
        match timeout(Duration::from_secs(15), s.next())
            .await
            .map_err(|_| ())?
            .ok_or(())?
            .map_err(|_| ())?
        {
            Message::Text(t) => return serde_json::from_str(&t).map_err(|_| ()),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return Err(()),
        }
    }
}
async fn send(s: &mut Socket, m: Message) -> Result<()> {
    timeout(Duration::from_millis(500), s.send(m))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
async fn commands(mut s: Socket, id: &str, robot: &str, g: u64, state: &Mailbox) -> Result<()> {
    loop {
        let msg = next(&mut s).await?;
        let reply = if codec::encode(&msg, id, now()).is_some_and(|c| state.push(g, c)) {
            json!({"type":"robot.action_ack.v1","stage":"queued","session_id":id,"robot_id":robot})
        } else {
            json!({"type":"robot.error.v1","error":"invalid_or_stale_request","session_id":id})
        };
        send(&mut s, Message::text(reply.to_string())).await?;
    }
}
async fn events(mut s: Socket, id: &str) -> Result<()> {
    loop {
        let msg = next(&mut s).await?;
        if msg["type"] != "robot.event.v1" || msg["session_id"] != id {
            return Err(());
        }
        let req = msg["event"]["request_id"]
            .as_str()
            .filter(|k| k.len() <= 128)
            .ok_or(())?;
        let reply = json!({"type":"robot.event_result.v1","session_id":id,"result":{"request_id":req,"status":"rejected","detail":"Remote events unavailable on the native host"}});
        send(&mut s, Message::text(reply.to_string())).await?;
    }
}
async fn observations(s: Socket, rx: &mut mpsc::Receiver<Frame>, g: u64) -> Result<()> {
    let (mut sink, mut stream) = s.split();
    let writer = async {
        while let Some(f) = rx.recv().await {
            if f.generation != g || now().abs_diff(f.time) > 500 {
                continue;
            }
            timeout(Duration::from_millis(500), async {
                sink.send(Message::text(f.status)).await?;
                sink.send(Message::Binary(f.raw.into())).await
            })
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        }
        Err(())
    };
    let reader = async {
        while let Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) =
            timeout(Duration::from_secs(15), stream.next()).await
        {}
        Err(())
    };
    tokio::select! {r=writer=>r,r=reader=>r}
}
async fn serve(c: Credentials, state: &Mailbox, rx: &mut mpsc::Receiver<Frame>) {
    let Ok(http) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
    else {
        return;
    };
    let mut g = 0u64;
    let mut previous = String::new();
    loop {
        if let Some(id) = c.active(&http).await.filter(|id| *id != previous) {
            let open = async {
                tokio::try_join!(
                    c.open(&id, CHANNELS[0]),
                    c.open(&id, CHANNELS[1]),
                    c.open(&id, CHANNELS[2])
                )
            };
            if let Ok(Ok((a, o, e))) = timeout(Duration::from_secs(5), open).await {
                previous = id.clone();
                g += 1;
                state.generation.store(g, Ordering::Release);
                tokio::select! {
                  _=commands(a,&id,&c.robot,g,state)=>{},
                  _=observations(o,rx,g)=>{},
                  _=events(e,&id)=>{}
                }
                state.generation.store(0, Ordering::Release);
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn pair() -> (Socket, Socket) {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        (
            Socket::from_raw_socket(MaybeTlsStream::Plain(client), Role::Client, None).await,
            Socket::from_raw_socket(MaybeTlsStream::Plain(server), Role::Server, None).await,
        )
    }
    #[tokio::test(flavor = "current_thread")]
    async fn local_websocket_triplet() {
        let ((a, mut pa), (o, mut po), (e, mut pe)) = tokio::join!(pair(), pair(), pair());
        let state = Arc::new(Mailbox::default());
        state.generation.store(9, Ordering::Release);
        let (frames, mut rx) = mpsc::channel(1);
        let (running, _) = watch::channel(());
        let relay = Relay {
            state: state.clone(),
            frames,
            _running: running,
        };
        let peer = async {
            let time = now();
            relay.publish(&[123, 4], &json!({"host_time_ms":time}));
            assert_eq!(next(&mut po).await.unwrap()["host_time_ms"], time);
            assert_eq!(
                po.next().await.unwrap().unwrap(),
                Message::binary(vec![123, 4])
            );
            let stop = json!({"type":"robot.command.v1","session_id":"s","command":{"expires_at_unix_ms":now()+300,"action":{"stop_motion":true}}});
            send(&mut pa, Message::text(stop.to_string()))
                .await
                .unwrap();
            assert_eq!(next(&mut pa).await.unwrap()["stage"], "queued");
            let (g, bytes) = relay.recv().unwrap();
            assert_eq!(g, 9);
            assert!(
                crate::networking::decode_action(&bytes, now())
                    .unwrap()
                    .stop
            );
            let evt = json!({"type":"robot.event.v1","session_id":"s","event":{"request_id":"q"}});
            send(&mut pe, Message::text(evt.to_string())).await.unwrap();
            assert_eq!(next(&mut pe).await.unwrap()["result"]["status"], "rejected");
        };
        tokio::select! {
            _=commands(a,"s","robot",9,&state)=>panic!("lost commands"),
            _=observations(o,&mut rx,9)=>panic!("lost observations"),
            _=events(e,"s")=>panic!("lost events"),
            r=timeout(Duration::from_secs(3),peer)=>r.unwrap()
        }
    }
    #[test]
    fn rejects_bad_origin_mismatched_device_and_url_injection() {
        let mut v = json!({"relay_http_base_url":"https://app.staging.vulcanrobotics.ai","relay_ws_base_url":"wss://app.staging.vulcanrobotics.ai","device_auth_token":"test","owned_robot_id":"s","protocol":"vulcan-robot/v1"});
        let c = Credentials::parse(&v).unwrap();
        v["relay_http_base_url"] = json!("https://untrusted.invalid");
        assert!(Credentials::parse(&v).is_none());
        let mut session = json!({"protocol":"vulcan-robot/v1","robot_id":"s","relay":{"channels":CHANNELS},"session_id":"abc","status":"ready"});
        assert_eq!(c.session(&session).unwrap(), "abc");
        session["robot_id"] = json!("other");
        assert!(c.session(&session).is_none());
        session["robot_id"] = json!("s");
        session["session_id"] = json!("abc&role=browser");
        assert!(c.session(&session).is_none());
    }
    #[test]
    fn pending_stop_cannot_be_overwritten_or_replayed() {
        let state = Mailbox::default();
        state.generation.store(1, Ordering::Release);
        assert!(state.push(1, (false, vec![0])));
        assert!(state.push(1, (true, vec![1])));
        assert!(!state.push(1, (false, vec![2])));
        assert_eq!(state.take(), Some((1, vec![1])));
        assert!(state.push(1, (false, vec![3])));
        state.generation.store(2, Ordering::Release);
        assert_eq!(state.take(), None);
        assert!(!state.push(1, (true, vec![4])));
    }
}
