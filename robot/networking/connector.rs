//! Studio connector v1 for protocol 3. Keep the identity stable across
//! maintenance, with a new boot token for every host process.
use super::{decode_packet, Action, WireResult};
use crate::safety::PARTS;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};

const REVISION: &str = "sourccey-v1-p3-mirrored";
const CAPACITY: usize = 1024;
type Id = [u8; 16];

pub struct Connector {
    binding: String,
    profile: Value,
    seen: HashSet<Id>,
    order: VecDeque<(u64, Id)>,
    last_wall: u64,
}
impl Connector {
    pub fn new(device: &str, boot: &str) -> WireResult<Self> {
        for id in [device, boot] {
            if !(1..=96).contains(&id.len())
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return Err("invalid connector identity");
            }
        }
        Ok(Self {
            binding: format!("{device}:{boot}:{REVISION}"),
            profile: json!({"version":1,"device":device,"boot":boot,"revision":REVISION,"parts":PARTS}),
            seen: HashSet::with_capacity(CAPACITY),
            order: VecDeque::with_capacity(CAPACITY),
            last_wall: 0,
        })
    }
    pub fn profile(&self) -> &Value {
        &self.profile
    }

    /// Check binding in place and retain every ID for the full validity window.
    /// Never evict a live ID under load. Preserve the independent stop path.
    pub fn receive(&mut self, bytes: &[u8], wall: u64) -> WireResult<Action> {
        let (action, id) = decode_packet(bytes, wall, Some(self.binding.as_bytes()))?;
        if action.stop {
            return Ok(action);
        }
        if wall < self.last_wall || action.expires_at_ms.saturating_sub(wall) > 300 {
            return Err("invalid connector clock or deadline");
        }
        self.last_wall = wall;
        while self.order.front().is_some_and(|(until, _)| *until <= wall) {
            let (_, old) = self.order.pop_front().unwrap();
            self.seen.remove(&old);
        }
        let id = id.ok_or("command ID required")?;
        if self.order.len() >= CAPACITY || !self.seen.insert(id) {
            return Err("duplicate command or replay buffer full");
        }
        self.order.push_back((wall.saturating_add(300), id));
        Ok(action)
    }
}

pub(crate) fn grants(items: &[String]) -> WireResult<[bool; 4]> {
    let mut mask = [false; 4];
    for name in items {
        let index = PARTS
            .iter()
            .position(|p| p == name)
            .ok_or("unsupported robot part")?;
        if std::mem::replace(&mut mask[index], true) {
            return Err("duplicate robot part");
        }
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(c: &Connector, id: u128) -> Vec<u8> {
        // Protocol 3 z.pos=0, valid through 1300 ms.
        let mut p = vec![
            26,
            0,
            58,
            5,
            b'z',
            b'.',
            b'p',
            b'o',
            b's',
            64,
            3,
            80,
            148,
            10,
            98,
            c.binding.len() as u8,
        ];
        p.extend(c.binding.as_bytes());
        p.extend([106, 16]);
        p.extend(id.to_le_bytes());
        p
    }
    #[test]
    fn binding_replay_deadline_and_stop() {
        assert!(Connector::new("bad:id", "boot").is_err());
        let mut c = Connector::new("robot", "boot").unwrap();
        let p = packet(&c, 1);
        assert!(c.receive(&p[..14], 1000).is_err());
        assert!(c.receive(&p[..p.len() - 18], 1000).is_err());
        assert!(c.receive(&p, 999).is_err());
        assert!(c.receive(&p, 1300).is_err());
        assert!(Connector::new("robot", "other")
            .unwrap()
            .receive(&p, 1000)
            .is_err());
        assert!(Connector::new("different", "boot")
            .unwrap()
            .receive(&p, 1000)
            .is_err());
        assert_eq!(c.receive(&p, 1000).unwrap().values[12], Some(0.));
        assert!(c.receive(&p, 1001).is_err());
        let mut dup = packet(&c, 2);
        dup.extend([106, 16]);
        dup.extend([7; 16]);
        assert!(c.receive(&dup, 1001).is_err());
        let mut stop = vec![58, 11];
        stop.extend(b"stop_motion");
        stop.extend([64, 3, 72, 1, 80, 148, 10]);
        assert!(c.receive(&stop, 1001).unwrap().stop)
    }
    #[test]
    fn bounded_cache_never_evicts_an_unexpired_id() {
        let mut c = Connector::new("r", "b").unwrap();
        for i in 0..CAPACITY {
            c.receive(&packet(&c, i as u128), 1000).unwrap();
        }
        assert!(c.receive(&packet(&c, 2000), 1001).is_err());
        assert!(c.receive(&packet(&c, 0), 1001).is_err());
        let mut later = packet(&c, 2000);
        later[12..14].copy_from_slice(&[192, 12]); // 1600
        c.receive(&later, 1300).unwrap();
        assert_eq!(c.seen.len(), 1);
    }
}
