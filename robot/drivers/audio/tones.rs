//! Local acoustic QA. At 16 kHz, both tones have whole cycles in a 50 ms window.
//! Require the two frequencies in order so noise or a steady hum cannot pass.
const WINDOW: usize = 800;
const HZ: [f64; 2] = [800., 1200.];

pub(super) fn signal() -> Vec<u8> {
    HZ.into_iter()
        .flat_map(|hz| {
            (0..WINDOW * 6).flat_map(move |i| {
                let ramp = i.min(WINDOW * 6 - 1 - i).min(160) as f64 / 160.;
                let phase = std::f64::consts::TAU * hz * i as f64 / 16000.;
                ((phase.sin() * ramp * 1500.) as i16).to_le_bytes()
            })
        })
        .collect()
}

fn dominant(frame: &[u8], hz: f64) -> bool {
    // Goertzel power as a fraction of total window energy.
    let coeff = 2. * (std::f64::consts::TAU * hz / 16000.).cos();
    let (mut a, mut b, mut energy) = (0., 0., 0.);
    for pair in frame.as_chunks::<2>().0 {
        let x = f64::from(i16::from_le_bytes(*pair));
        energy += x * x;
        (a, b) = (x + coeff * a - b, a);
    }
    let power = a * a + b * b - coeff * a * b;
    energy > WINDOW as f64 * 16_f64.powi(2) && 2. * power > 0.2 * WINDOW as f64 * energy
}

pub(super) fn heard(pcm: &[u8]) -> bool {
    let windows: Vec<_> = pcm
        .as_chunks::<{ 2 * WINDOW }>()
        .0
        .iter()
        .map(|frame| match HZ.map(|hz| dominant(frame, hz)) {
            [true, false] => 1,
            [false, true] => 2,
            _ => 0,
        })
        .collect();
    windows
        .windows(6)
        .any(|w| w[..3] == [1; 3] && w[3..] == [2; 3])
        || windows
            .windows(7)
            .any(|w| w[..3] == [1; 3] && w[4..] == [2; 3])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_delayed_attenuated_sound_only_in_order() {
        let tones = signal();
        let mut mic = vec![0; 17326];
        for sample in tones.as_chunks::<2>().0 {
            mic.extend((i16::from_le_bytes(*sample) / 12).to_le_bytes());
        }
        assert!(heard(&mic));
        assert!(!heard(&vec![0; 96000]));
        let (one, two) = tones.split_at(tones.len() / 2);
        assert!(!heard(&[two, one].concat()));
        assert!(!heard(&[one, one].concat()));
        assert!(!heard(&[two, two].concat()));
    }
}
