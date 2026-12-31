//! One opt-in hardware encoder per native connection. No driver or control
//! handles leave the host. Inputs are bounded JPEGs or packed YUYV.
//! No shell, caller-selected executable, file input or network output.
use super::Image;
use crate::drivers::cameras::yuyv;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{sync_channel, SyncSender, TrySendError},
        Arc,
    },
    thread,
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{timeout_at, Instant},
};
use zune_jpeg::{
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    JpegDecoder,
};

pub(super) fn configured() -> Option<&'static str> {
    match std::env::var("SOURCCEY_H264_ENCODER").as_deref() {
        Ok("h264_nvenc") => Some("h264_nvenc"),
        Ok("h264_v4l2m2m") => Some("h264_v4l2m2m"),
        Ok("h264_vaapi") => Some("h264_vaapi"),
        #[cfg(debug_assertions)]
        Ok("test_libx264") => Some("libx264"),
        _ => None,
    }
}

fn command(encoder: &str, direct: bool) -> Command {
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.args([
        "-nostdin",
        "-loglevel",
        "quiet",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-analyzeduration",
        "1",
        "-probesize",
        "32",
    ]);
    if encoder == "h264_vaapi" {
        cmd.args(["-vaapi_device", "/dev/dri/renderD128"]);
    }
    cmd.args([
        "-f",
        "rawvideo",
        "-framerate",
        "15",
        "-video_size",
        "320x240",
        "-pixel_format",
        if direct { "yuyv422" } else { "rgb24" },
        "-i",
        "pipe:0",
        "-map",
        "0:v:0",
        "-threads",
        "1",
        "-c:v",
        encoder,
        "-g",
        "5",
        "-bf",
        "0",
        "-b:v",
        "400k",
        "-maxrate",
        "600k",
        "-bufsize",
        "150k",
    ]);
    if encoder == "h264_vaapi" {
        cmd.args([
            "-vf",
            "format=nv12,hwupload",
            "-async_depth",
            "1",
            "-profile:v",
            "constrained_baseline",
        ]);
    } else {
        cmd.args(["-pix_fmt", "yuv420p", "-profile:v", "baseline"]);
    }
    match encoder {
        "h264_nvenc" => {
            cmd.args([
                "-preset",
                "p1",
                "-tune",
                "ull",
                "-zerolatency",
                "1",
                "-delay",
                "0",
            ]);
        }
        #[cfg(debug_assertions)]
        "libx264" => {
            cmd.args(["-preset", "ultrafast", "-tune", "zerolatency"]);
        }
        _ => {}
    }
    // Emit the exact packet length before its Annex B bytes. Raw Annex B
    // alone would require waiting for the next frame to delimit this one.
    cmd.args([
        "-f",
        "tee",
        "[f=framecrc:flush_packets=1]pipe:2|[f=h264:flush_packets=1]pipe:1",
    ]);
    cmd
}

// One encoder job can be outstanding. The sender borrows the worker's
// completed allocation via Arc through the entire vectored socket write.
// A slow sender keeps its bytes. Never clone an old payload to replace it.
#[derive(Default)]
struct Output(Arc<Vec<u8>>);

impl Output {
    fn writable(&mut self) -> &mut Vec<u8> {
        if Arc::get_mut(&mut self.0).is_none() {
            self.0 = Arc::default();
        }
        Arc::get_mut(&mut self.0).unwrap()
    }

    fn packet(&mut self, reader: &mut impl Read, length: usize) -> Option<bool> {
        let out = self.writable();
        if out.capacity() < length {
            // Reserve the next page, bounded by packet_length's 256 KiB limit.
            out.reserve_exact(length.next_multiple_of(4096) - out.len());
        }
        out.resize(length, 0);
        reader.read_exact(out).ok()?;
        access_unit(out)
    }
}

