//! Camera-ready notifications for the existing native socket task. A bit
//! indicates a new sample, never a queue of bytes. Slow clients see only
//! the latest complete capture of each requested camera.
use super::{yuyv::Capture, Cameras, Frame, Slot, CAMERAS, FRESH, READER_GRACE};
use crate::networking::preview_policy::NAMES;
use std::{
    sync::{
        atomic::{AtomicU64, AtomicU8, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};
use tokio::sync::Notify;

struct Wake {
    ready: Notify,
    pending: AtomicU8,
    start: Instant,
    until_ms: AtomicU64,
}
impl Wake {
    fn live(&self) -> bool {
        self.start.elapsed().as_millis() < u128::from(self.until_ms.load(Ordering::Acquire))
    }
}

// Installed under the capture slot's existing lock. No socket, encoder,
// or camera handles are retained by this notification.
pub(super) struct Listener {
    wake: Arc<Wake>,
    bit: u8,
    direct: bool,
    last: u64,
}

impl Slot {
    pub(super) fn preview_demand(&mut self) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        if !listener.wake.live() {
            return false;
        }
        let until = Instant::now() + READER_GRACE;
        if listener.direct {
            self.direct_until = Some(until);
        } else {
            self.reader_until = Some(until);
        }
        true
    }

    pub(super) fn preview_ready(&self) {
        if let Some(l) = &self.listener {
            if l.wake.pending.fetch_or(l.bit, Ordering::Release) == 0 {
                l.wake.ready.notify_one();
            }
        }
    }
}

// The service owns all capture workers. Cloning only the slots ensures
// waiting on the consumer cannot keep a camera or worker alive at shutdown.
pub(crate) struct CameraEvents {
    slots: Vec<Arc<Mutex<Slot>>>,
    wake: Arc<Wake>,
}

impl CameraEvents {
    pub(crate) fn new(cameras: Arc<Cameras>) -> Self {
        Self {
            slots: cameras.slots.clone(),
            wake: Arc::new(Wake {
                ready: Notify::new(),
                pending: AtomicU8::new(0),
                start: Instant::now(),
                until_ms: AtomicU64::new(0),
            }),
        }
    }

    /// A native subscription alone must not start capturing for a client
    /// without a live LAN observation link. Observation ticks grant a short
    /// lease but never wake the publisher or move frame data.
    pub(crate) fn observed(&self) {
        self.wake.until_ms.store(
            (self.wake.start.elapsed() + FRESH).as_millis() as u64,
            Ordering::Release,
        );
    }

    pub(crate) fn subscribe(&self, rates: [u8; 5], direct: Option<&'static str>) {
        for (i, (slot, (name, _))) in self.slots.iter().zip(CAMERAS).enumerate() {
            // V4L2 device order differs from the connector's wire order.
            let enabled = NAMES
                .iter()
                .zip(rates)
                .any(|(&n, rate)| n == name && rate > 0);
            let mut slot = slot.lock().unwrap();
            if !enabled {
                slot.listener = None;
                continue;
            }
            let direct = direct == Some(name);
            if slot
                .listener
                .as_ref()
                .is_some_and(|l| l.direct == direct && Arc::ptr_eq(&self.wake, &l.wake))
            {
                continue;
            }
            slot.listener = Some(Listener {
                wake: self.wake.clone(),
                bit: 1 << i,
                direct,
                last: slot.sequence,
            });
        }
    }

    pub(crate) fn clear(&self) {
        for slot in &self.slots {
            let mut slot = slot.lock().unwrap();
            if slot
                .listener
                .as_ref()
                .is_some_and(|l| Arc::ptr_eq(&self.wake, &l.wake))
            {
                slot.listener = None;
            }
        }
        self.wake.pending.store(0, Ordering::Release);
        self.wake.until_ms.store(0, Ordering::Release);
    }

    pub(crate) async fn changed(&self) {
        loop {
            self.wake.ready.notified().await;
            if self.wake.pending.load(Ordering::Acquire) != 0 {
                return;
            }
        }
    }

    pub(crate) fn latest(&self, jpeg: &mut Vec<(Frame, Instant)>) -> Option<Capture> {
        jpeg.clear();
        let mask = self.wake.pending.swap(0, Ordering::AcqRel);
        if !self.wake.live() {
            return None;
        }
        let mut raw = None;
        let now = Instant::now();
        for (i, (slot, (name, _))) in self.slots.iter().zip(CAMERAS).enumerate() {
            if mask & (1 << i) == 0 {
                continue;
            }
            let mut slot = slot.lock().unwrap();
            let seq = slot.sequence;
            let Some(listener) = &mut slot.listener else {
                continue;
            };
            // A capture racing the mask exchange can signal twice, but must
            // not spend a second budget slot or invent a new timestamp.
            if !Arc::ptr_eq(&self.wake, &listener.wake) || seq == listener.last {
                continue;
            }
            listener.last = seq;
            let direct = listener.direct;
            let Some((at, bytes)) = &slot.last else {
                continue;
            };
            if now.saturating_duration_since(*at) >= FRESH {
                continue;
            }
            if slot.is_yuyv {
                if direct {
                    raw = if let Some(lease) = &slot.mapped {
                        Some(Capture {
                            frame: (name, bytes.clone()),
                            at: *at,
                            mapped: Some(lease.clone()),
                        })
                    } else {
                        Capture::new(name, bytes.clone(), *at)
                    };
                }
            } else {
                jpeg.push(((name, bytes.clone()), *at));
            }
        }
        raw
    }
}

impl Drop for CameraEvents {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests;
