//! Synthetic camera fixtures only. No hardware, action or control sockets.
use sourccey_host::{
    drivers::cameras::{yuyv::Capture, Frame},
    networking::{connector::Connector, native_camera::NativeCamera},
};
use std::{
    io::{Read, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};

const BINDING: &str = "test-01:test-boot:sourccey-v1-p3-mirrored";

fn raw_pixels(luma: u8) -> std::sync::Arc<Vec<u8>> {
    [luma, 128, luma, 128].repeat(320 * 240 / 2).into()
}

fn server() -> NativeCamera {
    let connector = Connector::new("test-01", "test-boot").unwrap();
    NativeCamera::bind("127.0.0.1:0".parse().unwrap(), connector.profile()).unwrap()
}

fn wait_for(host: &NativeCamera, active: bool, seconds: u64) {
    let start = Instant::now();
    while host.active() != active {
        assert!(start.elapsed() < Duration::from_secs(seconds));
        thread::sleep(Duration::from_millis(2));
    }
}

fn jpeg(v: u8) -> Vec<u8> {
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(
            &vec![v; 320 * 240 * 3],
            320,
            240,
            jpeg_encoder::ColorType::Rgb,
        )
        .unwrap();
    out
}

#[test]
#[ignore = "Studio integration fixture on a random loopback port"]
fn camera_fixture() {
    let host = server();
    let camera_names = [
        "front_left",
        "front_bottom",
        "front_right",
        "wrist_left",
        "wrist_right",
    ];
    let frames: Vec<Vec<Frame>> = [40, 210]
        .into_iter()
        .map(|v| {
            let bytes = std::sync::Arc::new(jpeg(v));
            camera_names.map(|name| (name, bytes.clone())).to_vec()
        })
        .collect();
    let raw = [raw_pixels(40), raw_pixels(210)];
    println!("CAMERA_ADDR={}", host.address());
    std::io::stdout().flush().unwrap();
    wait_for(&host, true, 8);
    let start = Instant::now();
    while host.active() && start.elapsed() < Duration::from_secs(10) {
        let at = Instant::now();
        let index = (start.elapsed().as_millis() / 200) as usize % 2;
        let direct = host.direct_camera();
        let jpeg = frames[index]
            .iter()
            .filter(|f| Some(f.0) != direct)
            // A stationary sibling exercises repeat notices and Studio's
            // quiet classification while the other four scenes change.
            .map(|f| {
                (
                    if f.0 == "wrist_right" {
                        frames[0][4].clone()
                    } else {
                        f.clone()
                    },
                    at,
                )
            })
            .collect::<Vec<_>>();
        let source = direct.and_then(|name| Capture::new(name, raw[index].clone(), at));
        host.route_direct(&jpeg, source, &mut serde_json::json!({"capabilities":{}}));
        thread::sleep(Duration::from_millis(33));
    }
}

fn connect(host: &NativeCamera) -> TcpStream {
    let socket = TcpStream::connect(host.address()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    socket
}

fn header(socket: &mut TcpStream) -> serde_json::Value {
    let mut size = [0; 4];
    socket.read_exact(&mut size).unwrap();
    let len = u32::from_be_bytes(size) as usize;
    assert!(len <= 4096);
    let mut header = vec![0; len];
    socket.read_exact(&mut header).unwrap();
    serde_json::from_slice(&header).unwrap()
}

#[test]
fn adaptive_resize_wakes_without_a_second_capture_and_photos_stay_original() {
    use zune_jpeg::{zune_core::bytestream::ZCursor, JpegDecoder};
    let host = server();
    let mut socket = connect(&host);
    let original = jpeg(80);
    for (nonce, photo) in [(1, 0), (2, 1)] {
        writeln!(
            socket,
            "{BINDING} preview front_left:12 adaptive=2 photos={photo} {nonce}"
        )
        .unwrap();
        assert_eq!(header(&mut socket)["nonce"], nonce);
        wait_for(&host, true, 1);
        assert!(host.publish(&[(("front_left", original.clone().into()), Instant::now())]));
        let message = header(&mut socket);
        let frame = &message["frames"][0];
        assert_eq!(frame["preview"], photo == 0);
        let mut body = vec![0; frame["bytes"].as_u64().unwrap() as usize];
        socket.read_exact(&mut body).unwrap();
        if photo == 0 {
            let mut decoder = JpegDecoder::new(ZCursor::new(&body));
            decoder.decode_headers().unwrap();
            assert_eq!(decoder.dimensions(), Some((160, 120)));
        } else {
            assert_eq!(body, original);
        }
    }
}

#[test]
fn native_camera_delivers_sample_and_reverts_on_close() {
    let host = server();
    let mut socket = connect(&host);
    assert!(!host.active());
    let mut status =
        serde_json::json!({"capabilities":{},"cameras":{"front_left":{"healthy":true}}});
    assert!(!host.route(&[], &mut status));
    assert_eq!(status["capabilities"]["native_camera_v1"], true);
    assert!(status["native_camera_active"].is_null());
    write!(socket, "{BINDING} preview front_").unwrap();
    writeln!(socket, "left:15 42").unwrap();
    let ping = header(&mut socket);
    assert_eq!(ping["nonce"], 42);
    assert_eq!(ping["binding"], BINDING);
    assert_eq!(ping["frames"], serde_json::json!([]));
    wait_for(&host, true, 1);
    let expected = jpeg(127);
    let at = Instant::now();
    thread::sleep(Duration::from_millis(12));
    assert!(host.route(
        &[(("front_left", expected.clone().into()), at)],
        &mut status
    ));
    assert_eq!(status["native_camera_active"], true);
    assert_eq!(status["cameras"]["front_left"]["healthy"], true);
    let frame = header(&mut socket);
    assert_eq!(frame["nonce"], 42);
    assert_eq!(frame["frames"][0]["bytes"], expected.len());
    assert_eq!(frame["frames"][0]["preview"], false);
    assert!(
        frame["sentMs"].as_u64().unwrap()
            >= frame["frames"][0]["capturedMs"].as_u64().unwrap() + 10
    );
    let mut got = vec![0; expected.len()];
    socket.read_exact(&mut got).unwrap();
    assert_eq!(got, expected);
    writeln!(socket, "{BINDING} preview - 43").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 43);
    drop(socket);
    wait_for(&host, false, 1);
    assert!(!host.publish(&[]));
}

#[test]
fn priority_image_precedes_larger_siblings_and_preserves_payload_order() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(
        socket,
        "{BINDING} preview front_left:3,front_right:5,wrist_right:12 1"
    )
    .unwrap();
    assert_eq!(header(&mut socket)["nonce"], 1);
    wait_for(&host, true, 1);
    let make = |marker, len| {
        let mut body = vec![marker; len];
        body[..2].copy_from_slice(&[255, 216]);
        body[len - 2..].copy_from_slice(&[255, 217]);
        std::sync::Arc::new(body)
    };
    let at = Instant::now();
    let frames = [
        (("front_left", make(1, 128 * 1024)), at),
        (("front_right", make(2, 16384)), at),
        (("wrist_right", make(3, 1024)), at),
    ];
    assert!(host.publish(&frames));
    let meta = header(&mut socket);
    assert_eq!(meta["frames"].as_array().unwrap().len(), 3);
    for (i, ((name, body), _)) in frames.iter().rev().enumerate() {
        assert_eq!(meta["frames"][i]["name"], *name);
        assert_eq!(meta["frames"][i]["bytes"], body.len());
        let mut got = vec![0; body.len()];
        socket.read_exact(&mut got).unwrap();
        assert_eq!(got.as_slice(), body.as_slice());
    }
}

