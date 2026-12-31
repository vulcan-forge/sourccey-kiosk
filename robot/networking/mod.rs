//! Wire subset of sourccey.proto used by Studio. The command path has no heap
//! allocations. Unknown control fields fail closed. An observation only includes
//! complete groups because proto3 decoders infer zero for omitted scalar fields.
use serde_json::{json, Value};
pub mod connector;
pub mod control_channel;
pub mod native_camera;
pub mod preview;
mod preview_jpeg;
pub(crate) mod preview_policy;

pub const PROTOCOL_VERSION: u8 = 3;
pub const DISCOVERY_PORT: u16 = 42111;
pub const MAX_COMMAND_BYTES: usize = 4096;
const DISCOVERY_MAGIC: &str = "SOURCCEY_DISCOVER_V1";

/// Desktop observation.state order. Action vectors append both untorque flags.
/// Neither images nor state vectors are recorded by the host.
pub const COLUMNS: [&str; 16] = [
    "left_shoulder_pan.pos",
    "left_shoulder_lift.pos",
    "left_elbow_flex.pos",
    "left_wrist_flex.pos",
    "left_wrist_roll.pos",
    "left_gripper.pos",
    "right_shoulder_pan.pos",
    "right_shoulder_lift.pos",
    "right_elbow_flex.pos",
    "right_wrist_flex.pos",
    "right_wrist_roll.pos",
    "right_gripper.pos",
    "z.pos",
    "x.vel",
    "y.vel",
    "theta.vel",
];
pub const FLAGS: [&str; 2] = ["untorque_left", "untorque_right"];
const GROUPS: [(usize, usize); 4] = [(0, 6), (6, 12), (12, 13), (13, 16)];

#[derive(Debug, PartialEq)]
pub struct Action {
    pub values: [Option<f32>; 16],
    pub untorque: [Option<bool>; 2],
    pub stop: bool,
    pub expires_at_ms: u64,
    pub prefer_joint_feedback: bool,
}

pub fn discovery_reply(
    request: &[u8],
    id: &str,
    version: &str,
    running: bool,
    battery: Option<&Value>,
) -> Option<Vec<u8>> {
    discovery_reply_with_actions(request, id, version, running, battery, false)
}

pub fn discovery_reply_with_actions(
    request: &[u8],
    id: &str,
    version: &str,
    running: bool,
    battery: Option<&Value>,
    enabled: bool,
) -> Option<Vec<u8>> {
    if request.trim_ascii() != DISCOVERY_MAGIC.as_bytes()
        || id.trim().is_empty()
        || id.len() > 128
        || version.len() > 80
    {
        return None;
    }
    let data = serde_json::to_vec(&json!({
       "discovery_magic": DISCOVERY_MAGIC,"protocol":"sourccey-lan/v1","id":id,"name":"Sourccey",
       "model":"Sourccey","robot_type":"sourccey","kiosk_version":version,"host_running":running,
       "actions_enabled":running && enabled,"command_port":5555,"observation_port":5556,
       "battery_data":battery
    }))
    .ok()?;
    (data.len() <= 1400).then_some(data)
}

type WireResult<T> = Result<T, &'static str>;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> WireResult<&'a [u8]> {
        let (first, rest) = self.0.split_at_checked(len).ok_or("truncated field")?;
        self.0 = rest;
        Ok(first)
    }
    fn byte(&mut self) -> WireResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn flag(&mut self) -> WireResult<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err("invalid boolean"),
        }
    }
    fn varint(&mut self) -> WireResult<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                return Err("integer overflow");
            }
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(value);
            }
        }
        Err("invalid integer")
    }
    fn bytes(&mut self) -> WireResult<&'a [u8]> {
        let length = usize::try_from(self.varint()?).map_err(|_| "invalid length")?;
        self.take(length)
    }
}

fn once(mask: &mut u32, index: usize) -> WireResult<()> {
    let bit = 1 << index;
    if *mask & bit != 0 {
        return Err("duplicate field");
    }
    *mask |= bit;
    Ok(())
}

fn column(key: &[u8]) -> WireResult<usize> {
    COLUMNS
        .iter()
        .chain(FLAGS.iter())
        .chain(["stop_motion"].iter())
        .position(|name| name.as_bytes() == key)
        .ok_or("unknown update field")
}

