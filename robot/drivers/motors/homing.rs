//! Only the installed host's explicit local homing job may use these writes.
//! Individual sync-write frames elicit no status reply. Read back each change.
use super::{invalid, Arm};
use crate::calibration::homing::Envelope;
use std::{io, thread, time::Duration};

pub(super) fn offset_word(n: i16) -> u16 {
    n.unsigned_abs() | (u16::from(n < 0) << 11)
}

impl Arm {
    fn calibration_write(&mut self, index: usize, register: u8, bytes: &[u8]) -> io::Result<()> {
        if index >= 6 || !matches!((register, bytes.len()), (55, 1) | (31, 2) | (9, 4)) {
            return Err(invalid("Invalid calibration register"));
        }
        let mut args = [0; 7];
        args[..3].copy_from_slice(&[register, bytes.len() as u8, self.side.first() + index as u8]);
        args[3..3 + bytes.len()].copy_from_slice(bytes);
        self.send(254, 0x83, &args[..3 + bytes.len()])?;
        thread::sleep(Duration::from_millis(15));
        Ok(())
    }

    pub(crate) fn check_home_settings(
        &mut self,
        from: Envelope,
        to: Envelope,
    ) -> io::Result<[[u8; 1]; 6]> {
        if self.enabled.is_some()
            || !self.released()?
            || self.envelope()? != from
            || self.read_all::<1>(33)? != [[0]; 6]
            || to
                .iter()
                .any(|&(lo, hi, n)| lo >= hi || hi > 4095 || n.unsigned_abs() > 2047)
        {
            return Err(invalid(
                "Check servo settings, mode and torque before homing",
            ));
        }
        // A previous interrupted lock transaction must be resolved before
        // the journal can be cleared, including on a no-op rollback.
        let locks = self.read_all::<1>(55)?;
        if locks.iter().any(|v| v[0] > 1) {
            return Err(invalid("Unknown EEPROM lock state"));
        }
        Ok(locks)
    }

    pub(crate) fn write_home(
        &mut self,
        from: Envelope,
        to: Envelope,
        check: &mut dyn FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let locks = self.check_home_settings(from, to)?;
        let mut expected = from;
        for i in 0..6 {
            if from[i] == to[i] {
                if locks[i] == [0] {
                    check()?;
                    self.calibration_write(i, 55, &[1])?;
                }
                continue;
            }
            check()?;
            if !self.released()? {
                return Err(invalid("Torque changed during homing"));
            }
            check()?;
            let (lo, hi, n) = to[i];
            let result: io::Result<()> = (|| {
                self.calibration_write(i, 55, &[0])?;
                if self.read_all::<1>(55)?[i] != [0] {
                    return Err(invalid("EEPROM unlock failed"));
                }
                if n != from[i].2 {
                    check()?;
                    self.calibration_write(i, 31, &offset_word(n).to_le_bytes())?;
                }
                if (lo, hi) != (from[i].0, from[i].1) {
                    let [a, b] = lo.to_le_bytes();
                    let [c, d] = hi.to_le_bytes();
                    check()?;
                    self.calibration_write(i, 9, &[a, b, c, d])?;
                }
                Ok(())
            })();
            // Always attempt to re-lock even after a write error.
            self.calibration_write(i, 55, &[1])?;
            if self.read_all::<1>(55)?[i] != [1] {
                return Err(invalid("EEPROM lock unconfirmed"));
            }
            result?;
            expected[i] = to[i];
            if self.envelope()? != expected || !self.released()? {
                return Err(invalid("Homing readback failed"));
            }
        }
        if self.read_all::<1>(55)? != [[1]; 6] || !self.released()? {
            return Err(invalid("Servo lock or torque state unconfirmed"));
        }
        Ok(())
    }
}

#[test]
fn signed_offset_encoding() {
    for (n, w) in [
        (0, 0),
        (2047, 2047),
        (-2047, 4095),
        (-443, 2491),
        (540, 540),
    ] {
        assert_eq!(offset_word(n), w);
    }
}