#[test]
fn idle_keeps_clock_without_images_and_resumes_with_fresh_capture() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview - 1").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 1);
    wait_for(&host, true, 1);
    assert!(host.idle());
    let old = (("front_left", jpeg(30).into()), Instant::now());
    for _ in 0..5 {
        assert!(host.publish(std::slice::from_ref(&old)));
        thread::sleep(Duration::from_millis(10));
    }
    writeln!(socket, "{BINDING} preview front_left:15 2").unwrap();
    let ack = header(&mut socket);
    assert_eq!(ack["nonce"], 2);
    assert!(ack["frames"].as_array().unwrap().is_empty());
    let deadline = Instant::now() + Duration::from_secs(1);
    while host.idle() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let expected = jpeg(215);
    assert!(host.publish(&[(("front_left", expected.clone().into()), Instant::now())]));
    let frame = header(&mut socket);
    assert_eq!(frame["frames"][0]["bytes"], expected.len());
    let mut got = vec![0; expected.len()];
    socket.read_exact(&mut got).unwrap();
    assert_eq!(got, expected);
}

#[test]
fn invalid_identity_request_and_nonce_never_divert() {
    let host = server();
    for line in [
        "test-01:stale:v1 preview front_left:15 1".to_string(),
        format!("{BINDING} preview front_left:16 1"),
        format!("{BINDING} preview front_left:15 -1"),
        format!("{BINDING} preview front_left:15 0"),
        format!("{BINDING} preview - {}", "1".repeat(416)),
    ] {
        let mut socket = connect(&host);
        // The server may reject an oversized line before the newline.
        // Avoid racing its reset with a second write for the terminator.
        let request = format!("{line}\n");
        socket.write_all(request.as_bytes()).unwrap();
        let read = socket.read(&mut [0]);
        assert!(
            matches!(read, Ok(0))
                || read.unwrap_err().kind() == std::io::ErrorKind::ConnectionReset
        );
        assert!(!host.active());
    }
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:10 10").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 10);
    wait_for(&host, true, 1);
    writeln!(socket, "{BINDING} preview front_left:10 10").unwrap();
    wait_for(&host, false, 1);
}