/// A successful decode is not authorization. The caller must verify ownership,
/// readiness, freshness at actual dispatch, and hardware-specific constraints.
pub fn decode_action(packet: &[u8], now_ms: u64) -> WireResult<Action> {
    decode_packet(packet, now_ms, None).map(|(a, _)| a)
}
fn decode_packet(
    packet: &[u8],
    now_ms: u64,
    binding: Option<&[u8]>,
) -> WireResult<(Action, Option<[u8; 16]>)> {
    let mut bound = false;
    let mut command_id = None;
    if packet.len() > MAX_COMMAND_BYTES {
        return Err("oversized command");
    }
    let mut input = Reader(packet);
    let (mut outer, mut updates, mut written) = (0, 0, 0);
    let mut values = [0f32; 16];
    let mut flags = [false; 3];
    let (mut deadline, mut prefer_joint_feedback, mut version) = (0, false, 0);
    while !input.0.is_empty() {
        let tag = input.byte()?;
        let field = usize::from(tag >> 3);
        if field != 7 {
            once(&mut outer, field)?
        }
        match tag {
            10 | 18 | 26 | 34 => {
                let (start, end) = GROUPS[field - 1];
                let mut inner = Reader(input.bytes()?);
                while !inner.0.is_empty() {
                    let key = inner.byte()?;
                    let number = usize::from(key >> 3);
                    if key & 7 != 5 || number == 0 || number > end - start {
                        return Err("invalid coordinate field");
                    }
                    let index = start + number - 1;
                    once(&mut written, index)?;
                    let v = f32::from_le_bytes(inner.take(4)?.try_into().unwrap());
                    let (min, max) = match index {
                        5 | 11 => (0., 100.),
                        13..=15 => (-1., 1.),
                        _ => (-100., 100.),
                    };
                    if !(min..=max).contains(&v) {
                        return Err("coordinate outside normalized range");
                    }
                    values[index] = v;
                }
            }
            40 | 48 | 72 => {
                let idx = if field == 9 { 2 } else { field - 5 };
                flags[idx] = input.flag()?;
                written |= 1 << (16 + idx);
            }
            58 => once(&mut updates, column(input.bytes()?)?)?,
            64 => version = input.varint()?,
            80 => deadline = input.varint()?,
            88 => prefer_joint_feedback = input.flag()?,
            98 if binding.is_some() => {
                let bytes = input.bytes()?;
                bound = Some(bytes) == binding;
            }
            106 if binding.is_some() => {
                command_id = Some(
                    input
                        .bytes()?
                        .try_into()
                        .map_err(|_| "invalid command id")?,
                )
            }
            _ => return Err("unknown command field"),
        }
    }
    if version != u64::from(PROTOCOL_VERSION) {
        return Err("expected Sourccey protocol 3");
    }
    if !(1..=500).contains(&deadline.saturating_sub(now_ms)) {
        return Err("missing or invalid deadline");
    }
    if written & !updates != 0 || updates == 0 {
        return Err("missing update field");
    }
    for (i, (start, end)) in GROUPS.iter().copied().enumerate() {
        let included = updates & ((1 << end) - (1 << start)) != 0;
        if included != (outer & (1 << (i + 1)) != 0) {
            return Err("coordinate group presence mismatch");
        }
    }
    // Explicit zero-valued floats, false flags and empty but present submessages
    // are valid proto3 encodings. Only update_fields indicates patch presence.
    if updates & (1 << 18) != 0 && (!flags[2] || updates != 1 << 18) {
        return Err("invalid stop command");
    }
    if !flags[2] && binding.is_some() && (!bound || command_id.is_none()) {
        return Err("missing or foreign connector identity");
    }
    Ok((
        Action {
            values: std::array::from_fn(|i| (updates & (1 << i) != 0).then_some(values[i])),
            untorque: std::array::from_fn(|i| (updates & (1 << (16 + i)) != 0).then_some(flags[i])),
            stop: flags[2],
            expires_at_ms: deadline,
            prefer_joint_feedback,
        },
        command_id,
    ))
}

