use super::*;
use serde_json::{json, Value};
use vulcan_connector::DISCOVERY_MAGIC;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

// Golden packets captured from Studio robot_control.MotionControls._send at t=1000.
// Set STUDIO_BRIDGE and STUDIO_PYTHON to cross-check against a real checkout.
const PACKETS: [&str;5] = [
    "0a0515000060c03a166c6566745f73686f756c6465725f6c6966742e706f733a0d756e746f727175655f6c656674400350940a5801",
    "12003a1172696768745f677269707065722e706f733a0e756e746f727175655f7269676874400350940a5801",
    "2205150000003f3a05782e76656c3a05792e76656c3a0974686574612e76656c400350940a",
    "1a050d000048423a057a2e706f73400350940a",
    "3a0b73746f705f6d6f74696f6e4003480150940a"
];

#[test]
fn studio_patches_preserve_explicit_zero_false_and_absence() {
    let [left, right, base, lift, stop] = PACKETS.map(|s| decode_action(&hex(s), 1000).unwrap());
    assert_eq!(left.values[1], Some(-3.5));
    assert_eq!(left.values.iter().flatten().count(), 1);
    assert_eq!(left.untorque, [Some(false), None]);
    assert!(left.prefer_joint_feedback);
    assert_eq!(right.values[11], Some(0.));
    assert_eq!(right.untorque, [None, Some(false)]);
    assert_eq!(base.values[13..], [Some(0.), Some(0.5), Some(0.)]);
    assert_eq!(lift.values[12], Some(50.));
    assert_eq!(stop.expires_at_ms, 1300);
    assert!(stop.stop);
}

#[test]
fn invalid_commands_and_deadlines() {
    for packet in PACKETS.map(hex) {
        assert!(decode_action(&packet, 1300).is_err());
        assert!(decode_action(&packet, 799).is_err());
        assert!(decode_action(&packet, 800).is_ok());
        let mut changed = packet.clone();
        let ver = changed.windows(2).position(|x| x == [64, 3]).unwrap();
        changed[ver + 1] = 2;
        assert!(decode_action(&changed, 1000).is_err());
        for n in 0..ver + 2 {
            assert!(decode_action(&packet[..n], 1000).is_err());
        }
    }
    let lift = hex(PACKETS[3]);
    for number in [f32::INFINITY, f32::NAN, f32::NEG_INFINITY, 100.001, -101.] {
        let mut invalid = lift.clone();
        invalid[3..7].copy_from_slice(&number.to_le_bytes());
        assert!(decode_action(&invalid, 1000).is_err());
    }
    for suffix in [
        "4003",
        "3a057a2e706f73",
        "3a0178",
        "1a00",
        "3001",
        "3affffffffffffffffffff02",
    ] {
        let mut invalid = lift.clone();
        invalid.extend(hex(suffix));
        assert!(decode_action(&invalid, 1000).is_err());
    }
    assert!(decode_action(&lift[7..], 1000).is_err());
    assert!(decode_action(&[0; MAX_COMMAND_BYTES + 1], 1000).is_err());
}

#[test]
fn malformed_inputs_are_bounded() {
    let mut seed = 126573u32;
    for hex_value in PACKETS {
        let mut bytes = hex(hex_value);
        for _ in 0..3000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = seed as usize % bytes.len();
            let old = bytes[i];
            bytes[i] = (seed >> 16) as u8;
            let _ = decode_action(&bytes, 1000);
            bytes[i] = old;
        }
    }
}

#[test]
fn missing_sensors_are_never_synthesized() {
    let mut out = Vec::new();
    let mut values = [None; 16];
    values[0] = Some(12.);
    values[13] = Some(f32::NAN);
    let telemetry = json!({"schema_version":1,"host_time_ms":1000});
    assert!(encode_observation(&mut out, &values, &[], &telemetry, false).is_err());
    values[12] = Some(0.);
    encode_observation(&mut out, &values, &[], &telemetry, false).unwrap();
    assert_eq!(out[..5], [26, 0, 48, 3, 58]);
    assert!(
        encode_observation(&mut out, &values, &[("front", b"bad")], &telemetry, false).is_err()
    );
    assert!(encode_observation(
        &mut out,
        &values,
        &[],
        &json!({"schema_version":1,"host_time_ms":1,"huge":"x".repeat(131072)}),
        false
    )
    .is_err());
    assert!(out.is_empty());
}

#[test]
fn discovery_matches_studio_and_rejects_non_discovery_requests() {
    let reply = discovery_reply(DISCOVERY_MAGIC.as_bytes(), "robot-1", "v1", true, None).unwrap();
    let response: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(response["robot_type"], "sourccey");
    assert_eq!(response["command_port"], 5555);
    assert_eq!(response["observation_port"], 5556);
    assert_eq!(response["actions_enabled"], false);
    assert_eq!(response["battery_data"], Value::Null);
    assert!(discovery_reply(b"SOURCCEY_SHOW_PAIR_CODE_V1 ", "robot-1", "v1", true, None).is_none());
}