#[test]
fn missed_renewal_reverts_without_socket_close() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:15 10").unwrap();
    header(&mut socket);
    wait_for(&host, true, 1);
    wait_for(&host, false, 3);
    assert!(!host.publish(&[]));
    assert!(host.available());
}

#[test]
fn blocked_writes_cannot_hold_observations_or_keep_a_viewer() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:15 10").unwrap();
    header(&mut socket);
    wait_for(&host, true, 1);
    // Keep the receiving socket open but never consume JPEGs.
    let mut bytes = vec![1; 1_048_576];
    bytes[..2].copy_from_slice(&[255, 216]);
    bytes[1_048_574..].copy_from_slice(&[255, 217]);
    let frame: Frame = ("front_left", bytes.into());
    let begin = Instant::now();
    let mut submitted = 0;
    while host.active() && begin.elapsed() < Duration::from_millis(1500) {
        host.publish(&[(frame.clone(), Instant::now())]);
        submitted += 1;
        thread::sleep(Duration::from_millis(5));
    }
    assert!(submitted > 5);
    assert!(!host.active());
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "set SOURCCEY_H264_ENCODER=test_libx264 and install FFmpeg for the loopback fixture"]
fn camera_avc_fixture() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview - 1").unwrap();
    assert_eq!(header(&mut socket)["h264"], true);
    writeln!(socket, "{BINDING} preview front_left:15 avc=0 2").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 2);
    let source = std::sync::Arc::new(jpeg(100));
    let direct = std::env::var("SOURCCEY_H264_RAW_CAMERA").as_deref() == Ok("front_left");
    let pixels = raw_pixels(100);
    // A single synthetic luma should produce identical full-size snapshots.
    let mut snapshot = Vec::new();
    let until = Instant::now() + Duration::from_secs(1);
    while direct && host.direct_camera().is_none() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let at = Instant::now();
    let (mut originals, mut keys, mut deltas, mut previous) = (0, 0, 0, 0);
    while at.elapsed() < Duration::from_millis(1100) {
        if direct {
            assert_eq!(host.direct_camera(), Some("front_left"));
            let capture = Capture::new("front_left", pixels.clone(), Instant::now()).unwrap();
            host.route_direct(
                &[],
                Some(capture),
                &mut serde_json::json!({"capabilities":{}}),
            );
        } else {
            host.publish(&[(("front_left", source.clone()), Instant::now())]);
        }
        thread::sleep(Duration::from_millis(34));
    }
    writeln!(socket, "{BINDING} preview - 3").unwrap();
    loop {
        let data = header(&mut socket);
        if data["nonce"] == 3 {
            break;
        }
        for frame in data["frames"].as_array().unwrap() {
            let mut bytes = vec![0; frame["bytes"].as_u64().unwrap() as usize];
            socket.read_exact(&mut bytes).unwrap();
            if let Some(reference) = frame["previousMs"].as_u64() {
                assert_eq!(frame["preview"], true);
                assert!(bytes.starts_with(&[0, 0, 0, 1]));
                if reference == 0 {
                    keys += 1;
                } else {
                    assert_eq!(reference, previous);
                    deltas += 1;
                }
                previous = frame["capturedMs"].as_u64().unwrap();
            } else {
                assert_eq!(frame["preview"], false);
                if direct {
                    assert!(bytes.starts_with(&[255, 216]) && bytes.ends_with(&[255, 217]));
                    if snapshot.is_empty() {
                        snapshot = bytes;
                    } else {
                        assert_eq!(bytes, snapshot);
                    }
                } else {
                    assert_eq!(&bytes, source.as_ref());
                }
                originals += 1;
            }
        }
    }
    eprintln!("{keys} IDRs, {deltas} deltas, {originals} full JPEGs");
    assert!(keys > 0 && deltas > 0 && originals >= 3);
    let until = Instant::now() + Duration::from_secs(1);
    while !host.idle() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(host.direct_camera(), None);
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "set SOURCCEY_H264_ENCODER=test_libx264 and SOURCCEY_H264_RAW_CAMERA=front_left"]
fn unsupported_raw_capture_keeps_jpeg_and_retires_encoder() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:15 avc=0 1").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 1);
    let deadline = Instant::now() + Duration::from_secs(1);
    while host.direct_camera().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let source = std::sync::Arc::new(jpeg(123));
    host.publish(&[(("front_left", source.clone()), Instant::now())]);
    let first = header(&mut socket);
    assert_eq!(first["frames"][0]["bytes"], source.len());
    let mut bytes = vec![0; source.len()];
    socket.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, *source);
    for nonce in 2..=4 {
        thread::sleep(Duration::from_millis(750));
        writeln!(socket, "{BINDING} preview front_left:15 avc=0 {nonce}").unwrap();
        assert_eq!(header(&mut socket)["nonce"], nonce);
    }
    assert!(host.active());
    assert_eq!(host.direct_camera(), None);
    host.publish(&[(("front_left", source.clone()), Instant::now())]);
    assert_eq!(header(&mut socket)["frames"][0]["bytes"], source.len());
    socket.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, *source);
}

