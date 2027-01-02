//! Pi 5 BCM wiring from sourccey_dc_motors_config. Use the native lgpio
//! runtime already used by gpiozero. No Python, shell or helper process.
//! ABI: https://github.com/joan2937/lg/blob/master/lgpio.h
use super::invalid;
use crate::calibration::LiftCalibration;
use libloading::Library;
use std::{
    io::{self, Error, ErrorKind},
    sync::OnceLock,
};
const PINS: [[i32; 2]; 5] = [[17, 27], [23, 22], [24, 25], [26, 16], [5, 6]];

type Open = unsafe extern "C" fn(i32) -> i32;
type Claim = unsafe extern "C" fn(i32, i32, i32, i32) -> i32;
type Pwm = unsafe extern "C" fn(i32, i32, f32, f32, i32, i32) -> i32;
type Pin = unsafe extern "C" fn(i32, i32, i32) -> i32;
type Xfer = unsafe extern "C" fn(i32, *const u8, *mut u8, i32) -> i32;
struct Api {
    open: Open,
    close: Open,
    claim: Claim,
    write: Pin,
    pwm: Pwm,
    spi_open: Claim,
    spi_close: Open,
    xfer: Xfer,
    _lib: Library,
}
fn api() -> io::Result<&'static Api> {
    if !cfg!(target_os = "linux") {
        return Err(ErrorKind::Unsupported.into());
    }
    static API: OnceLock<Result<Api, libloading::Error>> = OnceLock::new();
    // SAFETY: all signatures match lgpio.h. Retain the library for process
    // lifetime, including lgpio worker threads that run after chip close.
    API.get_or_init(|| unsafe {
        let lib = Library::new("liblgpio.so.1").or_else(|_| Library::new("liblgpio.so"))?;
        Ok(Api {
            open: *lib.get(b"lgGpiochipOpen")?,
            close: *lib.get(b"lgGpiochipClose")?,
            claim: *lib.get(b"lgGpioClaimOutput")?,
            write: *lib.get(b"lgGpioWrite")?,
            pwm: *lib.get(b"lgTxPwm")?,
            spi_open: *lib.get(b"lgSpiOpen")?,
            spi_close: *lib.get(b"lgSpiClose")?,
            xfer: *lib.get(b"lgSpiXfer")?,
            _lib: lib,
        })
    })
    .as_ref()
    .map_err(|err| Error::new(ErrorKind::NotFound, err.to_string()))
}

fn check(code: i32) -> io::Result<i32> {
    if code < 0 {
        Err(Error::other(format!("lgpio error {code}")))
    } else {
        Ok(code)
    }
}

/// Front left, front right, rear left, rear right. Inputs are normalized
/// body velocities in the same frame as the Sourccey follower.
pub fn wheels(x: f64, y: f64, theta: f64, invert_forward: bool) -> io::Result<[f64; 4]> {
    if ![x, y, theta].iter().all(|v| (-1.0..=1.0).contains(v)) {
        return Err(invalid("invalid normalized velocity"));
    }
    let x = if invert_forward { -x } else { x };
    Ok([x - y + theta, -x - y + theta, x + y + theta, -x + y + theta].map(|v| v.clamp(-1., 1.)))
}
/// Inverse mixer for reported commands only, not encoder measurements.
pub fn body_velocity([fl, fr, rl, rr]: [f64; 4], invert_forward: bool) -> [f64; 3] {
    let x = (fl - fr + rl - rr) * 0.25;
    [
        if invert_forward { -x } else { x },
        (-fl - fr + rl + rr) * 0.25,
        (fl + fr + rl + rr) * 0.25,
    ]
}
#[derive(Default)]
struct Lift {
    goal: Option<f64>,
    previous: f64,
    settled: bool,
}
impl Lift {
    fn command(&mut self, position: f64, target: f64) -> io::Result<f64> {
        if !(-100.0..=100.0).contains(&position) || !(-100.0..=100.0).contains(&target) {
            return Err(invalid("invalid lift position"));
        }
        let error = target - position;
        if self.goal != Some(target) {
            self.goal = Some(target);
            self.settled = false;
        } else if self.previous * error < 0. {
            self.settled = true;
        }
        self.previous = error;
        if self.settled || error.abs() <= 0.75 {
            self.settled = true;
            return Ok(0.);
        }
        // Production lift motor polarity is reversed relative to the ADC.
        Ok(-error.signum() * (0.82 + 0.035 * (error.abs() - 0.75)).min(1.))
    }
}

