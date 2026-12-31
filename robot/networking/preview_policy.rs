//! Short-lived LAN preview demand. Full JPEGs remain available for snapshots
//! and for consumers that never negotiate supplemental previews.
pub const NAMES: [&str; 5] = [
    "front_left",
    "front_bottom",
    "front_right",
    "wrist_left",
    "wrist_right",
];

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Slot {
    Skip,
    Full,
    Extra,
}

#[derive(Default, Clone)]
pub struct Policy {
    renewed: Option<u64>,
    target: [u8; 5],
    pub(super) video: Option<usize>,
    pub(super) photos: Option<u8>,
    tick: [Option<u64>; 5],
    full: [u64; 5],
    extra: [u64; 5],
    level: u8,
    remote_level: u8,
    clear_windows: u8,
    window: u64,
    sent_bytes: u64,
    attempts: u32,
    misses: u32,
}

fn parse(binding: &str, bytes: &[u8]) -> Option<[u8; 5]> {
    if bytes.len() > 416 || !bytes.is_ascii() || binding.is_empty() {
        return None;
    }
    // The connector owns and validates its device, boot and revision.
    let fields = std::str::from_utf8(bytes)
        .ok()?
        .strip_prefix(binding)?
        .strip_prefix(" preview ")?;
    let mut target = [0; 5];
    if fields != "-" {
        for pair in fields.split(',') {
            let (name, fps) = pair.split_once(':')?;
            let index = NAMES.iter().position(|&n| n == name)?;
            if target[index] != 0
                || fps.starts_with('0')
                || !fps.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let rate = fps.parse::<u8>().ok()?;
            if !(1..=15).contains(&rate) {
                return None;
            }
            target[index] = rate;
        }
    }
    Some(target)
}

impl Policy {
    pub fn request(&mut self, now: u64, binding: &str, bytes: &[u8]) -> bool {
        let Some(target) = parse(binding, bytes) else {
            return false;
        };
        if !self.active(now) {
            *self = Self {
                window: now,
                ..Self::default()
            };
        }
        for (i, rate) in target.iter().enumerate() {
            if *rate != self.target[i] {
                self.extra[i] = 0;
            }
        }
        self.target = target;
        self.renewed = Some(now);
        true
    }

    pub(super) fn set_video(&mut self, index: Option<usize>) -> bool {
        if index.is_some_and(|i| self.target.get(i).is_none_or(|rate| *rate < 8)) {
            return false;
        }
        self.video = index;
        true
    }

    pub fn active(&self, now: u64) -> bool {
        self.renewed
            .and_then(|at| now.checked_sub(at))
            .is_some_and(|age| age < 2000)
    }

    pub fn level(&self) -> u8 {
        self.level.max(self.remote_level)
    }

    pub(super) fn remote_level(&mut self, level: u8) {
        self.remote_level = level;
    }

    pub fn record(&mut self, now: u64, bytes: usize, sent: bool) {
        if !self.active(now) {
            return;
        }
        self.attempts = self.attempts.saturating_add(1);
        if sent {
            self.sent_bytes = self.sent_bytes.saturating_add(bytes as u64);
        } else {
            self.misses = self.misses.saturating_add(1);
        }
        let elapsed = now.saturating_sub(self.window);
        if elapsed < 1000 {
            return;
        }
        // 1,000 bytes/ms = 8 Mbit/s. Ignore isolated would-block events.
        // Return one level at a time after three clean windows below 6 Mbit/s.
        let blocked = self.misses >= 3 && self.misses.saturating_mul(10) >= self.attempts;
        if blocked || self.sent_bytes > elapsed.saturating_mul(1000) {
            self.level = (self.level + 1).min(2);
            self.clear_windows = 0;
        } else if self.level > 0
            && self.misses == 0
            && self.sent_bytes < elapsed.saturating_mul(750)
        {
            self.clear_windows += 1;
            if self.clear_windows == 3 {
                self.level -= 1;
                self.clear_windows = 0;
            }
        } else {
            self.clear_windows = 0;
        }
        self.window = now;
        self.sent_bytes = 0;
        self.misses = 0;
        self.attempts = 0;
    }

    #[cfg(test)]
    pub fn select(&mut self, now: u64) -> [Slot; 5] {
        self.schedule(now, false, [true; 5])
    }

