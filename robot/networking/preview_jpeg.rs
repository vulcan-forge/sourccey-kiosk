//! Optional LAN preview transcoding. The camera JPEG remains the fallback.
use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::{JpegDecoder, JpegScale};

/// Decode directly at the destination scale and keep YCbCr throughout.
/// Reject unsupported inputs before allocating a pixel buffer.
pub fn reduce(jpeg: &[u8], level: u8) -> Option<Vec<u8>> {
    let (scale, width, height, quality) = match level {
        1 => (JpegScale::ThreeQuarters, 240, 180, 32),
        2 => (JpegScale::Half, 160, 120, 24),
        _ => return None,
    };
    if jpeg.len() > 1_048_576 || !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9])
    {
        return None;
    }
    let options = DecoderOptions::default()
        .set_max_width(320)
        .set_max_height(240)
        .set_strict_mode(true)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::YCbCr)
        .jpeg_set_scale(scale);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().ok()?;
    if decoder.dimensions()? != (320, 240)
        || decoder.input_colorspace()? != ColorSpace::YCbCr
        || decoder.output_dimensions()? != (width, height)
    {
        return None;
    }
    let pixels = decoder.decode().ok()?;
    if pixels.len() != width * height * 3 {
        return None;
    }
    let mut output = Vec::with_capacity(jpeg.len().min(16 * 1024));
    Encoder::new(&mut output, quality)
        .encode(&pixels, width as u16, height as u16, ColorType::Ycbcr)
        .ok()?;
    (output.len() < jpeg.len()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(width: u16, height: u16, quality: u8) -> Vec<u8> {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend([x as u8, y as u8, (x ^ y) as u8]);
            }
        }
        let mut jpeg = Vec::new();
        Encoder::new(&mut jpeg, quality)
            .encode(&pixels, width, height, ColorType::Rgb)
            .unwrap();
        jpeg
    }

    #[test]
    fn levels_reduce_size_and_decode_at_expected_dimensions() {
        let jpeg = sample(320, 240, 80);
        let mut previous = jpeg.len();
        for (level, dims) in [(1, (240, 180)), (2, (160, 120))] {
            let preview = reduce(&jpeg, level).unwrap();
            assert!(preview.len() < previous);
            previous = preview.len();
            let mut decoder = JpegDecoder::new(ZCursor::new(&preview));
            let pixels = decoder.decode().unwrap();
            assert_eq!(decoder.dimensions(), Some(dims));
            // Near the bottom left the original is cyan.
            let i = 3 * (dims.0 * (dims.1 - 8) + 8);
            assert!(pixels[i] < 50 && pixels[i + 1] > 170 && pixels[i + 2] > 170);
        }
    }

    #[test]
    fn already_compact_jpeg_is_not_inflated() {
        let jpeg = sample(320, 240, 1);
        assert!(reduce(&jpeg, 1).is_none());
    }

    #[test]
    fn unsupported_or_corrupt_frames_fall_back() {
        let jpeg = sample(320, 240, 80);
        assert!(reduce(&jpeg, 0).is_none());
        assert!(reduce(&jpeg, 3).is_none());
        assert!(reduce(&jpeg[..jpeg.len() - 2], 1).is_none());
        assert!(reduce(&[0xff, 0xd8, 0, 0xff, 0xd9], 2).is_none());
        assert!(reduce(&sample(160, 120, 80), 1).is_none());
        assert!(reduce(&sample(321, 240, 80), 2).is_none());
    }

    #[test]
    #[ignore = "run cargo test --release --lib preview_jpeg -- --ignored --nocapture"]
    fn benchmark_preview() {
        let jpeg = sample(320, 240, 80);
        for level in [1, 2] {
            let start = std::time::Instant::now();
            let mut total = 0;
            for _ in 0..100 {
                total += reduce(std::hint::black_box(&jpeg), level).unwrap().len();
            }
            eprintln!(
                "level {level}: {} -> {} bytes, {:?}/frame",
                jpeg.len(),
                total / 100,
                start.elapsed() / 100
            );
        }
    }
}
