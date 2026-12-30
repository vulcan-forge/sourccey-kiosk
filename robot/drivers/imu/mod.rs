//! ST DS12814 and DS9463 register maps. LSM6DSOX and LIS3MDL only.
#![cfg(any(target_os = "linux", test))]
use crate::telemetry::i2c::Bus;
use serde_json::{json, Value};
use std::io;

const IMU: u8 = 0x6a;
const MAG: u8 = 0x1c;

pub(crate) fn configure(bus: &impl Bus) -> io::Result<()> {
    if bus.read(IMU, 0x0f)? != [0x6c] || bus.read(MAG, 0x0f)? != [0x3d] {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported LSM6DSOX/LIS3MDL identity",
        ));
    }
    for (device, reg, value) in [
        (IMU, 0x12, 0x44), // block data update, auto increment
        (IMU, 0x10, 0x38), // 52 Hz, ±4 g
        (IMU, 0x11, 0x30), // 52 Hz, ±250 dps
        (MAG, 0x20, 0x74), // ultra-high performance XY, 20 Hz
        (MAG, 0x21, 0x00), // ±4 gauss
        (MAG, 0x23, 0x0c), // ultra-high performance Z
        (MAG, 0x24, 0x40), // block data update
        (MAG, 0x22, 0x00), // continuous conversion
    ] {
        bus.write(device, &[reg, value])?;
        if bus.read(device, reg)? != [value] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IMU settings mismatch",
            ));
        }
    }
    Ok(())
}

pub(crate) fn read(bus: &impl Bus, timestamp_ns: u64) -> io::Result<Value> {
    if bus.read::<1>(IMU, 0x1e)?[0] & 3 != 3 || bus.read::<1>(MAG, 0x27)?[0] & 8 == 0 {
        return Err(io::Error::from(io::ErrorKind::WouldBlock));
    }
    let raw = bus.read::<14>(IMU, 0x20)?;
    let mag = bus.read::<6>(MAG, 0x28 | 0x80)?; // LIS3MDL auto increment
    let vec3 = |b: &[u8], scale: f64| {
        [0, 2, 4].map(|i| i16::from_le_bytes([b[i], b[i + 1]]) as f64 * scale)
    };
    Ok(json!({
        "timestamp_ns":timestamp_ns,
        "accel_m_s2":vec3(&raw[8..], 0.000122*9.80665),
        "gyro_rad_s":vec3(&raw[2..], 0.00875_f64.to_radians()),
        "mag_uT":vec3(&mag,100./6842.),
        "temperature_c":25.+i16::from_le_bytes([raw[0],raw[1]]) as f64/256.,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Stub(Cell<(u8, u8, u8)>, u8);
    impl Bus for Stub {
        fn read<const N: usize>(&self, a: u8, r: u8) -> io::Result<[u8; N]> {
            let mut data = [0; N];
            match (a, r) {
                (IMU, 15) => data[0] = self.1,
                (MAG, 15) => data[0] = 0x3d,
                (IMU, 0x1e) => data[0] = 3,
                (MAG, 0x27) => data[0] = 8,
                (IMU, 0x20) => {
                    data.copy_from_slice(&[0, 1, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 0, 0, 0, 0])
                }
                (MAG, 0xa8) => data[0..2].copy_from_slice(&6842i16.to_le_bytes()),
                _ => {
                    let (x, y, z) = self.0.get();
                    assert_eq!((a, r), (x, y));
                    data[0] = z
                }
            }
            Ok(data)
        }
        fn write(&self, a: u8, v: &[u8]) -> io::Result<()> {
            self.0.set((a, v[0], v[1]));
            Ok(())
        }
    }
    #[test]
    fn identity_before_write_and_unit_conversion() {
        let mut bus = Stub(Cell::default(), 0);
        assert!(configure(&bus).is_err());
        assert_eq!(bus.0.get(), (0, 0, 0));
        bus.1 = 0x6c;
        configure(&bus).unwrap();
        let d = read(&bus, 123).unwrap();
        assert_eq!(d["temperature_c"], 26.);
        assert_eq!(d["accel_m_s2"][0], 0.000122 * 9.80665);
        assert_eq!(d["gyro_rad_s"][1], -0.00875_f64.to_radians());
        assert!((d["mag_uT"][0].as_f64().unwrap() - 100.).abs() < 1e-10);
    }
}
