//! BQ34Z100 with the stock 12.5 mΩ shunt. No data flash writes.
#![cfg(any(target_os = "linux", test))]
use crate::telemetry::i2c::Bus;
use serde_json::{json, Value};
use std::io;

pub(crate) fn read(bus: &impl Bus) -> io::Result<Value> {
    const ADDR: u8 = 0x55;
    let word = |reg| bus.read(ADDR, reg).map(u16::from_le_bytes);
    let [soc] = bus.read(ADDR, 0x02)?;
    let [max_error] = bus.read(ADDR, 0x03)?;
    let left = word(0x04)?;
    let full = word(0x06)?;
    let voltage = word(0x08)?;
    if matches!(voltage, 0 | 65535) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid battery voltage",
        ));
    }
    let current = word(0x0a)? as i16;
    // Read-only CHEM_ID subcommand, little endian.
    bus.write(ADDR, &[0, 8, 0])?;
    let chem_id = word(0)?;
    // Retain both unsmoothed words for diagnostics even if the ratio is
    // inconsistent. A charge conflict does not imply a disconnected gauge.
    let raw_left = word(0x68).ok();
    let raw_full = word(0x6a).ok();
    // The two capacity counters can cross at full charge. Accept only
    // readings that still round to the same whole percent on both pairs.
    let at_full = soc == 100 && full != u16::MAX && left == full && full > 0;
    let raw = raw_left
        .zip(raw_full)
        .filter(|(a, b)| {
            *b > 0
                && *b < u16::MAX
                && *a < u16::MAX
                && (a <= b || (at_full && u32::from(a - b) * 200 < u32::from(*b)))
        })
        .map(|(a, b)| 100. * a.min(b) as f64 / b as f64);
    let conflict =
        full == 0 || left > full || soc > 100 || !raw.is_some_and(|r| (r - soc as f64).abs() < 15.);
    let mut data = json!({
        "voltage": voltage as f64/1000.,
        "current_a": current as f64/1000.,
        "state_of_charge": soc.min(100),
        "remaining_capacity_ah": left as f64/1000.,
        "max_capacity_ah": full as f64/1000.,
        "max_error": max_error.min(100),
        "chem_id":chem_id, "unfiltered_state_of_charge":raw.map(|r|(r*100.).round()/100.),
        "unfiltered_remaining_mah":raw_left, "unfiltered_full_charge_mah":raw_full,
        "charge_conflict":conflict,
    });
    if conflict {
        for key in [
            "state_of_charge",
            "remaining_capacity_ah",
            "max_capacity_ah",
        ] {
            data[format!("filtered_{key}")] = data[key].take();
            data[key] = json!(-1);
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Gauge(u16, u16);
    struct Full(u16);
    impl Bus for Full {
        fn read<const N: usize>(&self, a: u8, r: u8) -> io::Result<[u8; N]> {
            let word: u16 = match r {
                2 => 100,
                4 | 6 => 12572,
                0x68 => self.0,
                0x6a => 12560,
                _ => return Gauge(0, 13928).read(a, r),
            };
            Ok(word.to_le_bytes()[..N].try_into().unwrap())
        }
        fn write(&self, a: u8, v: &[u8]) -> io::Result<()> {
            Gauge(0, 13928).write(a, v)
        }
    }
    #[test]
    fn full_pack_allows_only_sub_half_percent_overrun() {
        for left in [12560, 12573, 12622] {
            let d = read(&Full(left)).unwrap();
            assert_eq!(d["charge_conflict"], false);
            assert_eq!(d["state_of_charge"], 100);
            assert_eq!(d["unfiltered_remaining_mah"], left);
            assert_eq!(d["unfiltered_state_of_charge"], 100.);
        }
        for left in [12623, u16::MAX] {
            assert_eq!(read(&Full(left)).unwrap()["charge_conflict"], true);
        }
    }
    impl Bus for Gauge {
        fn read<const N: usize>(&self, a: u8, r: u8) -> io::Result<[u8; N]> {
            assert_eq!(a, 0x55);
            let word = match r {
                0 => 42,
                2 => 65,
                3 => 3,
                4 => 650,
                6 => 1000,
                8 => self.1,
                10 => (-250i16) as u16,
                0x68 => self.0,
                0x6a => 1000,
                _ => panic!(),
            };
            Ok(word.to_le_bytes()[..N].try_into().unwrap())
        }
        fn write(&self, a: u8, v: &[u8]) -> io::Result<()> {
            assert_eq!(a, 0x55);
            assert_eq!(v, &[0, 8, 0]);
            Ok(())
        }
    }
    #[test]
    fn signed_current_and_filtered_charge() {
        let d = read(&Gauge(650, 23900)).unwrap();
        assert_eq!(d["voltage"], 23.9);
        assert_eq!(d["current_a"], -0.25);
        assert_eq!(d["state_of_charge"], 65);
        assert_eq!(d["remaining_capacity_ah"], 0.65);
        for raw in [500, 1001] {
            let d = read(&Gauge(raw, 23000)).unwrap();
            assert_eq!(d["state_of_charge"], -1);
            assert_eq!(d["charge_conflict"], true);
            assert_eq!(d["unfiltered_remaining_mah"], raw);
            assert_eq!(d["unfiltered_full_charge_mah"], 1000);
            assert_eq!(d["filtered_state_of_charge"], 65);
        }
        assert!(read(&Gauge(650, 0)).is_err());
    }
}
