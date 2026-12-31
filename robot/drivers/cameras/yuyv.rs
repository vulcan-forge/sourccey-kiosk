//! One packed YUYV capture, backed by owned storage or a bounded DMA-BUF lease.
use super::{Arc, Frame, Instant, CAMERAS};
use jpeg_encoder::{Encoder, ImageBuffer, JpegColorType};

pub(crate) const SIZE: usize = 320 * 240 * 2;

#[derive(Clone)]
pub struct Capture {
    pub(crate) frame: Frame,
    pub(crate) mapped: Option<super::dma::Lease>,
    pub(crate) at: Instant,
}

impl Capture {
    pub fn new(name: &'static str, pixels: Arc<Vec<u8>>, at: Instant) -> Option<Self> {
        (pixels.len() == SIZE && CAMERAS.iter().any(|(id, _)| *id == name)).then_some(Self {
            frame: (name, pixels),
            mapped: None,
            at,
        })
    }
}

// Full-size snapshots need JPEG. Supply YCbCr row by row directly from
// packed 4:2:2, never allocate or round-trip through an RGB frame.
struct Rows<'a>(&'a [u8]);
impl ImageBuffer for Rows<'_> {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        JpegColorType::Ycbcr
    }
    fn width(&self) -> u16 {
        320
    }
    fn height(&self) -> u16 {
        240
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let start = usize::from(y) * 640;
        for p in self.0[start..start + 640].as_chunks::<4>().0 {
            buffers[0].extend([p[0], p[2]]);
            buffers[1].extend([p[1], p[1]]);
            buffers[2].extend([p[3], p[3]]);
        }
    }
}
pub(crate) fn snapshot_into(bytes: &[u8], jpeg: &mut Vec<u8>) -> Option<()> {
    jpeg.clear();
    if bytes.len() != SIZE {
        return None;
    }
    jpeg.reserve(24 * 1024);
    Encoder::new(jpeg, 85).encode_image(Rows(bytes)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_source_and_full_size_snapshot() {
        use zune_jpeg::{zune_core::bytestream::ZCursor, JpegDecoder};
        let mut jpeg = vec![1];
        for size in [0, SIZE - 1, SIZE + 1] {
            let bytes = vec![0; size];
            assert!(snapshot_into(&bytes, &mut jpeg).is_none());
            assert!(jpeg.is_empty());
            assert!(Capture::new("front_left", bytes.into(), Instant::now()).is_none());
        }
        let bytes = [76, 85, 76, 255].repeat(SIZE / 4);
        assert!(Capture::new("unknown", bytes.clone().into(), Instant::now()).is_none());
        snapshot_into(&bytes, &mut jpeg).unwrap();
        let storage = jpeg.as_ptr();
        let first_len = jpeg.len();
        snapshot_into(&bytes, &mut jpeg).unwrap();
        assert_eq!(jpeg.as_ptr(), storage);
        assert_eq!(jpeg.len(), first_len);
        let mut decoder = JpegDecoder::new(ZCursor::new(&jpeg));
        let rgb = decoder.decode().unwrap();
        assert_eq!(decoder.dimensions(), Some((320, 240)));
        assert!(rgb[0] > 240 && rgb[1] < 12 && rgb[2] < 12);
    }
}
