//! Explicit offline bench tools. No control, maintenance or network dispatch.
use super::{
    feetech::{checksum, read_chunk},
    invalid, Arm, Side, MODEL,
};
use crate::calibration::JOINTS;
use serde_json::{json, Value};
use std::{
    io::{self, ErrorKind},
    thread::sleep,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_millis(20);
const ACK: Duration = Duration::from_millis(50);

// Do not use a map keyed by address. Each response is an observation,
// and even identical responses within one request must remain visible.
fn decode(data: &[u8], id: u8, width: usize) -> io::Result<Vec<u16>> {
    let mut values = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        if rest.len() < 6 || rest[..3] != [255, 255, id] {
            return Err(invalid(
                "Unexpected or overlapping replies. Isolate motors.",
            ));
        }
        let len = usize::from(rest[3]) + 4;
        if len < 6 || len > rest.len() || checksum(&rest[2..len]) != 0 {
            return Err(invalid("Damaged reply. Check for bus collisions."));
        }
        if rest[4] != 0 {
            return Err(io::Error::other(format!(
                "Motor {id}: servo fault 0x{:02X}",
                rest[4]
            )));
        }
        if len != width + 6 {
            return Err(invalid("Unexpected payload during ID setup"));
        }
        values.push(if width == 1 {
            rest[5] as u16
        } else {
            u16::from_le_bytes([rest[5], rest[6]])
        });
        rest = &rest[len..];
    }
    Ok(values)
}

fn sample(arm: &mut Arm, id: u8, reg: u8) -> io::Result<Vec<u16>> {
    let width = if reg == 3 { 2 } else { 1 };
    arm.send(id, 2, &[reg, width])?;
    let wire = collect_window(arm, WINDOW)?;
    decode(&wire, id, width as usize)
}

fn collect_window(arm: &mut Arm, timeout: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut wire = [0; 256];
    let mut used = 0;
    loop {
        if used == wire.len() {
            return Err(invalid("Too much traffic during ID setup"));
        }
        match read_chunk(&mut arm.port, &mut wire[used..], deadline) {
            Ok(n) => used += n,
            Err(e) if e.kind() == ErrorKind::TimedOut => break,
            Err(e) => return Err(e),
        }
    }
    Ok(wire[..used].to_vec())
}

// A scan is descriptive. Preserve readable replies on both sides of a
// collision. Writes always require the stricter decoder above.
fn scan_window(mut bytes: &[u8], id: u8) -> Value {
    let mut replies = vec![];
    let mut skipped = 0;
    while bytes.len() >= 6 {
        let n = usize::from(bytes[3]) + 4;
        if bytes[..3] != [255, 255, id]
            || !matches!(n, 6 | 8)
            || n > bytes.len()
            || checksum(&bytes[2..n]) != 0
        {
            bytes = &bytes[1..];
            skipped += 1;
            continue;
        }
        let model = (n == 8 && bytes[4] == 0).then(|| u16::from_le_bytes([bytes[5], bytes[6]]));
        replies.push(json!({"status":bytes[4],"model":model}));
        bytes = &bytes[n..];
    }
    json!({"replies":replies,"unparsedBytes":skipped+bytes.len()})
}

#[derive(Clone, Copy)]
enum Change {
    Split(u8),
    Assign(usize),
}

fn matches_all(values: &[u16], expected: u16) -> bool {
    !values.is_empty() && values.iter().all(|&v| v == expected)
}

fn inspect(arm: &mut Arm, id: u8, isolated: Option<u16>) -> io::Result<Vec<u16>> {
    let models = sample(arm, id, 3)?;
    if models.is_empty() {
        return Ok(models);
    }
    if models.iter().any(|m| !MODEL.contains(m)) || isolated.is_some_and(|m| models != [m]) {
        return Err(invalid(
            "Unexpected servo model or multiple replies, verify isolation",
        ));
    }
    for (reg, value) in [(5, id as u16), (40, 0), (55, 1)] {
        let replies = sample(arm, id, reg)?;
        if !matches_all(&replies, value) || (isolated.is_some() && replies.len() != 1) {
            return Err(io::Error::other(format!(
                "Motor {id}: register {reg} expected {value}, got {replies:?}"
            )));
        }
    }
    Ok(models)
}

// Like Python's writeTxRx, advance on the first valid acknowledgement.
// A reply does not identify which listeners will apply the next packet.
fn write_ack(arm: &mut Arm, id: u8, reg: u8, value: u8) -> io::Result<()> {
    arm.send(id, 3, &[reg, value])?;
    arm.receive_one::<0>(id, Instant::now() + ACK)?;
    Ok(())
}