    #[cfg(test)]
    pub fn select_native(&mut self, now: u64) -> [Slot; 5] {
        self.schedule(now, true, [true; 5])
    }

    pub(super) fn rates(&self) -> [u8; 5] {
        self.target
    }

    pub(super) fn schedule(&mut self, now: u64, native: bool, present: [bool; 5]) -> [Slot; 5] {
        if !self.active(now) {
            *self = Self::default();
            return [Slot::Full; 5];
        }
        let (baseline, ceiling) = match self.level() {
            0 => (5, 15),
            1 => (4, 12),
            _ => (4, 8),
        };
        std::array::from_fn(|i| {
            // Only native readers can request a fresh original on demand.
            // Preserve the interleaved stream's baseline for other consumers.
            if native && self.target[i] == 0 {
                self.tick[i] = None;
                self.full[i] = 1000;
                self.extra[i] = 0;
                return Slot::Skip;
            }
            // An event from one USB camera must never consume a sibling's
            // budget. A newly visible feed gets an immediate full image.
            if !present[i] {
                return Slot::Skip;
            }
            if native && self.photos.is_some_and(|mask| mask & (1 << i) != 0) {
                // Retry a busy raw encoder on the next capture. Clear the
                // request only after a full image reaches the socket.
                self.tick[i] = Some(now);
                self.full[i] = 0;
                self.extra[i] = 0;
                return Slot::Full;
            }
            let elapsed = match self.tick[i].replace(now).and_then(|t| now.checked_sub(t)) {
                Some(0) => return Slot::Skip,
                Some(dt) if dt <= 125 => dt,
                _ => {
                    self.full[i] = if native { 1000 } else { 1000 - i as u64 * 200 };
                    self.extra[i] = 0;
                    0
                }
            };
            if native && self.photos.is_some() {
                // One rate budget for the visible stream. An AVC feed no
                // longer spends three slots per second encoding stills.
                // Studio already cut the requested rate for control or severe
                // delays. A remote resolution cut alone need not cut the sole
                // priority JPEG twice. Local socket pressure always wins.
                let cap = if self.remote_level == 2
                    && self.level < 2
                    && self.video.is_none()
                    && self.target[i] >= 12
                    && self.target.iter().filter(|&&rate| rate >= 12).count() == 1
                {
                    12
                } else {
                    ceiling
                };
                self.full[i] += elapsed * u64::from(self.target[i].min(cap));
                if self.full[i] < 1000 {
                    return Slot::Skip;
                }
                self.full[i] -= 1000;
                return if self.video == Some(i) || self.level() > 0 {
                    Slot::Extra
                } else {
                    Slot::Full
                };
            }
            // Leave a supplemental slot even on a 4 FPS congested feed.
            // Preserve three full originals per second for photo requests.
            let baseline = if native && (self.video == Some(i) || self.remote_level > 0) {
                3
            } else if native {
                self.target[i].clamp(3, baseline)
            } else {
                baseline
            };
            let extra = self.target[i].min(ceiling).saturating_sub(baseline);
            self.full[i] += elapsed * u64::from(baseline);
            self.extra[i] = (self.extra[i] + elapsed * u64::from(extra)).min(1999);
            if self.full[i] >= 1000 {
                self.full[i] -= 1000;
                Slot::Full
            } else if self.extra[i] >= 1000 {
                self.extra[i] -= 1000;
                Slot::Extra
            } else {
                Slot::Skip
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "dev:boot:v1";
    const LIVE: &[u8] = b"dev:boot:v1 preview front_left:15,wrist_left:3";

    #[test]
    fn adaptive_priority_is_metered_and_local_pressure_still_wins() {
        for (targets, local, expected) in [
            ("front_left:12,wrist_left:2", 0, 120),
            ("front_left:12,wrist_left:2", 2, 80),
            ("front_left:12,wrist_left:12", 0, 80),
            ("front_left:4,wrist_left:2", 0, 40),
        ] {
            let mut p = Policy::default();
            let request = format!("{ID} preview {targets}");
            let mut count = 0;
            for tick in 0..300 {
                let now = tick * 1000 / 30;
                if tick % 30 == 0 {
                    assert!(p.request(now, ID, request.as_bytes()));
                    p.remote_level(2);
                    p.level = local;
                    p.photos = Some(0);
                }
                count += usize::from(p.select_native(now)[0] == Slot::Extra);
            }
            assert_eq!(count, expected);
        }
    }

    #[test]
    fn photo_mask_does_not_spend_video_or_sibling_slots_without_demand() {
        let mut p = Policy::default();
        let mut video = 0;
        let mut stills = 0;
        let mut quiet = 0;
        for tick in 0..300 {
            let now = tick * 1000 / 30;
            if tick % 30 == 0 {
                assert!(p.request(now, ID, b"dev:boot:v1 preview front_left:12,wrist_left:2"));
                assert!(p.set_video(Some(0)));
                p.photos = Some(0);
            }
            if tick == 74 {
                p.photos = Some(1);
            }
            let slots = p.select_native(now);
            match slots[0] {
                Slot::Full => {
                    assert!(tick == 74 || tick == 75);
                    stills += 1;
                    if tick == 75 {
                        p.photos = Some(0);
                    }
                }
                Slot::Extra => video += 1,
                _ => {}
            }
            quiet += usize::from(slots[3] != Slot::Skip);
        }
        assert_eq!(stills, 2);
        assert_eq!(quiet, 20);
        assert!((116..=120).contains(&video));
    }

    #[test]
    fn a_four_fps_congested_feed_can_still_send_scaled_previews() {
        let mut policy = Policy::default();
        let (mut full, mut scaled) = (0, 0);
        for tick in 0..300 {
            let now = tick * 1000 / 30;
            if tick % 30 == 0 {
                assert!(policy.request(now, ID, b"dev:boot:v1 preview front_left:4"));
                policy.remote_level(2);
            }
            match policy.select_native(now)[0] {
                Slot::Full => full += 1,
                Slot::Extra => scaled += 1,
                Slot::Skip => (),
            }
        }
        assert_eq!((full, scaled), (30, 9));
    }

    #[test]
    fn independent_capture_clocks_preserve_sibling_budgets() {
        let mut p = Policy::default();
        let mut counts = [0; 5];
        for tick in 0..300 {
            let now = tick * 1000 / 30;
            if tick % 30 == 0 {
                assert!(p.request(now, ID, LIVE));
            }
            for index in [0, 3] {
                let mut present = [false; 5];
                present[index] = true;
                let slots = p.schedule(now, true, present);
                for i in 0..5 {
                    if i != index {
                        assert_eq!(slots[i], Slot::Skip);
                    }
                    counts[i] += usize::from(slots[i] != Slot::Skip);
                }
            }
        }
        // The final camera tick falls at 9966 ms. Simultaneous full
        // and extra deadlines may leave one extra slot for the next tick.
        assert_eq!(counts[0], 149);
        assert_eq!(counts[3], 30);
    }

    #[test]
    fn native_quiet_feeds_keep_originals_and_hidden_feeds_wake_on_demand() {
        for hz in [15, 30] {
            let mut policy = Policy::default();
            let mut totals = [0; 5];
            let mut originals = [0; 5];
            for tick in 0..hz * 10 {
                let now = tick * 1000 / hz;
                if tick % hz == 0 {
                    assert!(policy.request(
                        now,
                        ID,
                        b"dev:boot:v1 preview front_left:12,wrist_left:2"
                    ));
                }
                for (i, slot) in policy.select_native(now).iter().enumerate() {
                    totals[i] += usize::from(*slot != Slot::Skip);
                    originals[i] += usize::from(*slot == Slot::Full);
                }
            }
            assert!((118..=121).contains(&totals[0]));
            assert!((49..=51).contains(&originals[0]));
            assert!((29..=31).contains(&totals[3]));
            assert_eq!(totals[3], originals[3]);
            for i in [1, 2, 4] {
                assert_eq!(totals[i], 0);
            }
            assert!(policy.request(10000, ID, b"dev:boot:v1 preview front_bottom:5"));
            assert_eq!(
                policy.select_native(10000),
                [Slot::Skip, Slot::Full, Slot::Skip, Slot::Skip, Slot::Skip]
            );
        }
    }

    #[test]
    fn quiet_grid_reduces_native_traffic_without_throttling_protocol_three() {
        let request = b"dev:boot:v1 preview front_left:2,front_bottom:2,front_right:2,wrist_left:2,wrist_right:2";
        for hz in [15, 30] {
            let mut native = Policy::default();
            let mut legacy = Policy::default();
            let mut native_images = 0;
            let mut legacy_images = 0;
            for tick in 0..10 * hz {
                let now = tick * 1000 / hz;
                if tick % hz == 0 {
                    assert!(native.request(now, ID, request));
                    assert!(legacy.request(now, ID, request));
                }
                let count =
                    |slots: [Slot; 5]| slots.into_iter().filter(|s| *s == Slot::Full).count();
                native_images += count(native.select_native(now));
                legacy_images += count(legacy.select(now));
            }
            eprintln!("{hz} Hz, 10s quiet grid: {native_images} native vs {legacy_images} interleaved originals");
            assert!((148..=152).contains(&native_images));
            assert!((248..=252).contains(&legacy_images));
        }
    }

    #[test]
    fn video_slot_requires_explicit_high_rate_demand() {
        let mut policy = Policy::default();
        assert!(policy.request(100, ID, LIVE));
        assert!(!policy.set_video(Some(3)));
        assert!(!policy.set_video(Some(1)));
        assert!(!policy.set_video(Some(5)));
        assert!(policy.set_video(Some(0)));
        assert!(policy.set_video(None));
    }

    #[test]
    fn strict_atomic_requests_and_expiry() {
        let mut p = Policy::default();
        assert!(p.request(123, ID, LIVE));
        for invalid in [
            "",
            "front_left:0",
            "front_left:16",
            "front_left:01",
            "front_left:+1",
            "front_left:3,front_left:1",
            "front_left:2,",
            "unknown:1",
            "wrist_right:1\n",
            "wrist_right:1,front_bottom:5,front_right:4,other:3",
            "- ",
            "é:2",
        ] {
            assert!(!p.request(2000, ID, format!("{ID} preview {invalid}").as_bytes()));
        }
        assert!(!p.request(2000, "dev:other:v1", LIVE));
        assert!(!p.request(2000, ID, &[b' '; 417]));
        assert_eq!(p.target, [15, 0, 0, 3, 0]);
        assert!(p.active(2122));
        assert!(!p.active(2123));
        assert_eq!(p.select(2123), [Slot::Full; 5]);
        assert!(p.request(2200, ID, b"dev:boot:v1 preview -"));
        assert_eq!(p.target, [0; 5]);
    }

    #[test]
    fn stagger_and_rate_limits_across_publish_cadences() {
        for hz in [15, 30] {
            for (level, base, limit) in [(0, 5, 15), (1, 4, 12), (2, 4, 8)] {
                let mut p = Policy::default();
                let mut full = [0; 5];
                let mut extra = [0; 5];
                for tick in 0..10 * hz {
                    let now = tick * 1000 / hz;
                    if tick % hz == 0 {
                        assert!(p.request(now, ID, LIVE));
                        p.level = level;
                    }
                    let frame = p.select(now);
                    assert!(frame.iter().filter(|&&s| s == Slot::Full).count() <= 2);
                    for (i, slot) in frame.iter().enumerate() {
                        full[i] += u64::from(*slot == Slot::Full);
                        extra[i] += u64::from(*slot == Slot::Extra);
                    }
                }
                assert!(full.iter().all(|&n| n.abs_diff(10 * base) <= 1));
                assert!((full[0] + extra[0]).abs_diff(10 * limit) <= 1);
                assert_eq!(extra[1..], [0; 4]);
            }
        }
    }

    #[test]
    fn renewal_preserves_pressure_and_stalls_clear_frame_debt() {
        let mut p = Policy::default();
        for second in 0..8 {
            let start = second * 1000;
            assert!(p.request(start, ID, LIVE));
            for tick in 1..=20 {
                p.record(
                    start + 50 * tick,
                    if second == 0 { 60_000 } else { 10_000 },
                    second != 1 || tick > 3,
                );
            }
            assert_eq!(p.level(), [1, 2, 2, 2, 1, 1, 1, 0][second as usize]);
        }
        p.select(8000);
        assert_eq!(
            p.select(8600),
            [Slot::Full, Slot::Skip, Slot::Skip, Slot::Skip, Slot::Skip]
        );
        assert_eq!(p.select(8600), [Slot::Skip; 5]);
        assert_eq!(p.select(8601), [Slot::Skip; 5]);
    }
}