pub(super) struct Encoder {
    process: Child,
    input: SyncSender<(Image, bool)>,
    pub(super) direct: Option<&'static str>,
    output: mpsc::Receiver<Image>,
    deadline: Option<Instant>,
    last_submit: u64,
    direct_until: Option<Instant>,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // Also unblocks a worker stuck in read_exact/write_all.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Encoder {
    pub fn start(backend: &str, direct: Option<&'static str>) -> Option<Self> {
        let mut process = command(backend, direct.is_some()).spawn().ok()?;
        let mut input = process.stdin.take()?;
        let mut bytes = process.stdout.take()?;
        let mut sizes = BufReader::new(process.stderr.take()?);
        let (sender, jobs) = sync_channel::<(Image, bool)>(1);
        let (results, receiver) = mpsc::channel(1);
        let encoder = Self {
            process,
            direct,
            input: sender,
            output: receiver,
            deadline: None,
            last_submit: 0,
            direct_until: direct.map(|_| Instant::now() + Duration::from_secs(2)),
        };
        thread::Builder::new()
            .name("preview-avc".into())
            .spawn(move || {
                let mut rgb = if direct.is_some() {
                    Vec::new()
                } else {
                    vec![0u8; 320 * 240 * 3]
                };
                let mut previous = 0;
                let mut line = String::with_capacity(128);
                let mut output = Output::default();
                while let Ok((mut image, video)) = jobs.recv() {
                    let source = image.payload;
                    if let Some(name) = direct {
                        if name != image.name || source.len() != yuyv::SIZE {
                            break;
                        }
                        if !video {
                            if yuyv::snapshot_into(&source, output.writable()).is_none() {
                                break;
                            }
                            drop(source);
                            image.bytes = output.0.len();
                            image.payload = output.0.clone();
                            image.preview = false;
                            if results.blocking_send(image).is_err() {
                                break;
                            }
                            continue;
                        }
                        // Pass the capture allocation directly to the pipe. The
                        // driver can reclaim it as soon as write_all completes.
                        if input.write_all(&source).is_err() {
                            break;
                        }
                        drop(source);
                    } else {
                        if !video || !decode(&source, &mut rgb) {
                            break;
                        }
                        drop(source);
                        if input.write_all(&rgb).is_err() {
                            break;
                        }
                    }
                    let Some(length) = packet_length(&mut sizes, &mut line) else {
                        break;
                    };
                    let Some(key) = output.packet(&mut bytes, length) else {
                        break;
                    };
                    if (!key && previous == 0) || image.captured_ms <= previous {
                        break;
                    }
                    image.previous_ms = Some(if key { 0 } else { previous });
                    previous = image.captured_ms;
                    image.preview = true;
                    image.bytes = length;
                    image.payload = output.0.clone();
                    if results.blocking_send(image).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(encoder)
    }

    pub fn submit(&mut self, image: Image, video: bool) -> Result<(), Image> {
        // Transfer ownership instead of retaining another Arc. Return the
        // original frame intact on backpressure for the JPEG fallback.
        let stamp = image.captured_ms;
        if stamp <= self.last_submit || self.deadline.is_some() {
            return Err(image);
        }
        if let Err(TrySendError::Full((original, _)) | TrySendError::Disconnected((original, _))) =
            self.input.try_send((image, video))
        {
            return Err(original);
        }
        self.last_submit = stamp;
        let now = Instant::now();
        self.direct_until = self.direct.map(|_| now + Duration::from_secs(2));
        self.deadline = Some(now + Duration::from_millis(300));
        Ok(())
    }

    // Cancellation-safe. Renewals and unrelated JPEGs continue during a job.
    pub async fn next(&mut self) -> Option<Image> {
        let Some(deadline) = self.deadline else {
            // Bound the lifetime of an idle child if raw negotiation fails
            // or a simultaneous JPEG reader preempts the selected camera.
            if let Some(until) = self.direct_until {
                tokio::time::sleep_until(until).await;
                return None;
            }
            return std::future::pending().await;
        };
        let image = timeout_at(deadline, self.output.recv())
            .await
            .ok()
            .flatten();
        self.deadline = None;
        image
    }
}

fn decode(jpeg: &[u8], rgb: &mut [u8]) -> bool {
    let opts = DecoderOptions::default()
        .set_max_width(320)
        .set_max_height(240)
        .set_strict_mode(true)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), opts);
    decoder.decode_headers().is_ok()
        && decoder.dimensions() == Some((320, 240))
        && decoder.input_colorspace() == Some(ColorSpace::YCbCr)
        && decoder.decode_into(rgb).is_ok()
}

fn packet_length(input: &mut impl BufRead, line: &mut String) -> Option<usize> {
    for _ in 0..16 {
        line.clear();
        if input.take(512).read_line(line).ok()? == 0 || !line.ends_with('\n') {
            return None;
        }
        if line.starts_with('#') {
            continue;
        }
        let mut fields = line.split(',');
        if fields.next()?.trim() != "0" {
            return None;
        }
        let size = fields.nth(3)?.trim().parse::<usize>().ok()?;
        return (5..=262144).contains(&size).then_some(size);
    }
    None
}

fn access_unit(bytes: &[u8]) -> Option<bool> {
    let (mut sps, mut pps) = (false, false);
    for nal in bytes.windows(4).filter(|w| w[..3] == [0, 0, 1]) {
        match nal[3] & 31 {
            7 => sps = true,
            8 => pps = true,
            5 => return (sps && pps).then_some(true),
            1 => return Some(false),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reused_packets_are_exact_and_slow_readers_keep_their_frame() {
        let mut slot = Output::default();
        let large = [0, 0, 0, 1, 0x41, 1, 2, 3, 4];
        let small = [0, 0, 0, 1, 0x41, 8];
        assert_eq!(slot.packet(&mut large.as_slice(), large.len()), Some(false));
        let storage = slot.0.as_ptr();
        let tag = Arc::as_ptr(&slot.0);
        let combined = [small.as_slice(), large.as_slice()].concat();
        let mut stream = combined.as_slice();
        assert_eq!(slot.packet(&mut stream, small.len()), Some(false));
        assert_eq!(storage, slot.0.as_ptr());
        assert_eq!(tag, Arc::as_ptr(&slot.0));
        assert_eq!(slot.0.as_slice(), small);
        assert_eq!(stream, large);
        let pending = slot.0.clone();
        assert_eq!(slot.packet(&mut stream, large.len()), Some(false));
        assert!(stream.is_empty());
        assert!(!Arc::ptr_eq(&pending, &slot.0));
        assert_eq!(pending.as_slice(), small);
        assert_eq!(slot.0.as_slice(), large);
        assert!(slot.packet(&mut small.as_slice(), large.len()).is_none());
        assert_eq!(pending.as_slice(), small);
    }

    #[test]
    fn packet_and_snapshot_share_retired_storage_without_exposing_raw_pixels() {
        let raw = [76, 85, 76, 255].repeat(yuyv::SIZE / 4);
        let mut slot = Output::default();
        yuyv::snapshot_into(&raw, slot.writable()).unwrap();
        let addr = slot.0.as_ptr();
        let sample = slot.0.clone();
        assert!(sample.starts_with(&[255, 216]));
        drop(sample);
        let delta = [0, 0, 1, 0x41, 2];
        assert_eq!(slot.packet(&mut delta.as_slice(), delta.len()), Some(false));
        assert_eq!(slot.0.as_slice(), delta);
        assert_eq!(slot.0.as_ptr(), addr);
        yuyv::snapshot_into(&raw, slot.writable()).unwrap();
        assert_eq!(slot.0.as_ptr(), addr);
        assert!(slot.0.starts_with(&[255, 216]) && slot.0.ends_with(&[255, 217]));
    }

    #[test]
    #[ignore = "repeatable output storage benchmark, no camera or encoder needed"]
    fn benchmark_packet_reuse() {
        let mut packet = vec![127u8; 24576];
        packet[..5].copy_from_slice(&[0, 0, 0, 1, 0x41]);
        let mut slot = Output::default();
        let mut same = 0;
        let start = Instant::now();
        for tick in 0..2500 {
            let bytes = &packet[..packet.len() - tick % 1024];
            let addr = slot.0.as_ptr();
            let ptr = Arc::as_ptr(&slot.0);
            assert_eq!(
                slot.packet(&mut std::hint::black_box(bytes), bytes.len()),
                Some(false)
            );
            let wire = std::hint::black_box(slot.0.clone());
            assert_eq!(wire.len(), bytes.len());
            same += usize::from(wire.as_ptr() == addr && ptr == Arc::as_ptr(&wire));
        }
        eprintln!(
            "24 KiB synthetic AVC output, {same}/2500 retained allocations, {:?}",
            start.elapsed()
        );
        assert_eq!(same, 2499);
    }

    #[test]
    fn validate_bounded_encoder_packets() {
        let mut line = String::new();
        assert_eq!(
            packet_length(&mut &b"#tb\n0, 1, 1, 1, 218, 0x1234\n"[..], &mut line),
            Some(218)
        );
        for bad in [
            "",
            "0,0,0,0,0,0\n",
            "0,0,0,0,262145,0\n",
            "1,0,0,0,1024,1\n",
        ] {
            assert!(packet_length(&mut bad.as_bytes(), &mut line).is_none());
        }
        assert_eq!(access_unit(&[0, 0, 1, 0x65, 0]), None);
        assert_eq!(
            access_unit(&[0, 0, 1, 0x67, 0, 0, 1, 0x68, 0, 0, 1, 0x65]),
            Some(true)
        );
        assert_eq!(access_unit(&[0, 0, 0, 1, 0x41]), Some(false));
    }
}
