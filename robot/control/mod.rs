//! Single-writer control path. No network waits, camera encoding or file writes.
pub mod hardware;
pub mod kiosk;
use crate::{
    networking::Action,
    safety::{Leases, Source, PARTS},
};
use serde_json::{json, Value};
use std::{io, sync::Arc};

pub type TravelFaults = [Option<crate::calibration::TravelFault>; 12];

pub trait Board {
    fn start_blocker(&self) -> Option<&'static str> {
        None
    }
    fn travel_faults(&self) -> TravelFaults {
        [None; 12]
    }
    fn arm(&mut self) -> io::Result<()>;
    fn ready(&self) -> [bool; 4];
    fn apply(&mut self, action: &Action, parts: [bool; 4]) -> io::Result<()>;
    fn halt(&mut self, parts: [bool; 4]) -> io::Result<()>;
    fn disable(&mut self) -> io::Result<()>;
    fn refresh(&mut self) -> io::Result<()>;
    fn state(&self) -> [Option<f32>; 16];
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlSnapshot {
    pub start_blocker: Option<&'static str>,
    ready: [bool; 4],
    owners: [Option<Source>; 4],
    pub enabled: bool,
    studio_parts: [bool; 4],
    request_id: Option<Arc<str>>,
    error: Option<&'static str>,
}
impl ControlSnapshot {
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }
    pub fn status(&self) -> Value {
        let [left, right, lift, base] = self.ready;
        let owners = self.owners;
        let mut drivers = json!({});
        for (i, owner) in owners.into_iter().enumerate() {
            if let Some(s) = owner.filter(|s| *s != Source::Kiosk) {
                drivers[PARTS[i]] = json!(s.name())
            }
        }
        let owner = owners.contains(&Some(Source::Kiosk)).then_some("kiosk");
        let grants: Vec<_> = PARTS
            .into_iter()
            .zip(self.studio_parts)
            .filter_map(|(part, granted)| granted.then_some(part))
            .collect();
        json!({"control":{"studio_parts":grants,"drivers":drivers,"owner":owner,"actions_enabled":self.enabled,"error":self.error.unwrap_or(""),"request_id":self.request_id.as_deref()},
         "capabilities":{"command_expiry":true,"stop_motion":true,"persistent_actions":true,"motion_commands":self.enabled,
         "base_ready":base,"lift_ready":lift,"joint_feedback":true,"joint_units":"normalized","joint_range":[-100,100],"gripper_range":[0,100],
         "arms":{"left":{"ready":left},"right":{"ready":right}}}})
    }
}
pub struct Controller<B: Board> {
    board: B,
    leases: Leases,
    enabled: bool,
    last_press: u64,
    held: Option<[u8; 2]>,
    request_id: Option<Arc<str>>,
    error: Option<&'static str>,
    armed_at: u64,
    studio_parts: [bool; 4],
}
impl<B: Board> Controller<B> {
    pub fn new(board: B) -> Self {
        Self {
            board,
            leases: Leases::default(),
            enabled: false,
            last_press: 0,
            held: None,
            request_id: None,
            error: None,
            armed_at: 0,
            studio_parts: [false; 4],
        }
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn travel_faults(&self) -> TravelFaults {
        self.board.travel_faults()
    }
    pub fn state(&self) -> [Option<f32>; 16] {
        self.board.state()
    }
    /// Only copy fixed state and the reference to the current request.
    /// All JSON work for observations belongs to the publisher.
    pub fn snapshot(&self) -> ControlSnapshot {
        ControlSnapshot {
            start_blocker: self.board.start_blocker(),
            ready: self.board.ready(),
            owners: self.leases.owners(),
            enabled: self.enabled,
            studio_parts: self.studio_parts,
            error: self.error,
            request_id: self.request_id.clone(),
        }
    }
    pub fn status(&self) -> Value {
        self.snapshot().status()
    }
    pub fn wait_ms(&self, now: u64, next_tick: u64, next_observation: u64) -> u16 {
        let until = next_tick
            .min(next_observation)
            .min(self.leases.next_expiry());
        until
            .saturating_sub(now)
            .min(if self.enabled { 20 } else { 66 }) as u16
    }
    pub fn stop(&mut self) {
        self.leases = Leases::default();
        self.studio_parts = [false; 4];
        self.held = None;
        self.last_press = 0;
        if self.enabled && self.board.disable().is_err() {
            self.error = Some("Stop unconfirmed. Verify hardware.")
        }
        self.enabled = false;
    }
    fn fault(&mut self, e: io::Error) {
        eprintln!("Motor host fault: {e}");
        self.error = Some("Hardware fault. Check robot locally.");
        self.stop()
    }
    pub fn tick(&mut self, now: u64, generation: Option<u64>, periodic: bool) {
        let expired = self.leases.expire(now, generation);
        if expired.contains(&true) {
            if !self.leases.owners().contains(&Some(Source::Kiosk)) {
                self.held = None
            }
            if let Err(e) = self.board.halt(expired) {
                self.fault(e);
                return;
            }
        }
        if periodic {
            if let Err(e) = self.board.refresh() {
                self.fault(e)
            }
        }
    }
    pub fn accept(&mut self, a: &Action, s: Source, now: u64, wall: u64) -> bool {
        if a.stop {
            self.stop();
            return true;
        }
        if !self.enabled
            || (s != Source::Kiosk && a.expires_at_ms.saturating_sub(300) < self.armed_at)
        {
            return false;
        }
        let mut ready = self.board.ready();
        if matches!(s, Source::Lan(_)) {
            for (r, granted) in ready.iter_mut().zip(self.studio_parts) {
                *r &= granted
            }
        }
        let Ok(parts) = self.leases.claim(a, s, ready, now, wall) else {
            return false;
        };
        if let Err(e) = self.board.apply(a, parts) {
            self.fault(e);
            return false;
        }
        true
    }
    pub fn local(&mut self, raw: &[u8], now: u64, wall: u64) -> bool {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Mode {
            actions: bool,
            request_id: String,
            #[serde(default)]
            studio_parts: Vec<String>,
        }
        if raw.first() != Some(&b'[') {
            let Ok(v) = serde_json::from_slice::<Mode>(raw) else {
                return false;
            };
            if v.request_id.is_empty() || v.request_id.len() > 64 {
                return false;
            }
            let Ok(grants) = crate::networking::connector::grants(&v.studio_parts) else {
                return false;
            };
            self.request_id = Some(v.request_id.into());
            self.error = None;
            self.stop();
            if v.actions && self.error.is_none() {
                if let Err(e) = self.board.arm() {
                    eprintln!("Cannot arm: {e}");
                    self.error=Some("Native drive unavailable. Verify trial settings, hardware and calibration.");
                    let _ = self.board.disable();
                } else {
                    self.enabled = true;
                    self.studio_parts = grants;
                    self.armed_at = wall
                }
            }
            return true;
        }
        if !self.enabled {
            return false;
        }
        let Ok((key, until, press, speed, begin)) =
            serde_json::from_slice::<(&str, f64, u64, usize, bool)>(raw)
        else {
            return false;
        };
        if press == 0 || speed > 2 || !until.is_finite() {
            return false;
        }
        if key.is_empty() {
            if press < self.last_press {
                return false;
            }
            self.last_press = press;
            self.held = None;
            let p = self.leases.owners().map(|o| o == Some(Source::Kiosk));
            if p.contains(&true) {
                self.leases = Leases::default();
                if let Err(e) = self.board.halt(p) {
                    self.fault(e);
                    return false;
                }
            }
            return true;
        }
        let key_id = match key.as_bytes() {
            [a] => [*a, 0],
            [a, b] => [*a, *b],
            _ => return false,
        };
        let remaining = (until * 1000.) as u64;
        if !(1..=360).contains(&remaining.saturating_sub(now))
            || !(if begin {
                press > self.last_press
            } else {
                press == self.last_press && self.held == Some(key_id)
            })
        {
            return false;
        }
        let mut a = Action {
            values: [None; 16],
            untorque: [None; 2],
            stop: false,
            expires_at_ms: wall.saturating_add(remaining - now),
            prefer_joint_feedback: false,
        };
        match key {
            "q" | "e" => {
                let Some(z) = self.board.state()[12] else {
                    return false;
                };
                a.values[12] = Some((z + if key == "q" { 7. } else { -7. }).clamp(-100., 100.));
            }
            "w" | "s" | "a" | "d" | "wa" | "wd" | "sa" | "sd" | "z" | "x" => {
                let scale = [0.8, 0.9, 1.0][speed];
                for (i, (pos, neg)) in [('w', 's'), ('a', 'd'), ('z', 'x')].into_iter().enumerate()
                {
                    a.values[i + 13] = Some(if key.contains(pos) {
                        scale
                    } else if key.contains(neg) {
                        -scale
                    } else {
                        0.
                    })
                }
            }
            _ => return false,
        }
        if begin && self.held.is_some() {
            let p = self.leases.owners().map(|o| o == Some(Source::Kiosk));
            self.leases = Leases::default();
            self.held = None;
            if let Err(e) = self.board.halt(p) {
                self.fault(e);
                return false;
            }
        }
        if !self.accept(&a, Source::Kiosk, now, wall) {
            return false;
        }
        self.last_press = press;
        self.held = Some(key_id);
        true
    }
}
impl<B: Board> Drop for Controller<B> {
    fn drop(&mut self) {
        self.stop()
    }
}
#[cfg(test)]
mod tests;
