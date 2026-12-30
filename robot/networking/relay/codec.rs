//! The hosted app sends JSON commands. Re-encode only the supported subset,
//! then require an exact match to the LAN decoder's bounds.
use crate::networking::{decode_action, COLUMNS, FLAGS, PROTOCOL_VERSION};
use serde_json::{json, Value};

fn varint(v: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        v.push((n as u8) | 128);
        n >>= 7;
    }
    v.push(n as u8);
}

fn manual(m: &Value) -> Option<Value> {
    if m.as_object()?.len() != 2 {
        return None;
    }
    let speed = *[0.8, 0.9, 1.0].get(usize::try_from(m["speed"].as_u64()?).ok()?)?;
    let keys = m["keys"].as_array()?;
    if keys.len() > 4 {
        return None;
    }
    let mut axes = [0.; 3];
    for k in keys {
        let (axis, dir) = match k.as_str()? {
            "w" => (0, 1.),
            "s" => (0, -1.),
            "a" => (1, 1.),
            "d" => (1, -1.),
            "z" => (2, 1.),
            "x" => (2, -1.),
            _ => return None,
        };
        if axes[axis] != 0. {
            return None;
        }
        axes[axis] = dir * speed;
    }
    Some(json!({"x.vel":axes[0],"y.vel":axes[1],"theta.vel":axes[2]}))
}

pub(super) fn encode(msg: &Value, session: &str, now: u64) -> Option<(bool, Vec<u8>)> {
    if msg["type"] != "robot.command.v1" || msg["session_id"] != session {
        return None;
    }
    let c = &msg["command"];
    if c.as_object()?.len() != 2 {
        return None;
    }
    let expiry = c["expires_at_unix_ms"].as_u64()?;
    let converted;
    let action = if let Some(m) = c.get("manual") {
        converted = manual(m)?;
        &converted
    } else {
        &c["action"]
    };
    let fields = action.as_object()?;
    let mut packet = vec![64, PROTOCOL_VERSION, 80];
    varint(&mut packet, expiry);
    for (group, (start, end)) in [(0, 6), (6, 12), (12, 13), (13, 16)]
        .into_iter()
        .enumerate()
    {
        let mut coords = Vec::new();
        for (i, k) in COLUMNS[start..end].iter().enumerate() {
            if let Some(v) = fields.get(*k) {
                let n = v.as_f64()?;
                let range = match start + i {
                    5 | 11 => 0.0..=100.0,
                    13.. => -1.0..=1.0,
                    _ => -100.0..=100.0,
                };
                if !range.contains(&n) {
                    return None;
                }
                coords.push(((i as u8 + 1) << 3) | 5);
                coords.extend((n as f32).to_le_bytes());
            }
        }
        if !coords.is_empty() {
            packet.extend([((group as u8 + 1) << 3) | 2, coords.len() as u8]);
            packet.extend(coords);
        }
    }
    for (key, v) in fields {
        if key == "stop_motion" {
            if v != true {
                return None;
            }
            packet.extend([72, 1]);
        } else if FLAGS.contains(&key.as_str()) {
            if v != false {
                return None;
            }
            packet.extend([if key == FLAGS[0] { 40 } else { 48 }, 0]);
        } else if !COLUMNS.contains(&key.as_str()) {
            return None;
        }
        packet.extend([58, key.len() as u8]);
        packet.extend(key.as_bytes());
    }
    let parsed = decode_action(&packet, now).ok()?;
    Some((parsed.stop, packet))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(c: Value) -> Value {
        json!({"type":"robot.command.v1","session_id":"s","command":c})
    }
    #[test]
    fn valid_web_controls() {
        for (keys, expected) in [
            (vec!["w", "a"], [0.9, 0.9, 0.]),
            (vec![], [0., 0., 0.]),
            (vec!["x"], [0., 0., -0.9]),
        ] {
            let cmd = command(json!({"expires_at_unix_ms":1100,"manual":{"keys":keys,"speed":1}}));
            let (_, packet) = encode(&cmd, "s", 1000).unwrap();
            assert_eq!(
                &decode_action(&packet, 1000).unwrap().values[13..],
                &expected.map(Some)
            );
        }
        let arm = command(
            json!({"expires_at_unix_ms":1100,"action":{"right_gripper.pos":80,"untorque_right":false}}),
        );
        let (_, packet) = encode(&arm, "s", 1000).unwrap();
        let decoded = decode_action(&packet, 1000).unwrap();
        assert_eq!(decoded.values[11], Some(80.));
        assert_eq!(decoded.untorque, [None, Some(false)]);
        assert!(encode(&arm, "s", 1100).is_none());
        assert!(encode(&arm, "wrong", 1000).is_none());
        let stop = command(json!({"expires_at_unix_ms":1100,"action":{"stop_motion":true}}));
        assert!(encode(&stop, "s", 1000).unwrap().0);
    }
    #[test]
    fn rejects_mixed_unsafe_and_unknown_fields() {
        for v in [
            json!({"stop_motion":true,"x.vel":0}),
            json!({"unknown":true}),
            json!({"untorque_left":true}),
            json!({"x.vel":1.00000001}),
            json!({"z.pos":-101}),
            json!({"left_gripper.pos":-1}),
        ] {
            assert!(encode(
                &command(json!({"expires_at_unix_ms":1100,"action":v})),
                "s",
                1000
            )
            .is_none());
        }
        for keys in [vec!["a", "a"], vec!["a", "d"], vec!["r"]] {
            assert!(encode(
                &command(json!({"expires_at_unix_ms":1100,"manual":{"keys":keys,"speed":0}})),
                "s",
                1000
            )
            .is_none());
        }
    }
}
