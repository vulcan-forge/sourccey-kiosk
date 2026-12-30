//! Fixed-size, monotonic, per-device leases. One controller thread owns them.
use crate::networking::Action;
use std::net::IpAddr;

pub const PARTS: [&str; 4] = ["left", "right", "lift", "base"];
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Kiosk,
    Lan(IpAddr),
    Cloud(u64),
}
impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Kiosk => "kiosk",
            Self::Lan(_) => "lan",
            Self::Cloud(_) => "cloud",
        }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Leases {
    slots: [Option<(Source, u64)>; 4],
}
impl Leases {
    pub fn next_expiry(&self) -> u64 {
        self.slots
            .iter()
            .flatten()
            .map(|(_, end)| *end)
            .min()
            .unwrap_or(u64::MAX)
    }
    pub fn owners(&self) -> [Option<Source>; 4] {
        self.slots.map(|s| s.map(|x| x.0))
    }
    pub fn expire(&mut self, now: u64, cloud: Option<u64>) -> [bool; 4] {
        std::array::from_fn(|i| {
            let expired = self.slots[i]
                .is_some_and(|(s, t)| t <= now || matches!(s,Source::Cloud(id) if Some(id)!=cloud));
            if expired {
                self.slots[i] = None
            }
            expired
        })
    }
    pub fn claim(
        &mut self,
        action: &Action,
        source: Source,
        ready: [bool; 4],
        now: u64,
        wall: u64,
    ) -> Result<[bool; 4], &'static str> {
        let ttl = action.expires_at_ms.saturating_sub(wall);
        if !(1..=500).contains(&ttl) || action.stop {
            return Err("invalid deadline or action");
        }
        let mut parts = [false; 4];
        for (i, v) in action.values.iter().enumerate() {
            if let Some(v) = v {
                let range = match i {
                    5 | 11 => 0.0..=100.0,
                    13..=15 => -1.0..=1.0,
                    _ => -100.0..=100.0,
                };
                if !range.contains(v) {
                    return Err("coordinate out of range");
                }
                parts[match i {
                    0..=5 => 0,
                    6..=11 => 1,
                    12 => 2,
                    _ => 3,
                }] = true;
            }
        }
        for (i, flag) in action.untorque.iter().enumerate() {
            if flag.is_some() {
                if *flag == Some(true) && parts[i] {
                    return Err("torque and position conflict");
                }
                parts[i] = true;
            }
        }
        if !parts.contains(&true) {
            return Err("empty command");
        }
        for (i, p) in parts.iter().enumerate() {
            if !p {
                continue;
            }
            if !ready[i] {
                return Err("component unavailable");
            }
            if self.slots[i].is_some_and(|(s, _)| s != source) {
                return Err("component in use");
            }
        }
        if self
            .slots
            .iter()
            .flatten()
            .any(|(s, _)| *s != source && (*s == Source::Kiosk || source == Source::Kiosk))
        {
            return Err("touchscreen requires exclusive control");
        }
        for (i, p) in parts.iter().enumerate() {
            if *p {
                self.slots[i] = if i == 3
                    && action.values[13..]
                        .iter()
                        .all(|v| v.unwrap_or_default() == 0.0)
                {
                    None
                } else {
                    Some((source, now.saturating_add(ttl)))
                };
            }
        }
        Ok(parts)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn msg(i: usize, value: f32) -> Action {
        let mut values = [None; 16];
        values[i] = Some(value);
        Action {
            values,
            untorque: [None; 2],
            stop: false,
            expires_at_ms: 1200,
            prefer_joint_feedback: false,
        }
    }
    const A: Source = Source::Cloud(1);
    const B: Source = Source::Lan(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    #[test]
    fn deadlines_and_disconnects() {
        let mut l = Leases::default();
        let mut arm = msg(2, 5.);
        arm.expires_at_ms = 1400;
        l.claim(&msg(13, 1.), A, [true; 4], 4, 1000).unwrap();
        l.claim(&arm, B, [true; 4], 5, 1001).unwrap();
        assert_eq!(l.expire(203, Some(1)), [false; 4]);
        assert_eq!(l.expire(204, Some(1)), [false, false, false, true]);
        assert_eq!(l.owners(), [Some(B), None, None, None]);
        l.claim(&msg(13, 1.), A, [true; 4], 205, 1100).unwrap();
        assert!(l.expire(206, None)[3]);
        assert!(l.expire(404, None)[0]);
    }
    #[test]
    fn rejects_mixed_source_mutation_and_invalid_inputs() {
        let mut l = Leases::default();
        l.claim(&msg(14, 0.4), A, [true; 4], 0, 1000).unwrap();
        let mut m = msg(0, 2.);
        m.values[13] = Some(0.);
        assert!(l.claim(&m, B, [true; 4], 20, 1020).is_err());
        assert!(l
            .claim(&msg(1, 0.), Source::Kiosk, [true; 4], 20, 1020)
            .is_err());
        assert_eq!(l.owners(), [None, None, None, Some(A)]);
        for (i, v) in [
            (5, -1.),
            (13, f32::NAN),
            (11, 101.),
            (14, -1.01),
            (4, f32::INFINITY),
        ] {
            assert!(l.claim(&msg(i, v), A, [true; 4], 1, 1001).is_err());
        }
        assert!(l.claim(&m, A, [false; 4], 20, 1020).is_err());
        for wall in [0, 699, 1200, 1300] {
            assert!(l.claim(&m, A, [true; 4], 20, wall).is_err())
        }
        l.claim(&msg(13, 0.), A, [true; 4], 9, 1009).unwrap();
        assert_eq!(l.owners(), [None; 4]);
    }
}