#[test]
fn negotiated_repeats_skip_exact_originals_and_reset_when_hidden() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:15 adaptive=0 1").unwrap();
    assert_eq!(header(&mut socket)["adaptive"], true);
    wait_for(&host, true, 1);
    let frame = |socket: &mut TcpStream, value: u8| {
        thread::sleep(Duration::from_millis(108));
        let jpeg = vec![255, 216, value, 255, 217];
        host.publish(&[(("front_left", jpeg.clone().into()), Instant::now())]);
        let meta = header(socket)["frames"][0].clone();
        let mut body = vec![0; meta["bytes"].as_u64().unwrap() as usize];
        socket.read_exact(&mut body).unwrap();
        if !body.is_empty() {
            assert_eq!(body, jpeg);
        }
        meta
    };
    let first = frame(&mut socket, 8);
    assert_eq!(first["bytes"], 5);
    let next = frame(&mut socket, 8);
    assert_eq!(next["bytes"], 0);
    assert_eq!(next["repeatMs"], first["capturedMs"]);
    let changed = frame(&mut socket, 9);
    assert_eq!(changed["bytes"], 5);
    assert!(changed["repeatMs"].is_null());
    writeln!(socket, "{BINDING} preview - adaptive=0 2").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 2);
    writeln!(socket, "{BINDING} preview front_left:15 adaptive=0 3").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 3);
    assert_eq!(frame(&mut socket, 9)["bytes"], 5);
    writeln!(socket, "{BINDING} preview front_left:15 4").unwrap();
    assert_eq!(header(&mut socket)["nonce"], 4);
    assert_eq!(frame(&mut socket, 9)["bytes"], 5);
}

