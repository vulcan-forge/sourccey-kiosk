//! Only the passive dashboard may consume a panel's completed read.
//! Controls, calibration and audio actions always dispatch their own requests.
use serde_json::Value;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Sample {
    started: Option<Instant>,
    value: Option<Value>,
}

impl Sample {
    fn publish(&mut self, started: Instant, reply: Option<&Value>) {
        if self.started.is_none_or(|last| started > last) {
            self.started = Some(started);
            self.value = reply.cloned();
        }
    }

    fn take(&mut self, now: Instant, period: Duration) -> Option<Value> {
        let value = self.value.take()?;
        (now.saturating_duration_since(self.started?) < period).then_some(value)
    }
}

#[derive(Default)]
pub struct Monitor(Mutex<Sample>);
impl Monitor {
    const fn new() -> Self {
        Self(Mutex::new(Sample {
            started: None,
            value: None,
        }))
    }
    pub fn publish(&self, started: Instant, reply: Option<&Value>) {
        self.0.lock().unwrap().publish(started, reply)
    }
    pub fn read(
        &self,
        period: Duration,
        force: bool,
        next: &mut Instant,
        fetch: impl FnOnce() -> Value,
    ) -> Option<Value> {
        let now = Instant::now();
        {
            let mut sample = self.0.lock().unwrap();
            if !force {
                if let Some(value) = sample.take(now, period) {
                    // Count from capture, not from the later UI tick. Otherwise
                    // a shared System sample could be shown for almost 20s.
                    *next = sample.started? + period;
                    return Some(value);
                }
                if now < *next {
                    return None;
                }
            }
            // A slow older panel read must not replace this newer request.
            sample.publish(now, None);
        }
        *next = now + period;
        Some(fetch())
    }
}
pub static STATUS: Monitor = Monitor::new();
pub static AUDIO: Monitor = Monitor::new();
pub static SYSTEM: Monitor = Monitor::new();

pub fn monitor(op: &str) -> Option<&'static Monitor> {
    match op {
        "status" => Some(&STATUS),
        "audioStatus" => Some(&AUDIO),
        "system" => Some(&SYSTEM),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn once_only_and_no_replay_after_failure_or_timeout() {
        let mut sample = Sample::default();
        let period = Duration::from_secs(1);
        let a = Instant::now();
        let b = a + period;
        let old = Value::from(1);
        let new = Value::from(2);
        sample.publish(b, Some(&new));
        sample.publish(a, Some(&old));
        assert_eq!(sample.take(b, period), Some(new.clone()));
        assert_eq!(sample.take(b, period), None);
        sample.publish(b + period, Some(&old));
        assert_eq!(sample.take(b + period * 2, period), None);
        sample.publish(b + period * 3, Some(&old));
        sample.publish(b + period * 4, None);
        assert_eq!(sample.take(b + period * 4, period), None);
    }
    #[test]
    fn passive_only_and_refresh_always_dispatches() {
        for op in [
            "drive",
            "stop",
            "audioVolume",
            "audioDirection",
            "password",
            "calibration",
        ] {
            assert!(monitor(op).is_none());
        }
        let m = Monitor::new();
        let period = Duration::from_secs(2);
        let reply = Value::from(7);
        let started = Instant::now();
        let mut next = started;
        m.publish(started, Some(&reply));
        assert_eq!(
            m.read(period, false, &mut next, || panic!("duplicate read")),
            Some(reply.clone())
        );
        assert_eq!(next, started + period);
        assert_eq!(
            m.read(period, false, &mut next, || panic!("early poll")),
            None
        );
        m.publish(Instant::now(), Some(&reply));
        assert_eq!(
            m.read(period, true, &mut next, || Value::Null),
            Some(Value::Null)
        );
    }
}
