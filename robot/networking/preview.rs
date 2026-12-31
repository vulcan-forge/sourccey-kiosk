//! Optional LAN-only preview scheduling. This module never receives an
//! actuator handle and does no JPEG work on the observation thread.
use super::{
    preview_jpeg::reduce,
    preview_policy::{Policy, Slot, NAMES},
    MAX_COMMAND_BYTES,
};
use crate::{drivers::cameras::Frame, lan::Socket};
use serde_json::{json, Value};
use std::{
    sync::mpsc::{sync_channel, Receiver, SyncSender},
    thread,
};

struct Batch {
    at: u64,
    level: u8,
    frames: Vec<(Frame, u64)>,
}

struct Encoder {
    work: SyncSender<Batch>,
    done: Receiver<Batch>,
}

impl Encoder {
    fn start() -> Option<Self> {
        // At most one batch in progress. A busy encoder declines new work.
        let (work, jobs) = sync_channel::<Batch>(0);
        let (results, done) = sync_channel(1);
        thread::Builder::new()
            .name("preview-jpeg".into())
            .spawn(move || {
                while let Ok(mut batch) = jobs.recv() {
                    batch.frames.retain_mut(|((_, jpeg), _)| {
                        if let Some(smaller) = reduce(jpeg, batch.level) {
                            *jpeg = smaller.into();
                            true
                        } else {
                            false
                        }
                    });
                    let _ = results.try_send(batch);
                }
            })
            .ok()?;
        Some(Self { work, done })
    }
}

pub struct Preview {
    socket: Option<Socket>,
    binding: String,
    policy: Policy,
    encoder: Option<Encoder>,
    previous: Option<u64>,
}

impl Preview {
    pub fn new(address: &str, profile: &Value) -> std::io::Result<Self> {
        // Profile is generated locally by Connector::new.
        let binding = ["device", "boot", "revision"]
            .map(|key| profile[key].as_str().unwrap())
            .join(":");
        Ok(Self {
            socket: Some(Socket::preview(address)?),
            ..Self::for_stream(binding)
        })
    }

    pub(super) fn for_stream(binding: String) -> Self {
        Self {
            socket: None,
            binding,
            policy: Policy::default(),
            encoder: None,
            previous: None,
        }
    }

    pub(super) fn set_video(&mut self, index: Option<usize>) -> bool {
        self.policy.set_video(index)
    }

    pub(super) fn request(&mut self, now: u64, request: &[u8]) -> bool {
        self.policy.request(now, &self.binding, request)
    }

    /// One nonblocking read per observation. Failure disables only this option.
    pub fn poll(&mut self, now: u64, ready: bool) -> bool {
        let mut buf = [0; MAX_COMMAND_BYTES];
        if let Some(socket) = self.socket.as_mut() {
            match socket.receive(&mut buf) {
                Ok(Some((n, _))) if ready => {
                    self.policy.request(now, &self.binding, &buf[..n]);
                }
                Err(_) => {
                    self.socket = None;
                    self.policy = Policy::default();
                }
                _ => {}
            }
        }
        if !self.policy.active(now) {
            self.encoder = None;
            return false;
        }
        if !ready {
            self.record(now, 0, false);
        }
        true
    }

    pub fn available(&self) -> bool {
        self.socket.is_some()
    }

    pub fn record(&mut self, now: u64, bytes: usize, sent: bool) {
        self.policy.record(now, bytes, sent);
    }

    /// Called only for the active LAN packet. Preserve full camera health on
    /// partial packets, and tag each resized JPEG with its own original age.
    pub fn select(&mut self, now: u64, frames: &[Frame], data: &mut Value) -> Vec<Frame> {
        let mut chosen = Vec::with_capacity(5);
        let mut video = json!({});
        for (name, status) in data["cameras"].as_object().into_iter().flatten() {
            video[name] = json!({"healthy":status["healthy"] == true});
        }
        self.choose(
            now,
            false,
            frames.iter().map(|frame| {
                let age = (data["cameras"][frame.0]["age_s"]
                    .as_f64()
                    .unwrap_or_default()
                    * 1000.) as u64;
                (frame, age)
            }),
            |frame, age, reduced, _| {
                let name = frame.0;
                video[name] = json!({"healthy":true,"age_ms":age});
                if reduced {
                    video[name]["preview"] = json!(true);
                }
                chosen.push(frame);
            },
        );
        data["video"] = video;
        data["preview_level"] = json!(self.policy.level());
        chosen
    }

