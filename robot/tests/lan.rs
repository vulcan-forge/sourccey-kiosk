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
