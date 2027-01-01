//! Run on a development machine with Studio's Python bridge environment.
use sourccey_host::{
    lan::Socket,
    networking::{connector::Connector, encode_observation, MAX_COMMAND_BYTES},
};
use std::{
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};
#[test]
#[ignore = "requires Studio bridge and libzmq"]
fn studio_real_sockets() {
    let bind = |open: fn(&str) -> std::io::Result<Socket>| {
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("tcp://{}", listen.local_addr().unwrap());
        drop(listen);
        (open(&addr).unwrap(), addr)
    };
    let (mut rx, cmd) = bind(Socket::commands);
    let (tx, obs) = bind(Socket::observations);
    let mut client = Command::new(std::env::var_os("STUDIO_PYTHON").unwrap())
        .args([
            "-B",
            "-c",
            r#"
import sys, zmq, json
from connector import negotiate
sys.path.insert(0, 'robot-protocol')
import sourccey_pb2 as p
from robot_control import MotionControls
ctx = zmq.Context()
with ctx.socket(zmq.PUSH) as push,ctx.socket(zmq.PULL) as pull:
    push.linger=1000
    pull.rcvtimeo=5000
    push.connect(sys.argv[1])
    pull.connect(sys.argv[2])
    frame=p.SourcceyRobotState.FromString(pull.recv())
    assert frame.protocol_version==3 and frame.base_position.z_pos == -37.5
    motion=MotionControls(p,lambda:1.)
    data=json.loads(frame.telemetry_json)
    session={"commands":push,"last_packet":1.,"observation":{"telemetry":data},"device_id":"test-01"}
    negotiate(session,data)
    assert data["capabilities"]["base_ready"] and not data["capabilities"]["lift_ready"]
    motion._send(session,{"x.vel":0.5,"y.vel":0.0,"theta.vel":0.0})
    motion._send(session,{"stop_motion":True})
ctx.term()
"#,
            &cmd,
            &obs,
        ])
        .current_dir(std::env::var_os("STUDIO_BRIDGE").unwrap())
        .spawn()
        .unwrap();
    let mut connector = Connector::new("test-01", "test-boot").unwrap();
    let mut data = Vec::new();
    let mut state = [None; 16];
    state[12] = Some(-37.5);
    encode_observation(
        &mut data,
        &state,
        &[],
        &serde_json::json!({"host_time_ms":1000,"schema_version":1,
        "capabilities":{"connector":connector.profile(),"base_ready":true,"lift_ready":true,"stop_motion":true,"command_expiry":true},
        "control":{"actions_enabled":true,"studio_parts":["base"]}}),
        false,
    )
    .unwrap();
    let start = Instant::now();
    let mut buffer = [0; MAX_COMMAND_BYTES];
    let mut received = 0;
    let mut sent = false;
    while received < 2 && start.elapsed() < Duration::from_secs(7) {
        if !sent && tx.wait_writable(64).unwrap() {
            sent = tx.send(&data).unwrap()
        }
        if let Some((count, peer)) = rx.receive(&mut buffer).unwrap() {
            assert!(peer.is_loopback());
            let message = connector.receive(&buffer[..count], 1000).unwrap();
            if received == 0 {
                assert!(connector.receive(&buffer[..count], 1001).is_err());
                assert_eq!(message.values[13], Some(0.5))
            } else {
                assert!(message.stop)
            }
            received += 1;
        }
        thread::sleep(Duration::from_millis(1));
    }
    assert!(client.wait().unwrap().success());
    assert_eq!(received, 2);
}

/// Real transport, synthetic data only. Refill the caller buffer immediately
/// so an early return of an in-flight allocation corrupts the received bytes.
#[test]
#[ignore = "requires Python with pyzmq and libzmq"]
fn camera_packet_ownership() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    drop(listener);
    let mut socket = Socket::observations(&address).unwrap();
    let mut packet = vec![0; 131072];
    assert!(!socket.send_camera(&mut packet).unwrap());
    assert!(packet.is_empty());
    let mut reader = Command::new(std::env::var_os("STUDIO_PYTHON").unwrap())
        .args([
            "-B",
            "-c",
            r#"
import zmq,sys
with zmq.Context() as ctx, ctx.socket(zmq.PULL) as peer:
    peer.rcvtimeo=5000
    peer.connect(sys.argv[1])
    for i in range(32):
        assert peer.recv() == bytes([i])*(4095 if i==0 else 131072+i)
"#,
            &address,
        ])
        .spawn()
        .unwrap();
    for i in 0..32u8 {
        packet.clear();
        packet.resize(
            if i == 0 {
                4095
            } else {
                131072 + usize::from(i)
            },
            i,
        );
        assert!(socket.wait_writable(3000).unwrap());
        assert!(socket.send_camera(&mut packet).unwrap());
        packet.resize(131072, 255);
        packet.fill(255);
    }
    assert!(reader.wait().unwrap().success());
    socket.release_spare();
}

