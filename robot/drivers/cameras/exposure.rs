//! Optional dim-room profile for the Innomaker U20CAM. Keep all control I/O
//! on the owner's stream-open path. Never adjust gain from frame callbacks.
const MODE: u32 = 0x009a0901;
const EXPOSURE: u32 = 0x009a0902;
const DYNAMIC: u32 = 0x009a0903;
const GAMMA: u32 = 0x00980910;
const GAIN: u32 = 0x00980913;
const TARGET: [(u32, u32); 4] = [(MODE, 1), (EXPOSURE, 330), (DYNAMIC, 0), (GAMMA, 140)];

pub(super) trait Controls {
    fn read(&self, id: u32) -> Option<u32>;
    fn write(&self, id: u32, value: u32) -> bool;
}

pub(super) struct Profile<C: Controls> {
    device: C,
    original: [u32; 4],
    changed: usize,
}
impl<C: Controls> Profile<C> {
    pub(super) fn apply(device: C, interval: Option<(u32, u32)>) -> Option<Self> {
        // Preserve operator-specified gain. Gain writes on this model can
        // severely darken the image even at the maximum reported setting.
        if !interval.is_some_and(|(n, d)| n != 0 && n.checked_mul(30) == Some(d))
            || device.read(GAIN) != Some(0)
        {
            return None;
        }
        let mut original = [0; 4];
        for (i, (id, _)) in TARGET.iter().enumerate() {
            original[i] = device.read(*id)?;
        }
        let mut guard = Self {
            device,
            original,
            changed: 0,
        };
        for (i, (id, want)) in TARGET.into_iter().enumerate() {
            guard.changed = i + 1;
            if guard.device.read(id) != Some(want) && !guard.device.write(id, want) {
                return None;
            }
        }
        for (id, want) in TARGET {
            if guard.device.read(id) != Some(want) {
                return None;
            }
        }
        Some(guard)
    }
}
impl<C: Controls> Drop for Profile<C> {
    fn drop(&mut self) {
        // Restore the exposure time before returning to automatic mode.
        for i in (0..self.changed).rev() {
            let id = TARGET[i].0;
            if self.device.read(id) != Some(self.original[i])
                && !self.device.write(id, self.original[i])
            {
                eprintln!("Could not restore camera control {id:#x}");
            }
        }
    }
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
impl Controls for std::os::fd::RawFd {
    fn read(&self, id: u32) -> Option<u32> {
        let mut ctrl = [id, 0];
        super::v4l2::call(*self, 27, &mut ctrl).ok()?;
        Some(ctrl[1])
    }
    fn write(&self, id: u32, value: u32) -> bool {
        super::v4l2::call(*self, 28, &mut [id, value]).is_ok()
    }
}

// One sparse sample per camera. Decode luminance at 40x30, away from
// DQBUF and the observation/control loops. No queue of pending JPEGs.
fn light(bytes: &[u8]) -> Option<(u32, u32)> {
    use zune_jpeg::{
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
        JpegDecoder, JpegScale,
    };
    let opts = DecoderOptions::default()
        .set_max_width(320)
        .set_max_height(240)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::Luma)
        .jpeg_set_scale(JpegScale::Eighth);
    let mut dec = JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
    let y = dec.decode().ok()?;
    if y.len() != 1200 {
        return None;
    }
    Some((
        y.iter().map(|&x| u32::from(x)).sum::<u32>() / 1200,
        y.iter().filter(|&&x| x >= 248).count() as u32,
    ))
}
fn adjustment(
    mean: u32,
    clipped: u32,
    exposure: u32,
    gamma: u32,
    wrist: bool,
) -> Option<(u32, u32)> {
    let ceiling = if wrist { 190 } else { 150 };
    if mean > 145 || clipped > 60 {
        if gamma > 100 {
            return Some((GAMMA, gamma - 10));
        }
        if exposure > 10 {
            return Some((EXPOSURE, (exposure * 3 / 4).max(10)));
        }
    } else if mean < 85 && clipped < 24 {
        if exposure < 330 {
            return Some((EXPOSURE, (exposure + exposure / 4 + 1).min(330)));
        }
        if gamma < ceiling {
            return Some((GAMMA, gamma + 10));
        }
    }
    None
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub(super) struct Meter(
    std::sync::mpsc::Sender<()>,
    Option<std::thread::JoinHandle<()>>,
);
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
impl Meter {
    pub(super) fn start(
        file: &std::fs::File,
        slot: &std::sync::Arc<std::sync::Mutex<super::Slot>>,
        wrist: bool,
    ) -> Option<Self> {
        use std::{
            os::fd::AsRawFd,
            time::{Duration, Instant},
        };
        let file = file.try_clone().ok()?;
        let slot = slot.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("camera-meter".into())
            .spawn(move || {
                let fd = file.as_raw_fd();
                let mut exposure = 330;
                let mut gamma = 140;
                let mut prev = None;
                let mut last = None;
                while matches!(
                    rx.recv_timeout(Duration::from_millis(750)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    let frame = {
                        let slot = slot.lock().unwrap();
                        if slot.is_yuyv
                            || !slot.streaming(Instant::now())
                            || last == Some(slot.sequence)
                        {
                            continue;
                        }
                        last = Some(slot.sequence);
                        slot.fresh(Instant::now()).cloned()
                    };
                    let Some((mean, clipped)) = frame.as_deref().and_then(|f| light(f)) else {
                        continue;
                    };
                    let next = adjustment(mean, clipped, exposure, gamma, wrist);
                    if prev != next {
                        prev = next;
                        continue;
                    }
                    if let Some((id, value)) = next {
                        if !fd.write(id, value) || fd.read(id) != Some(value) {
                            eprintln!("Camera metering stopped after control rejection");
                            break;
                        }
                        if id == GAMMA {
                            gamma = value;
                        } else {
                            exposure = value;
                        }
                        prev = None;
                    }
                }
            })
            .ok()?;
        Some(Self(tx, Some(handle)))
    }
}
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
impl Drop for Meter {
    fn drop(&mut self) {
        let _ = self.0.send(());
        if let Some(handle) = self.1.take() {
            let _ = handle.join();
        }
    }
}
#[test]
fn metering_handles_shadows_highlights_and_limits() {
    assert_eq!(adjustment(100, 0, 330, 140, false), None);
    assert_eq!(adjustment(10, 0, 330, 150, false), None);
    assert_eq!(adjustment(10, 0, 330, 150, true), Some((GAMMA, 160)));
    assert_eq!(adjustment(10, 0, 330, 190, true), None);
    assert_eq!(adjustment(80, 100, 330, 100, false), Some((EXPOSURE, 247)));
    assert_eq!(adjustment(70, 0, 300, 100, false), Some((EXPOSURE, 330)));
    assert!(light(&[1, 2]).is_none());
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 80)
        .encode(
            &vec![120; 320 * 240 * 3],
            320,
            240,
            jpeg_encoder::ColorType::Rgb,
        )
        .unwrap();
    assert!(light(&jpeg).is_some_and(|(m, c)| (118..=122).contains(&m) && c == 0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};
    struct Mock {
        values: RefCell<HashMap<u32, u32>>,
        reject: Option<u32>,
    }
    impl Controls for &Mock {
        fn read(&self, id: u32) -> Option<u32> {
            self.values.borrow().get(&id).copied()
        }
        fn write(&self, id: u32, v: u32) -> bool {
            assert_ne!(id, GAIN);
            if self.reject == Some(id) {
                return false;
            }
            self.values.borrow_mut().insert(id, v);
            true
        }
    }
    fn device() -> Mock {
        Mock {
            values: RefCell::new(HashMap::from([
                (MODE, 3),
                (EXPOSURE, 156),
                (DYNAMIC, 1),
                (GAMMA, 100),
                (GAIN, 0),
            ])),
            reject: None,
        }
    }
    #[test]
    fn restore_after_stream_and_each_partial_failure() {
        for reject in [None, Some(MODE), Some(EXPOSURE), Some(DYNAMIC), Some(GAMMA)] {
            let d = Mock { reject, ..device() };
            let original = d.values.borrow().clone();
            let profile = Profile::apply(&d, Some((1, 30)));
            assert_eq!(profile.is_some(), reject.is_none());
            if profile.is_some() {
                for (id, v) in TARGET {
                    assert_eq!((&d).read(id), Some(v));
                }
            }
            drop(profile);
            assert_eq!(*d.values.borrow(), original);
        }
    }
    #[test]
    fn leave_other_rates_missing_controls_and_custom_gain_alone() {
        let d = device();
        for interval in [None, Some((1, 15)), Some((0, 0))] {
            assert!(Profile::apply(&d, interval).is_none());
        }
        d.values.borrow_mut().insert(GAIN, 20);
        assert!(Profile::apply(&d, Some((1, 30))).is_none());
        d.values.borrow_mut().insert(GAIN, 0);
        d.values.borrow_mut().remove(&GAMMA);
        assert!(Profile::apply(&d, Some((1, 30))).is_none());
        assert_eq!((&d).read(MODE), Some(3));
    }
}