#[test]
fn unsupported_quality_cannot_enable_native_routing() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview front_left:12 adaptive=3 1").unwrap();
    assert!(matches!(socket.read(&mut [0; 1]), Ok(0) | Err(_)));
    assert!(!host.active());
}

#[test]
fn invalid_photo_demands_never_enable_routing() {
    for request in [
        "front_left:12 adaptive=0 photos=32",
        "front_left:12 adaptive=0 photos=2",
        "front_left:12 photos=1",
        "- adaptive=0 photos=1",
    ] {
        let host = server();
        let mut socket = connect(&host);
        writeln!(socket, "{BINDING} preview {request} 1").unwrap();
        assert!(matches!(socket.read(&mut [0; 1]), Ok(0) | Err(_)));
        assert!(!host.active());
    }
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "set SOURCCEY_H264_ENCODER=test_libx264 with MJPEG input and install FFmpeg"]
fn live_encoder_recovery_and_switch() {
    let host = server();
    let mut socket = connect(&host);
    writeln!(socket, "{BINDING} preview - 1").unwrap();
    let capabilities = header(&mut socket);
    assert_eq!(capabilities["h264"], true);
    assert_eq!(capabilities["onDemand"], true);
    let good = std::sync::Arc::new(jpeg(80));
    let bad = std::sync::Arc::new(vec![255, 216, 1, 255, 217]);
    let mut siblings = [0; 10];
    let mut fallback = false;
    let mut original = false;
    let mut first_key = None;
    let mut switched = false;
    // Force a decoder failure, let the next renewal retry, then change
    // resolution in-stream. The sibling must survive every phase.
    for (phase, count) in siblings.iter_mut().enumerate() {
        let quality = u8::from(phase >= 7);
        let photo = u8::from(phase == 5);
        let nonce = phase * 2 + 2;
        writeln!(socket, "{BINDING} preview front_left:12,wrist_right:3 avc=0 adaptive={quality} photos={photo} {nonce}").unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(590) {
            let source = if phase == 0 { &bad } else { &good };
            let at = Instant::now();
            host.publish(&[
                (("front_left", source.clone()), at),
                (("wrist_right", good.clone()), at),
            ]);
            thread::sleep(Duration::from_millis(33));
        }
        // A second renewal fences all writes without cancelling video.
        let fence = nonce + 1;
        writeln!(socket, "{BINDING} preview front_left:12,wrist_right:3 avc=0 adaptive={quality} photos=0 {fence}").unwrap();
        loop {
            let h = header(&mut socket);
            if h["nonce"] == fence {
                break;
            }
            for frame in h["frames"].as_array().unwrap() {
                let mut body = vec![0; frame["bytes"].as_u64().unwrap() as usize];
                socket.read_exact(&mut body).unwrap();
                if frame["name"] == "wrist_right" {
                    assert!(frame["previousMs"].is_null());
                    *count += 1;
                } else if frame["previousMs"] == 0 {
                    if phase < 7 {
                        first_key.get_or_insert(body);
                    } else if let Some(key) = &first_key {
                        // The SPS in a new IDR carries the reduced dimensions.
                        switched |= body.get(..20) != key.get(..20);
                    }
                } else if frame["preview"] == false && body == *good {
                    fallback |= phase == 1;
                    original |= phase == 5;
                }
            }
        }
    }
    eprintln!(
        "sibling samples {siblings:?}, fallback {fallback}, photo {original}, switched {switched}"
    );
    assert!(siblings.into_iter().all(|count| count > 0));
    assert!(fallback && original && first_key.is_some() && switched);
}