pub struct Base {
    api: &'static Api,
    handle: i32,
    invert: bool,
    lift: Lift,
    active: [Option<i32>; 5],
}
impl Base {
    /// Only call after explicit hardware authorization and the process lock.
    /// Caller must confirm which gpiochip is the Pi's RP1 header.
    pub fn open(chip: i32, invert_forward: bool) -> io::Result<Self> {
        let api = api()?;
        // SAFETY: the chip handle is checked, and closed on every failure.
        let handle = check(unsafe { (api.open)(chip) })?;
        for pin in PINS.into_iter().flatten() {
            if let Err(err) = check(unsafe { (api.claim)(handle, 0, pin, 0) }) {
                unsafe {
                    (api.close)(handle);
                }
                return Err(err);
            }
        }
        Ok(Self {
            api,
            handle,
            invert: invert_forward,
            lift: Lift::default(),
            active: [None; 5],
        })
    }
    fn zero(&mut self, index: usize) -> io::Result<()> {
        if let Some(pin) = self.active[index] {
            // SAFETY: only successfully claimed BCM pins can become active.
            let cancel = check(unsafe { (self.api.pwm)(self.handle, pin, 0., 0., 0, 0) });
            let low = check(unsafe { (self.api.write)(self.handle, pin, 0) });
            cancel.and(low)?;
            self.active[index] = None;
        }
        Ok(())
    }
    fn apply(&mut self, index: usize, value: f64) -> io::Result<()> {
        // Cancel any previous pulse train *before* energizing the opposite pin.
        self.zero(index)?;
        if value == 0. {
            return Ok(());
        }
        let pin = PINS[index][usize::from(value < 0.)];
        self.active[index] = Some(pin);
        // SAFETY: finite pulses on claimed outputs only. A motion worker must
        // refresh at 50 Hz. No infinite PWM on loss of command processing.
        let duty = (value.abs() * 100.).min(98.) as f32;
        check(unsafe { (self.api.pwm)(self.handle, pin, 10000., duty, 0, 600) })?;
        Ok(())
    }
    pub fn drive(&mut self, x: f64, y: f64, theta: f64) -> io::Result<()> {
        let result = wheels(x, y, theta, self.invert).and_then(|mix| {
            for (i, value) in mix.into_iter().enumerate() {
                self.apply(i, value)?;
            }
            Ok(())
        });
        if result.is_err() {
            self.stop()?;
        }
        result
    }
    pub fn lift(&mut self, position: f64, target: f64) -> io::Result<()> {
        let result = self
            .lift
            .command(position, target)
            .and_then(|value| self.apply(4, value));
        if result.is_err() {
            self.stop_lift()?;
        }
        result
    }
    pub(crate) fn seek(&mut self, up: bool) -> io::Result<()> {
        self.apply(4, if up { -1.0 } else { 1.0 })
    }
    pub fn stop_lift(&mut self) -> io::Result<()> {
        self.lift = Lift::default();
        self.zero(4)
    }
    pub fn stop(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        for index in 0..4 {
            result = result.and(self.zero(index));
        }
        result.and(self.stop_lift())
    }
}
impl Drop for Base {
    fn drop(&mut self) {
        let _ = self.stop();
        unsafe {
            (self.api.close)(self.handle);
        }
    }
}

pub struct LiftSensor {
    api: &'static Api,
    handle: i32,
    previous: Option<f64>,
}
impl LiftSensor {
    pub fn open() -> io::Result<Self> {
        let api = api()?;
        // SAFETY: SPI0 CE0, mode 0. Closed by Drop.
        let handle = check(unsafe { (api.spi_open)(0, 0, 1_000_000, 0) })?;
        Ok(Self {
            api,
            handle,
            previous: None,
        })
    }
    pub fn read(&mut self, cal: &LiftCalibration) -> io::Result<f64> {
        let value = cal.position(self.adc()?)?;
        self.check_feedback(value)
    }
    /// Keep the ADC count and checked position from the same physical sample.
    pub(crate) fn read_qa(&mut self, cal: &LiftCalibration) -> io::Result<(u16, f64)> {
        let raw = self.adc()?;
        let position = self.check_feedback(cal.qa_position(raw)?)?;
        Ok((raw, position))
    }
    fn check_feedback(&mut self, value: f64) -> io::Result<f64> {
        if self.previous.is_some_and(|x| (value - x).abs() > 40.) {
            return Err(invalid("unstable lift ADC feedback"));
        }
        self.previous = Some(value);
        Ok(value)
    }
    pub(crate) fn adc(&mut self) -> io::Result<u16> {
        let mut total = 0u32;
        let mut low = 1023;
        let mut high = 0;
        for _ in 0..10 {
            let tx = [1, 0x90, 0]; // MCP3008 single-ended channel 1
            let mut rx = [0u8; 3];
            // SAFETY: independent three-byte buffers remain live through transfer.
            if check(unsafe { (self.api.xfer)(self.handle, tx.as_ptr(), rx.as_mut_ptr(), 3) })? != 3
            {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            let raw = u16::from_be_bytes([rx[1] & 3, rx[2]]);
            low = low.min(raw);
            high = high.max(raw);
            total += u32::from(raw);
        }

        if low == 0 || high == 1023 || high - low > 64 {
            return Err(invalid("unstable lift ADC feedback"));
        }
        Ok(((total + 5) / 10) as u16)
    }
}
impl Drop for LiftSensor {
    fn drop(&mut self) {
        unsafe {
            (self.api.spi_close)(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixer_matches_mecanum_wiring() {
        assert_eq!(wheels(1., 0., 0., false).unwrap(), [1., -1., 1., -1.]);
        assert_eq!(wheels(0., 1., 0., false).unwrap(), [-1., -1., 1., 1.]);
        assert_eq!(wheels(1., 1., 1., false).unwrap(), [1., -1., 1., 1.]);
        for invert in [false, true] {
            assert_eq!(
                body_velocity(wheels(0.25, 0.125, -0.25, invert).unwrap(), invert),
                [0.25, 0.125, -0.25]
            );
        }
        assert!(wheels(f64::NAN, 0., 0., false).is_err());
        assert!(wheels(0., 0., 1.1, true).is_err());
    }
    #[test]
    fn lift_settles_on_overshoot_until_new_target() {
        let mut lift = Lift::default();
        assert_eq!(lift.command(0., 10.).unwrap(), -1.);
        assert_eq!(lift.command(11., 10.).unwrap(), 0.);
        assert_eq!(lift.command(12., 10.).unwrap(), 0.);
        assert_eq!(lift.command(10., -100.).unwrap(), 1.);
        assert_eq!(lift.command(-99.5, -100.).unwrap(), 0.);
        assert!(lift.command(f64::NAN, 1.).is_err());
        assert!(lift.command(0., 101.).is_err());
    }
}
