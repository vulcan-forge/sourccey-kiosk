//! No hardware. Exercise the actual LAN framing, connector replay gate and
//! service-thread dispatch with synthetic owner callbacks.
use sourccey_host::networking::{connector::Connector, control_channel::ControlChannel};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, TcpStream},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ID: &str = "test-01:test-boot:sourccey-v1-p3-mirrored";
fn fixture() -> (Connector, ControlChannel, Receiver<()>) {
    let connector = Connector::new("test-01", "test-boot").unwrap();
    let (tx, rx) = mpsc::sync_channel(8);
    let channel = ControlChannel::bind("127.0.0.1:0".parse().unwrap(), &connector, move || {
        let _ = tx.try_send(());
    })
    .unwrap();
    (connector, channel, rx)
}
fn frame(socket: &mut TcpStream, data: &[u8]) {
    let mut packet = (data.len() as u16).to_be_bytes().to_vec();
    packet.extend(data);
    socket.write_all(&packet).unwrap();
}
fn connect(channel: &ControlChannel, id: &str) -> TcpStream {
    let mut stream = TcpStream::connect(channel.address()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    frame(&mut stream, id.as_bytes());
    let mut ack = [0; 1];
    if id == ID {
        stream.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [1]);
    } else {
        assert!(stream.read_exact(&mut ack).is_err());
    }
    stream
}
fn lift(deadline: u64) -> Vec<u8> {
    let mut p = vec![26, 0, 58, 5, b'z', b'.', b'p', b'o', b's', 64, 3, 80];
    let mut n = deadline;
    while n >= 128 {
        p.push(n as u8 | 128);
        n >>= 7
    }
    p.extend([n as u8, 98, ID.len() as u8]);
    p.extend(ID.as_bytes());
    p.extend([106, 16]);
    p.extend(1u128.to_le_bytes());
    p
}
#[test]
fn native_control_requires_binding_and_owner_acceptance_and_rejects_replays() {
    let (mut connector, channel, wake) = fixture();
    let _other = connect(&channel, "test-01:test-fake:sourccey-v1-p3-mirrored");
    let mut socket = connect(&channel, ID);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let packet = lift(now + 290);
    let mut attempts = 0;
    let mut permitted = packet.clone();
    *permitted.last_mut().unwrap() = 42;
    for (data, permit, expected) in [
        (&packet, false, 0),
        (&packet, true, 0),
        (&permitted, true, 1),
        (&permitted, true, 0),
    ] {
        frame(&mut socket, data);
        wake.recv_timeout(Duration::from_secs(1)).unwrap();
        channel.dispatch(&mut connector, |a, peer, _| {
            attempts += 1;
            assert_eq!(peer, IpAddr::V4(Ipv4Addr::LOCALHOST));
            assert_eq!(a.values[12], Some(0.0));
            permit
        });
        let mut ack = [0; 13];
        socket.read_exact(&mut ack).unwrap();
        assert_eq!(ack[0], expected);
        assert!(u64::from_be_bytes(ack[1..9].try_into().unwrap()) >= now);
    }
    assert_eq!(attempts, 2);
}
#[test]
fn abandoned_queue_entries_cannot_dispatch_after_stall() {
    let (mut connector, channel, wake) = fixture();
    let mut socket = connect(&channel, ID);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    frame(&mut socket, &lift(now + 290));
    wake.recv_timeout(Duration::from_secs(1)).unwrap();
    std::thread::sleep(Duration::from_millis(125));
    channel.dispatch(&mut connector, |_, _, _| {
        panic!("stale command reached owner")
    });
    assert!(socket.read_exact(&mut [0]).is_err());
}
#[test]
#[ignore = "Studio cross-process control integration, simulated hardware only"]
fn control_fixture() {
    let (mut connector, channel, wake) = fixture();
    println!("CONTROL_ADDR={}", channel.address());
    std::io::stdout().flush().unwrap();
    let start = Instant::now();
    let mut seen = [false; 5];
    while start.elapsed() < Duration::from_secs(8) && !seen[4] {
        if wake.recv_timeout(Duration::from_millis(250)).is_err() {
            continue;
        }
        channel.dispatch(&mut connector, |action, peer, _| {
            assert!(peer.is_loopback());
            if action.stop {
                seen[4] = true
            } else if action.values[13] == Some(0.2) {
                seen[0] = true
            } else if action.values[13..] == [Some(0.0); 3] {
                seen[1] = true
            } else if action.values[12] == Some(7.0) {
                seen[2] = true
            } else if action.values[0] == Some(2.0)
                && action.untorque[0] == Some(false)
                && action.prefer_joint_feedback
            {
                seen[3] = true
            }
            true
        });
    }
    assert_eq!(seen, [true; 5]);
    std::thread::sleep(Duration::from_millis(100));
}
