//! Resize only frames that earned a delivery slot. One blocking task per
//! feed at most, with no backlog. The socket task never waits on the codec.
use super::{Header, Image, Preview, NAMES};
use crate::networking::preview_jpeg::reduce;
use std::io;
use tokio::task::JoinSet;

#[derive(Default)]
pub(super) struct Resizes {
    tasks: JoinSet<(usize, Image)>,
    // A superseded job stays busy until joined, but loses permission to send.
    running: [bool; 5],
    wanted: [Option<u8>; 5],
}

impl Resizes {
    pub(super) fn busy(&self) -> bool {
        !self.tasks.is_empty()
    }

    pub(super) fn reconcile(&mut self, preview: &Preview) {
        for (index, level) in self.wanted.iter_mut().enumerate() {
            if *level != preview.resize_level(index) {
                *level = None;
            }
        }
    }

    pub(super) fn submit(&mut self, preview: &Preview, header: &mut Header<'_>) {
        // Header::select has already put the highest-rate camera first.
        header.frames.retain(|image| {
            let i = NAMES
                .iter()
                .position(|&name| name == image.name)
                .expect("scheduled feed");
            let level = preview.resize_level(i);
            if let Some(level) = level.filter(|_| header.originals[i].bytes != *image.payload) {
                if !self.running[i] {
                    self.running[i] = true;
                    self.wanted[i] = Some(level);
                    let mut output = image.clone();
                    self.tasks.spawn_blocking(move || {
                        if let Some(smaller) = reduce(&output.payload, level) {
                            output.bytes = smaller.len();
                            output.payload = smaller.into();
                            output.preview = true;
                        }
                        (i, output)
                    });
                    return false;
                }
            }
            // A photo, exact repeat or overload fallback travels immediately.
            // An older completion may never overwrite this newer sample.
            self.wanted[i] = None;
            true
        });
    }

    pub(super) async fn next(&mut self, preview: &Preview) -> io::Result<Option<Image>> {
        let Some(done) = self.tasks.join_next().await else {
            return Ok(None);
        };
        let (i, image) = done.map_err(io::Error::other)?;
        self.running[i] = false;
        let current = self.wanted[i]
            .take()
            .is_some_and(|level| preview.resize_level(i) == Some(level));
        Ok(current.then_some(image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidated_work_stays_discarded_after_resubscription() {
        let mut preview = Preview::for_stream("dev:boot:v1".into());
        let live = b"dev:boot:v1 preview front_left:12";
        assert!(preview.request(0, live));
        preview.quality(2);
        assert!(preview.set_photos(Some(0)));
        let mut jobs = Resizes::default();
        for change in 0..4 {
            jobs.wanted[0] = preview.resize_level(0);
            assert_eq!(jobs.wanted[0], Some(2));
            match change {
                0 => assert!(preview.request(1, b"dev:boot:v1 preview -")),
                1 => assert!(preview.set_photos(Some(1))),
                2 => assert_eq!(preview.quality(1), 1),
                _ => assert!(preview.set_video(Some(0))),
            }
            jobs.reconcile(&preview);
            assert!(preview.request(2, live));
            assert!(preview.set_photos(Some(0)));
            preview.quality(2);
            assert!(preview.set_video(None));
            jobs.reconcile(&preview);
            assert_eq!(jobs.wanted[0], None);
        }
    }
}