    /// Shared scheduler for interleaved protocol 3 and the native camera link.
    /// A resized image retains its original sample age, including encode time.
    pub(super) fn choose<'a>(
        &mut self,
        now: u64,
        native: bool,
        frames: impl Iterator<Item = (&'a Frame, u64)>,
        mut emit: impl FnMut(Frame, u64, bool, bool),
    ) {
        let select = if native {
            Policy::select_native
        } else {
            Policy::select
        };
        let slots = select(&mut self.policy, now);
        let level = self.policy.level();
        let dt = self
            .previous
            .replace(now)
            .map_or(33, |t| now.saturating_sub(t).clamp(15, 80));
        let mut next = [Slot::Skip; 5];
        if level > 0 {
            // Predict just one publication ahead. On a miss the current
            // original is already encoded and can be sent immediately.
            next = select(&mut self.policy.clone(), now + dt);
            if let Some(index) = self.policy.video {
                next[index] = Slot::Skip;
            }
            if self.encoder.is_none() && next.contains(&Slot::Extra) {
                self.encoder = Encoder::start();
            }
        } else {
            self.encoder = None;
        }
        let result = self
            .encoder
            .as_ref()
            .and_then(|e| e.done.try_recv().ok())
            .filter(|b| b.level == level && Some(b.at) == now.checked_sub(dt));
        let mut pending = Vec::new();
        for (frame @ (name, _), age) in frames {
            let Some(i) = NAMES.iter().position(|n| n == name) else {
                continue;
            };
            if next[i] == Slot::Extra {
                pending.push((frame.clone(), age));
            }
            if slots[i] == Slot::Skip {
                continue;
            }
            if slots[i] == Slot::Extra && self.policy.video == Some(i) {
                emit(frame.clone(), age, false, true);
                continue;
            }
            if slots[i] == Slot::Extra {
                if let Some((small, old_age)) = result.as_ref().and_then(|b| {
                    b.frames
                        .iter()
                        .find(|((n, _), a)| n == name && a.saturating_add(dt) < 500)
                }) {
                    emit(small.clone(), old_age + dt, true, false);
                    continue;
                }
            }
            emit(frame.clone(), age, false, false);
        }
        if let Some(worker) = self.encoder.as_ref().filter(|_| !pending.is_empty()) {
            let _ = worker.work.try_send(Batch {
                at: now,
                level,
                frames: pending,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::networking::encode_observation;

    fn fixture() -> Preview {
        Preview {
            socket: None,
            binding: "test:boot:r".into(),
            policy: Policy::default(),
            encoder: None,
            previous: None,
        }
    }

    #[test]
    fn reduced_results_are_only_used_on_the_next_extra_slot() {
        let mut p = fixture();
        let request = b"test:boot:r preview front_left:12";
        p.policy.request(0, &p.binding, request);
        p.record(1000, 1_100_000, true);
        assert_eq!(p.policy.level(), 1);
        let mut data = json!({"cameras":{"front_left":{"healthy":true, "age_s":0.01}}});
        let frames = vec![("front_left", vec![1; 50].into())];
        let (work, _rx) = sync_channel(0);
        let (tx, done) = sync_channel(1);
        p.encoder = Some(Encoder { work, done });
        let mut reduced = 0;
        let mut full = 0;
        for i in 0..15 {
            let now = 1000 + i * 33;
            if i > 0 {
                tx.try_send(Batch {
                    at: now - 33,
                    level: 1,
                    frames: vec![(("front_left", vec![2; 10].into()), 10)],
                })
                .unwrap();
            }
            let chosen = p.select(now, &frames, &mut data);
            if let Some((_, jpeg)) = chosen.first() {
                let meta = &data["video"]["front_left"];
                if meta["preview"] == true {
                    reduced += 1;
                    assert_eq!(jpeg.len(), 10);
                    assert_eq!(meta["age_ms"], 43);
                } else {
                    full += 1;
                    assert_eq!(jpeg.len(), 50);
                    assert_eq!(meta["age_ms"], 10);
                }
            }
        }
        assert!(reduced > 0 && full >= 2);
        assert_eq!(frames[0].1.len(), 50);
    }

    #[test]
    fn five_feed_wire_budget() {
        let mut jpeg = vec![1; 24 * 1024];
        jpeg[..2].copy_from_slice(&[255, 216]);
        jpeg[24 * 1024 - 2..].copy_from_slice(&[255, 217]);
        let frames: Vec<Frame> = NAMES
            .iter()
            .map(|&name| (name, jpeg.clone().into()))
            .collect();
        let mut data = json!({"schema_version":1, "host_time_ms":1000, "cameras":{}});
        for name in NAMES {
            data["cameras"][name] = json!({"healthy":true,"age_s":0.003});
        }
        let mut packet = Vec::new();
        let mut state = [None; 16];
        state[12] = Some(0.);
        let mut size = |items: &[Frame], data: &Value, partial| {
            let refs: Vec<_> = items.iter().map(|(n, b)| (*n, b.as_slice())).collect();
            encode_observation(&mut packet, &state, &refs, data, partial).unwrap();
            packet.len()
        };
        let baseline = size(&frames, &data, false);
        for hz in [15, 30] {
            let mut p = fixture();
            let mut bytes = 0;
            let mut images = 0;
            for tick in 0..hz * 10 {
                let now = tick * 1000 / hz;
                if tick % hz == 0 {
                    assert!(p.policy.request(now, &p.binding, b"test:boot:r preview front_left:5,front_bottom:5,front_right:5,wrist_left:5,wrist_right:5"));
                }
                let selected = p.select(now, &frames, &mut data);
                images += selected.len();
                let len = size(&selected, &data, true);
                bytes += len;
                p.record(now, len, true);
            }
            assert_eq!(p.policy.level(), 0);
            assert!((248..=252).contains(&images));
            let full = baseline * hz as usize * 10;
            assert!(bytes * 2 < full);
            eprintln!("{hz} Hz, 10 seconds, 5 cameras, 24 KiB each: {full} -> {bytes} bytes, {images} images");
        }
    }
}
