//! Run on a development machine with Studio's Python bridge environment.
use sourccey_host::{
    lan::Socket,
    networking::{decode_action, encode_observation, MAX_COMMAND_BYTES},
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
import sys, zmq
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
    session={"commands":push,"last_packet":1.,"observation":{"telemetry":{"host_time_ms":1000}}}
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
    let mut data = Vec::new();
    let mut state = [None; 16];
    state[12] = Some(-37.5);
    encode_observation(
        &mut data,
        &state,
        &[],
        &serde_json::json!({"host_time_ms":1000,"schema_version":1}),
        false,
    )
    .unwrap();
    let start = Instant::now();
    let mut buffer = [0; MAX_COMMAND_BYTES];
    let mut received = 0;
    let mut sent = false;
    while received < 2 && start.elapsed() < Duration::from_secs(7) {
        if !sent && tx.writable().unwrap() {
            sent = tx.send(&data).unwrap()
        }
        if let Some((count, peer)) = rx.receive(&mut buffer).unwrap() {
            assert!(peer.is_loopback());
            let message = decode_action(&buffer[..count], 1000).unwrap();
            if received == 0 {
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