/// Optional peer test. The regular suite runs the checked-in Studio vectors
/// without Python. No robot-side build or runtime dependency on Python.
#[test]
#[ignore = "set STUDIO_BRIDGE to scripts/robot_bridge and STUDIO_PYTHON to its Python"]
fn studio_roundtrip() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(std::env::var_os("STUDIO_PYTHON").unwrap())
        .arg("-B")
        .arg("-c")
        .arg(include_str!("check_peer.py"))
        .current_dir(std::env::var_os("STUDIO_BRIDGE").unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!(COLUMNS)).unwrap();
    let mut packet = Vec::new();
    for size in [4, 127, 128, 16383, 16384, 100000] {
        let mut jpeg = vec![0; size];
        jpeg[..2].copy_from_slice(&[255, 216]);
        jpeg[size - 2..].copy_from_slice(&[255, 217]);
        encode_observation(
            &mut packet,
            &std::array::from_fn(|i| Some(i as f32)),
            &[("front_left", &jpeg)],
            &json!({"schema_version":1,"host_time_ms":1000,"padding":"x".repeat(size)}),
            true,
        )
        .unwrap();
        input
            .write_all(&(packet.len() as u32).to_le_bytes())
            .unwrap();
        input.write_all(&packet).unwrap();
    }
    let c = connector::Connector::new("bench", "fresh").unwrap();
    encode_observation(
        &mut packet,
        &[None; 16],
        &[],
        &json!({"schema_version":1,"host_time_ms":1000,
        "capabilities":{"connector":c.profile()},"control":{"studio_parts":[]}}),
        false,
    )
    .unwrap();
    input
        .write_all(&(packet.len() as u32).to_le_bytes())
        .unwrap();
    input.write_all(&packet).unwrap();
    drop(input);
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let result = String::from_utf8(result.stdout).unwrap();
    assert_eq!(result.lines().collect::<Vec<_>>(), PACKETS);
}

/// Warm codec timings, excluding sockets, camera capture and hardware latency.
#[test]
#[ignore = "run in isolation with --release -- --ignored --nocapture"]
fn codec_benchmark() {
    use std::{hint::black_box, time::Instant};
    let packets = PACKETS.map(hex);
    let mut out = Vec::new();
    let mut jpeg = vec![0; 256 * 1024];
    jpeg[..2].copy_from_slice(&[255, 216]);
    jpeg[256 * 1024 - 2..].copy_from_slice(&[255, 217]);
    let telemetry =
        json!({"schema_version":1, "host_time_ms":1000, "control":{"actions_enabled":false}});
    let frames = [("front_left", jpeg.as_slice())];
    let state = [Some(0.); 16];
    encode_observation(&mut out, &state, &frames, &telemetry, true).unwrap();
    let capacity = out.capacity();
    let mut decode = Vec::with_capacity(1000);
    let mut encode = Vec::with_capacity(1000);
    for _ in 0..1000 {
        let start = Instant::now();
        for packet in packets.iter().cycle().take(1000) {
            black_box(decode_action(black_box(packet), 1000).unwrap());
        }
        decode.push(start.elapsed().as_nanos() / 1000);
        let start = Instant::now();
        encode_observation(black_box(&mut out), &state, &frames, &telemetry, true).unwrap();
        encode.push(start.elapsed().as_nanos());
    }
    assert_eq!(out.capacity(), capacity);
    for (name, mut ns) in [
        ("decode per command, batch of 1000", decode),
        ("encode one 256 KiB frame", encode),
    ] {
        ns.sort_unstable();
        println!("{name}: median {} ns, p99 {} ns", ns[499], ns[989]);
    }
}

#[test]
#[ignore = "measure in a release build"]
fn lidar_packet_benchmark() {
    use std::{hint::black_box, time::Instant};
    let mut data = json!({"host_time_ms":123,"schema_version":1,"lidar":{"healthy":true,"scan":{"timestamp_ns":45,"points":[]}}});
    data["lidar"]["scan"]["points"] = Value::Array(
        (0..720)
            .map(|i| json!([i as f64 * 0.5, i as f64 / 1000., 12]))
            .collect(),
    );
    let mut compact = data.clone();
    let laser = serde_json::value::to_raw_value(&data["lidar"]).unwrap();
    compact["lidar"]["scan"] = Value::Null;
    let mut out = Vec::new();
    let mut original = Vec::new();
    let values = [Some(0.); 16];
    encode_observation(&mut original, &values, &[], &data, false).unwrap();
    encode_with_lidar(&mut out, &values, &[], &compact, false, Some(&laser)).unwrap();
    assert_eq!(out, original);
    for (label, fields, raw) in [("tree", &data, None), ("prepared", &compact, Some(&*laser))] {
        let start = Instant::now();
        for _ in 0..1000 {
            encode_with_lidar(&mut out, &values, &[], black_box(fields), false, raw).unwrap();
            black_box(&out);
        }
        eprintln!(
            "LiDAR packet {label} {} ns/frame after sensor refresh",
            start.elapsed().as_nanos() / 1000
        );
    }
}