fn varint(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn group(out: &mut Vec<u8>, index: usize, values: &[Option<f32>]) -> bool {
    if !values.iter().all(|v| v.is_some_and(f32::is_finite)) {
        return false;
    }
    out.extend([((index + 1) * 8 + 2) as u8, 0]);
    let len_idx = out.len() - 1;
    for (i, v) in values.iter().enumerate() {
        let value = v.unwrap();
        if value.to_bits() != 0 {
            out.push(((i + 1) * 8 + 5) as u8);
            out.extend(value.to_le_bytes());
        }
    }
    out[len_idx] = (out.len() - len_idx - 1) as u8;
    true
}

/// Reuse a caller-owned output buffer. Images pass straight from borrowed JPEGs
/// into the protobuf packet without another codec pass, base64 or nested Vecs.
pub fn encode_observation(
    out: &mut Vec<u8>,
    values: &[Option<f32>; 16],
    cameras: &[(&str, &[u8])],
    telemetry: &Value,
    interleaved: bool,
) -> WireResult<()> {
    encode_with_lidar(out, values, cameras, telemetry, interleaved, None)
}

struct Fields<'a>(&'a Value, Option<&'a serde_json::value::RawValue>);
impl serde::Serialize for Fields<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let Some(laser) = self.1 else {
            return self.0.serialize(serializer);
        };
        let obj = self
            .0
            .as_object()
            .ok_or_else(|| serde::ser::Error::custom("expected telemetry object"))?;
        let mut map = serializer.serialize_map(Some(obj.len()))?;
        for (key, value) in obj {
            if key == "lidar" {
                map.serialize_entry(key, laser)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}
pub fn encode_with_lidar(
    out: &mut Vec<u8>,
    values: &[Option<f32>; 16],
    cameras: &[(&str, &[u8])],
    telemetry: &Value,
    interleaved: bool,
    lidar: Option<&serde_json::value::RawValue>,
) -> WireResult<()> {
    out.clear();
    if telemetry["schema_version"] != 1 || telemetry["host_time_ms"].as_u64().is_none() {
        return Err("expected telemetry.v1 and host clock");
    }
    if cameras.len() > 16 {
        return Err("too many cameras");
    }
    let mut size = 128;
    for (i, (name, jpeg)) in cameras.iter().enumerate() {
        if name.is_empty()
            || name.len() > 80
            || cameras[..i].iter().any(|(n, _)| n == name)
            || !(4..=1_048_576).contains(&jpeg.len())
            || !jpeg.starts_with(&[255, 216])
            || !jpeg.ends_with(&[255, 217])
        {
            return Err("invalid camera frame");
        }
        size += name.len() + jpeg.len() + 12;
    }
    out.reserve(1024);
    let mut present = !cameras.is_empty();
    for (i, (start, end)) in GROUPS.iter().copied().enumerate() {
        present |= group(out, i, &values[start..end]);
    }
    // Studio v1 verifies the profile and clock before admitting a camera-free
    // observation. Never manufacture motor feedback during device startup.
    if !(present
        || telemetry["capabilities"]["connector"]["version"] == 1
            && telemetry["host_time_ms"]
                .as_u64()
                .is_some_and(|t| (1..1 << 53).contains(&t)))
    {
        return Err("no complete observation");
    }
    out.extend([48, PROTOCOL_VERSION, 58]);
    // Reserve up to three bytes of length, then close the gap before JPEGs.
    let header = out.len();
    out.extend([0; 3]);
    serde_json::to_writer(&mut *out, &Fields(telemetry, lidar)).map_err(|_| "invalid telemetry")?;
    let len = out.len() - header - 3;
    if len > 131072 {
        out.clear();
        return Err("oversize telemetry");
    }
    let gap = if len < 128 {
        2
    } else if len < 16384 {
        1
    } else {
        0
    };
    if gap > 0 {
        out.copy_within(header + 3.., header + 3 - gap);
        out.truncate(out.len() - gap);
    }
    for i in 0..3 - gap {
        out[header + i] = ((len >> (7 * i)) & 127) as u8 | if i == 2 - gap { 0 } else { 128 };
    }
    if interleaved {
        out.extend([64, 1]);
    }
    // A slight increase in JPEG size should not double a multi-camera
    // allocation. Leave one page of slack for normal frame-to-frame jitter.
    if out.capacity() - out.len() < size {
        out.reserve_exact(size + 4096);
    }
    for &(name, jpeg) in cameras {
        let n = jpeg.len();
        let n_width = if n < 128 {
            1
        } else if n < 16384 {
            2
        } else {
            3
        };
        out.push(42);
        varint(out, 3 + name.len() + n_width + n);
        out.extend([10, name.len() as u8]);
        out.extend(name.as_bytes());
        out.push(18);
        varint(out, n);
        out.extend(jpeg);
    }
    Ok(())
}

/// Extract only the serialized telemetry prefix from a locally encoded
/// observation. Never scan image bytes or parse the same telemetry twice.
#[cfg(any(test, feature = "relay"))]
pub(crate) fn encoded_telemetry(packet: &[u8]) -> Option<&str> {
    let mut r = Reader(packet);
    for _ in 0..=4 {
        match r.byte().ok()? {
            10 | 18 | 26 | 34 => {
                r.bytes().ok()?;
            }
            48 if r.byte().ok()? == PROTOCOL_VERSION && r.byte().ok()? == 58 => {
                return std::str::from_utf8(r.bytes().ok()?).ok();
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests;