fn change(
    arm: &mut Arm,
    source: u8,
    mode: Change,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<Value> {
    let (target, expected) = match mode {
        Change::Split(temp) => (temp, None),
        Change::Assign(i) => (arm.side.first() + i as u8, Some(MODEL[i])),
    };
    if source == target {
        return Err(invalid("Source and destination must differ"));
    }
    let mut before = vec![];
    for _ in 0..2 {
        if !sample(arm, target, 3)?.is_empty() {
            return Err(invalid("Destination ID already responds"));
        }
        let models = inspect(arm, source, expected)?;
        if models.is_empty() {
            return Err(invalid("No source response"));
        }
        before.extend(models);
    }
    check()?;
    write_ack(arm, source, 40, 0)?;
    let attempt = (|| {
        check()?;
        write_ack(arm, source, 55, 0)?;
        check()?;
        // A write can be acknowledged from either address. Accept a lost
        // ACK only subject to the subsequent locked readback on both IDs.
        arm.send(source, 3, &[5, target])?;
        for reply in collect_window(arm, ACK)?.chunks(6) {
            if reply.len() != 6 || ![source, target].contains(&reply[2]) {
                return Err(invalid("Unexpected ID write acknowledgement"));
            }
            super::feetech::validate_reply(reply, reply[2], 0)?;
        }
        Ok(())
    })();
    sleep(Duration::from_millis(20));
    // A missing ACK leaves either address possible. Lock both in a
    // single sync write even when the transaction reported an error.
    arm.send(254, 0x83, &[55, 1, source, 1, target, 1])
        .map_err(|e| {
            io::Error::other(format!(
                "EEPROM relock unconfirmed: {e}. Keep the bench isolated."
            ))
        })?;
    sleep(Duration::from_millis(20));
    let old = inspect(arm, source, expected)?;
    let new = inspect(arm, target, expected)?;
    attempt?;
    if new.is_empty() || old.is_empty() != expected.is_some() {
        return Err(io::Error::other(format!("ID change unconfirmed. ID {source}: {old:?}, ID {target}: {new:?}. Isolate and rescan before another write.")));
    }
    for (id, models) in [(source, &old), (target, &new)] {
        if sample(arm, id, 3)? != *models {
            return Err(invalid("Unstable ID readback. Isolate and rescan."));
        }
    }
    Ok(
        json!({"source":source,"target":target,"sourceBefore":before,"sourceAfter":old,"targetAfter":new,
        "result":if expected.is_some() {"isolated_address_verified"} else {"both_addresses_respond"},
        "physicalMotorCount":null}),
    )
}

pub fn run(args: &[String], check: &dyn Fn() -> io::Result<()>) -> io::Result<Value> {
    let usage = || {
        invalid("Expected --feetech-ids left|right scan ID | split ID TEMP --bench-all-may-change | assign ID JOINT --isolated")
    };
    let [side, op, source, rest @ ..] = args else {
        return Err(usage());
    };
    let side = match side.as_str() {
        "left" => Side::Left,
        "right" => Side::Right,
        _ => return Err(usage()),
    };
    let id = source
        .parse::<u8>()
        .ok()
        .filter(|&i| i < 254)
        .ok_or_else(usage)?;
    let mode = match (op.as_str(), rest) {
        ("scan", []) => None,
        ("split", [dest, flag]) if flag == "--bench-all-may-change" => {
            let temp = dest
                .parse::<u8>()
                .ok()
                .filter(|i| (20..=39).contains(i))
                .ok_or_else(usage)?;
            Some(Change::Split(temp))
        }
        ("assign", [joint, flag]) if flag == "--isolated" => {
            let i = JOINTS.iter().position(|j| j == joint).ok_or_else(usage)?;
            Some(Change::Assign(i))
        }
        _ => return Err(usage()),
    };
    let mut arm = Arm::open_for_calibration(side)?;
    if let Some(mode) = mode {
        return change(&mut arm, id, mode, check);
    }
    let mut observations = vec![];
    for _ in 0..5 {
        check()?;
        arm.send(id, 2, &[3, 2])?;
        observations.push(scan_window(&collect_window(&mut arm, WINDOW)?, id));
    }
    Ok(json!({"address":id,"windows":observations,"physicalMotorCount":null}))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::motors::{feetech::packet, tests::pair};
    use std::io::{Read, Write};

    #[test]
    fn id_capture_retains_repeats_and_rejects_a_fault_or_collision() {
        let mut wire = [0; 24];
        packet(1, 0, &777u16.to_le_bytes(), &mut wire);
        packet(1, 0, &777u16.to_le_bytes(), &mut wire[8..]);
        packet(1, 0, &2825u16.to_le_bytes(), &mut wire[16..]);
        assert_eq!(decode(&wire, 1, 2).unwrap(), [777, 777, 2825]);
        assert!(decode(&wire[..23], 1, 2).is_err());
        assert!(decode(&wire, 2, 2).is_err());
        packet(1, 8, &[], &mut wire[8..]);
        assert!(decode(&wire[..14], 1, 2)
            .unwrap_err()
            .to_string()
            .contains("0x08"));
        wire[7] ^= 1;
        assert!(decode(&wire[..8], 1, 2).is_err());
        let scan = scan_window(&wire, 1);
        assert_eq!(scan["unparsedBytes"], 10);
        assert_eq!(scan["replies"][0]["status"], 8);
        assert_eq!(scan["replies"][1]["model"], 2825);
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Outcome {
        Some,
        All,
        None,
        Occupied,
        Active,
        Isolated,
        LostUnlock,
        Duplicate,
        Cancel,
        LostAck,
        TargetFault,
    }
    #[test]
    fn id_bench_checks_split_all_none_occupied_torque_unlock_and_isolation() {
        use Outcome::*;
        for outcome in [
            Some,
            All,
            None,
            Occupied,
            Active,
            Isolated,
            LostUnlock,
            Duplicate,
            Cancel,
            LostAck,
            TargetFault,
        ] {
            let (mut port, slave) = pair();
            let single = matches!(outcome, Isolated | Duplicate);
            let target = if single { 6 } else { 20 };
            let peer = std::thread::spawn(move || {
                let mut ids = if outcome == Isolated {
                    vec![1]
                } else {
                    vec![1, 1]
                };
                if outcome == Occupied {
                    ids.push(target);
                }
                let mut locked = true;
                let mut writes = vec![];
                let mut head = [0; 4];
                while port.read_exact(&mut head).is_ok() {
                    let id = head[2];
                    let mut body = vec![0; head[3] as usize];
                    port.read_exact(&mut body).unwrap();
                    assert_eq!(checksum(&[&head[2..], &body[..]].concat()), 0);
                    let reg = body[1];
                    let mut buf = [0; 16];
                    match body[0] {
                        2 => {
                            let value: u16 = match reg {
                                3 => 777,
                                5 => id.into(),
                                40 => u16::from(outcome == Active),
                                55 => u16::from(locked),
                                _ => panic!(),
                            };
                            for _ in ids.iter().filter(|&&m| m == id) {
                                let n = packet(
                                    id,
                                    0,
                                    &value.to_le_bytes()[..body[2] as usize],
                                    &mut buf,
                                );
                                port.write_all(&buf[..n]).unwrap();
                            }
                        }
                        3 => {
                            assert_eq!(id, 1);
                            writes.push((reg, body[2]));
                            match (reg, body[2]) {
                                (40, 0) => {}
                                (55, 0) => {
                                    locked = false;
                                    if outcome == LostUnlock {
                                        continue;
                                    }
                                }
                                (5, dest) if dest == target && !locked => match outcome {
                                    Some | LostAck | TargetFault => ids[0] = target,
                                    All | Isolated => ids.fill(target),
                                    None => {}
                                    _ => panic!(),
                                },
                                _ => panic!(),
                            }
                            if reg == 5 && outcome == LostAck {
                                continue;
                            }
                            let n = if reg == 5 && outcome == TargetFault {
                                packet(target, 8, &[], &mut buf)
                            } else {
                                packet(id, 0, &[], &mut buf)
                            };
                            port.write_all(&buf[..n]).unwrap();
                        }
                        0x83 => {
                            assert_eq!(id, 254);
                            assert_eq!(&body[1..7], &[55, 1, 1, 1, target, 1]);
                            locked = true;
                        }
                        _ => panic!(),
                    }
                }
                assert!(locked);
                writes
            });
            let mut arm = Arm {
                side: Side::Left,
                port: slave,
                enabled: Option::None,
                calibration_reads: true,
            };
            let mode = if single {
                Change::Assign(5)
            } else {
                Change::Split(target)
            };
            let checks = std::cell::Cell::new(0);
            let result = change(&mut arm, 1, mode, &|| {
                checks.set(checks.get() + 1);
                if outcome == Cancel && checks.get() == 3 {
                    return Err(io::Error::other("cancelled"));
                }
                Ok(())
            });
            drop(arm);
            let writes = peer.join().unwrap();
            assert_eq!(
                result.is_ok(),
                matches!(outcome, Some | Isolated | LostAck),
                "{outcome:?}: {result:?}"
            );
            match outcome {
                Occupied | Active | Duplicate => assert!(writes.is_empty()),
                LostUnlock | Cancel => assert_eq!(writes, [(40, 0), (55, 0)]),
                _ => assert_eq!(writes, [(40, 0), (55, 0), (5, target)]),
            }
        }
    }
}