/// Compare a disarmed 66 ms publication timer with a wake on writable.
/// Fresh sockets avoid measuring a previous peer. The warm Studio process
/// measures connect through receipt, excluding its own startup and jitter
/// before connect. This isolates the publisher gate from hardware and UI.
#[test]
#[ignore = "requires Studio bridge and libzmq"]
fn studio_first_observation_benchmark() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let mut peer = Command::new(std::env::var_os("STUDIO_PYTHON").unwrap())
        .args([
            "-B",
            "-u",
            "-c",
            r#"
import sys,time,zmq
ctx=zmq.Context()
print("ready")
for line in sys.stdin:
    addr,phase=line.split()
    with ctx.socket(zmq.PULL) as client:
        client.rcvtimeo=2000
        time.sleep(int(phase)/1000)
        t=time.perf_counter_ns()
        client.connect(addr)
        assert client.recv()==b"observation"
        print((time.perf_counter_ns()-t)//1000)
ctx.term()
"#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(peer.stdout.take().unwrap()).lines();
    let mut requests = peer.stdin.take().unwrap();
    assert_eq!(lines.next().unwrap().unwrap(), "ready");
    let mut times = [Vec::new(), Vec::new()];
    for i in 0..50 {
        for path in [i % 2, 1 - i % 2] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = format!("tcp://{}", listener.local_addr().unwrap());
            drop(listener);
            let socket = Socket::observations(&addr).unwrap();
            writeln!(requests, "{addr} {}", (i * 23) % 66).unwrap();
            let started = Instant::now();
            loop {
                let writable = if path == 0 {
                    thread::sleep(Duration::from_millis(66));
                    socket.writable().unwrap()
                } else {
                    socket.wait_writable(64).unwrap()
                };
                if writable && socket.send(b"observation").unwrap() {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(2));
            }
            times[path].push(lines.next().unwrap().unwrap().parse::<u64>().unwrap());
        }
    }
    drop(requests);
    assert!(peer.wait().unwrap().success());
    for (path, mut values) in ["timer", "writable"].into_iter().zip(times) {
        values.sort_unstable();
        eprintln!(
            "{path}: {} loopback connections, p50 {} us, p95 {} us",
            values.len(),
            values[24],
            values[47]
        );
    }
}

/// Use the real Studio negotiator and socket client on a random loopback port.
/// No action socket, physical device, or motion grant is involved.
#[test]
#[ignore = "requires Studio bridge and libzmq"]
fn studio_preview_rates() {
    use sourccey_host::networking::preview::Preview;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("tcp://{}", listener.local_addr().unwrap());
    drop(listener);
    let connector = Connector::new("test-01", "test-boot").unwrap();
    let mut preview = Preview::new(&address, connector.profile()).unwrap();
    let mut child = Command::new(std::env::var_os("STUDIO_PYTHON").unwrap())
        .args([
            "-B",
            "-c",
            r#"
import json, sys, zmq
from connector import negotiate
from preview_demand import PreviewDemand, CAMERAS
telemetry = {"capabilities":{"connector":json.loads(sys.argv[2]),"preview_v1":True},
             "control":{"actions_enabled":False,"studio_parts":[]}}
session = dict(observation={"telemetry":telemetry},device_id="test-01",ip="127.0.0.1",
               command_port=5555,observation_port=5556,needs_sample=False,observation_ready=True)
negotiate(session,telemetry)
with zmq.Context() as context:
    class Loopback(zmq.Socket):
        def connect(self, endpoint):
            assert endpoint == "tcp://127.0.0.1:5558"
            super().connect(sys.argv[1])
    class Redirect:
        def socket(self, kind):
            return Loopback(context, kind)
    client = PreviewDemand(Redirect())
    try:
        for name in CAMERAS:
            client.note(name,12 if name=="wrist_right" else 3,0)
        client.service(session,0)
        assert client.socket.poll(2000,zmq.POLLOUT)
        client.service(session,.1)
        assert sys.stdin.readline().strip()=="done"
    finally:
        client.close()
"#,
            &address,
            &connector.profile().to_string(),
        ])
        .current_dir(std::env::var_os("STUDIO_BRIDGE").unwrap())
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut active = false;
    while start.elapsed() < Duration::from_secs(5) {
        if preview.poll(100, true) {
            active = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    use std::io::Write;
    let _ = writeln!(child.stdin.take().unwrap(), "done");
    assert!(child.wait().unwrap().success());
    assert!(active);
    let frames = vec![
        ("wrist_right", vec![1].into()),
        ("front_left", vec![2].into()),
    ];
    let mut data = serde_json::json!({"cameras":{"wrist_right":{"healthy":true},"front_left":{"healthy":true}}});
    let mut counts = [0, 0];
    for tick in 0..30 {
        for (name, _) in preview.select(100 + tick * 1000 / 30, &frames, &mut data) {
            counts[usize::from(name == "front_left")] += 1;
        }
        assert_eq!(data["video"]["front_left"]["healthy"], true);
    }
    assert!((11..=12).contains(&counts[0]));
    assert_eq!(counts[1], 5);
    assert!(!preview.poll(2100, true));
}
