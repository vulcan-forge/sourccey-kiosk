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

// RMS amplitude of a single frequency using the Goertzel recurrence.
// A loud fan or speech outside the test bands should not drown out a
// resolvable peak by increasing total energy across the whole spectrum.
fn amplitude(frame: &[u8], hz: f64) -> f64 {
    let coeff = 2. * (std::f64::consts::TAU * hz / 16000.).cos();
    let (mut a, mut b) = (0., 0.);
    for pair in frame.as_chunks::<2>().0 {
        let x = f64::from(i16::from_le_bytes(*pair));
        (a, b) = (x + coeff * a - b, a);
    }
    (2. * (a * a + b * b - coeff * a * b)).max(0.).sqrt() / WINDOW as f64
}

#[derive(Debug, Default)]
pub(super) struct Detection {
    pub matched: bool,
    pub hits: [usize; 2],
    pub baseline: [u16; 2],
    pub peak: [u16; 2],
}

pub(super) fn detect(pcm: &[u8]) -> Detection {
    const TONE_WINDOWS: usize = 6;
    let frames = pcm.as_chunks::<{ 2 * WINDOW }>().0;
    let mut result = Detection::default();
    // Playback starts 500 ms after the recorder. Use 300 ms of pre-roll
    // as a robust reference for persistent sounds at the test frequencies.
    if frames.len() < 3 * TONE_WINDOWS {
        return result;
    }
    let baseline = HZ.map(|hz| {
        let mut quiet: [f64; TONE_WINDOWS] = std::array::from_fn(|i| amplitude(&frames[i], hz));
        quiet.sort_by(f64::total_cmp);
        (quiet[2] + quiet[3]) / 2.
    });
    result.baseline = baseline.map(|a| a.round() as u16);
    let mut hits = Vec::with_capacity(frames.len());
    for frame in &frames[TONE_WINDOWS..] {
        let levels = HZ.map(|hz| amplitude(frame, hz));
        let mut found = None;
        for (i, hz) in HZ.into_iter().enumerate() {
            let level = levels[i];
            result.peak[i] = result.peak[i].max(level.round() as u16);
            if level < 16. || level < 3. * baseline[i] || level < 2. * levels[1 - i] {
                continue;
            }
            let nearby = [-80., -40., 40., 80.]
                .map(|offset| amplitude(frame, hz + offset))
                .iter()
                .sum::<f64>()
                / 4.;
            if level >= 3. * nearby {
                found = Some(i);
                result.hits[i] += 1;
            }
        }
        hits.push(found);
    }
    // Each tone lasts 300 ms. Allow two noisy or partially captured frames
    // per tone but require the expected order and spacing.
    result.matched = hits.windows(2 * TONE_WINDOWS).any(|pair| {
        pair.as_chunks::<TONE_WINDOWS>()
            .0
            .iter()
            .enumerate()
            .all(|(i, samples)| samples.iter().filter(|&&hit| hit == Some(i)).count() >= 4)
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn heard(pcm: &[u8]) -> bool {
        detect(pcm).matched
    }

    #[test]
    fn quiet_second_tone_survives_broadband_noise_but_noise_alone_fails() {
        // .141 had ~355 RMS background, ~540 RMS at 800 Hz and only
        // ~180 RMS at 1200 Hz. Include two dropouts in the second tone.
        let mut rng = 42u32;
        let mut pcm = Vec::new();
        for _ in 0..48000 {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((rng >> 16) as i32 - 32768) / 53;
            pcm.extend_from_slice(&(noise as i16).to_le_bytes());
        }
        assert!(!heard(&pcm));
        for (i, bytes) in pcm.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let (hz, gain) = match i / WINDOW {
                10..=15 => (800., 760.),
                16 | 18 | 19 | 21 => (1200., 255.),
                _ => continue,
            };
            let v = (std::f64::consts::TAU * i as f64 * hz / 16000.).sin() * gain;
            *bytes = (i16::from_le_bytes(*bytes) + v as i16).to_le_bytes();
        }
        assert!(heard(&pcm));
    }

    #[test]
    fn rejects_missing_reversed_or_separated_tones_after_real_preroll() {
        let tones = signal();
        let (one, two) = tones.split_at(tones.len() / 2);
        let quiet = vec![0; 16000];
        for parts in [[two, one], [one, one], [two, two]] {
            assert!(!heard(
                &[quiet.as_slice(), parts[0], parts[1], &quiet].concat()
            ));
        }
        assert!(!heard(
            &[quiet.as_slice(), one, &quiet, two, &quiet].concat()
        ));
    }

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
