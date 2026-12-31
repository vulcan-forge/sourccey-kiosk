//! One opt-in hardware encoder per native connection. No driver or control
//! handles leave the host. Inputs are bounded JPEGs or packed YUYV.
//! No shell, caller-selected executable, file input or network output.
use super::Image;
use crate::drivers::cameras::{dma::Lease, yuyv};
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
    JpegDecoder, JpegScale,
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

#[derive(Clone, Copy)]
struct Profile {
    size: &'static str,
    dims: (usize, usize),
    scale: Option<JpegScale>,
    rates: [&'static str; 3],
}

fn profile(level: u8) -> Profile {
    match level {
        1 => Profile {
            size: "240x180",
            dims: (240, 180),
            scale: Some(JpegScale::ThreeQuarters),
            rates: ["240k", "360k", "90k"],
        },
        2 => Profile {
            size: "160x120",
            dims: (160, 120),
            scale: Some(JpegScale::Half),
            rates: ["120k", "180k", "45k"],
        },
        _ => Profile {
            size: "320x240",
            dims: (320, 240),
            scale: None,
            rates: ["400k", "600k", "150k"],
        },
    }
}

fn command(encoder: &str, direct: bool, profile: Profile) -> Command {
    input_command(encoder, if direct { "yuyv422" } else { "yuv420p" }, profile)
}

fn input_command(encoder: &str, format: &str, profile: Profile) -> Command {
    let direct = format == "yuyv422";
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
        if direct { "320x240" } else { profile.size },
        "-pixel_format",
        format,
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
        profile.rates[0],
        "-maxrate",
        profile.rates[1],
        "-bufsize",
        profile.rates[2],
    ]);
    // JPEG input is decoded at the target size. Raw captures stay full
    // size for snapshots and are scaled only on their video path.
    let mut filters = Vec::new();
    if direct && profile.scale.is_some() {
        filters.push(format!(
            "scale={}:{}:flags=fast_bilinear",
            profile.dims.0, profile.dims.1
        ));
    }
    if encoder == "h264_vaapi" {
        filters.push("format=nv12,hwupload".to_owned());
    }
    if !filters.is_empty() {
        cmd.args(["-vf", &filters.join(",")]);
    }
    if encoder == "h264_vaapi" {
        cmd.args(["-async_depth", "1", "-profile:v", "constrained_baseline"]);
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
        #[cfg(any(test, debug_assertions))]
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
    pub(super) level: u8,
    process: Child,
    input: SyncSender<(Image, bool, Option<Lease>)>,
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
    pub fn start(backend: &str, direct: Option<&'static str>, level: u8) -> Option<Self> {
        let profile = profile(level);
        let mut process = command(backend, direct.is_some(), profile).spawn().ok()?;
        let mut input = process.stdin.take()?;
        let mut bytes = process.stdout.take()?;
        let mut sizes = BufReader::new(process.stderr.take()?);
        let (sender, jobs) = sync_channel::<(Image, bool, Option<Lease>)>(1);
        let (results, receiver) = mpsc::channel(1);
        let encoder = Self {
            level,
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
                let mut scratch = Vec::new();
                let mut yuv = if direct.is_some() {
                    Vec::new()
                } else {
                    vec![0u8; profile.dims.0 * profile.dims.1 * 3 / 2]
                };
                let mut previous = 0;
                let mut line = String::with_capacity(128);
                let mut output = Output::default();
                while let Ok((mut image, video, mapped)) = jobs.recv() {
                    let source = image.payload;
                    if let Some(name) = direct {
                        if name != image.name {
                            break;
                        }
                        let consume = |bytes: &[u8]| {
                            if bytes.len() != yuyv::SIZE {
                                return false;
                            }
                            if video {
                                input.write_all(bytes).is_ok()
                            } else {
                                yuyv::snapshot_into(bytes, output.writable()).is_some()
                            }
                        };
                        let success = match mapped {
                            Some(lease) => lease.read(consume),
                            None => {
                                let mut consume = consume;
                                consume(&source)
                            }
                        };
                        drop(source);
                        if !success {
                            break;
                        }
                        if !video {
                            image.bytes = output.0.len();
                            image.payload = output.0.clone();
                            image.preview = false;
                            if results.blocking_send(image).is_err() {
                                break;
                            }
                            continue;
                        }
                    } else {
                        if !video || !decode(&source, &mut yuv, &mut scratch, profile) {
                            break;
                        }
                        drop(source);
                        if input.write_all(&yuv).is_err() {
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
        self.submit_source(image, video, None)
    }

    pub(super) fn submit_source(
        &mut self,
        image: Image,
        video: bool,
        mapped: Option<Lease>,
    ) -> Result<(), Image> {
        // Transfer ownership instead of retaining another Arc. Return the
        // original frame intact on backpressure for the JPEG fallback.
        let stamp = image.captured_ms;
        if stamp <= self.last_submit || self.deadline.is_some() {
            return Err(image);
        }
        if let Err(
            TrySendError::Full((original, _, _)) | TrySendError::Disconnected((original, _, _)),
        ) = self.input.try_send((image, video, mapped))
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

// JPEG samples use full range. Produce limited-range I420 for the same
// video levels as FFmpeg's RGB conversion, without an RGB round trip.
fn luma(v: u8) -> u8 {
    16 + ((u16::from(v) * 219 + 127) / 255) as u8
}
fn chroma(v: u8) -> u8 {
    16 + ((u16::from(v) * 224 + 127) / 255) as u8
}

fn decode(jpeg: &[u8], out: &mut [u8], scratch: &mut Vec<u8>, profile: Profile) -> bool {
    let (w, h) = profile.dims;
    let size = w * h;
    if out.len() != size * 3 / 2 {
        return false;
    }
    let mut opts = DecoderOptions::default()
        .set_max_width(320)
        .set_max_height(240)
        .set_strict_mode(true)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::YCbCr);
    if let Some(scale) = profile.scale {
        opts = opts.jpeg_set_scale(scale);
    }
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), opts);
    if decoder.decode_headers().is_err()
        || decoder.dimensions() != Some((320, 240))
        || decoder.output_dimensions() != Some(profile.dims)
        || decoder.input_colorspace() != Some(ColorSpace::YCbCr)
    {
        return false;
    }
    let (y, uv) = out.split_at_mut(size);
    let (u, v) = uv.split_at_mut(size / 4);
    if profile.scale.is_none() {
        let mut raw = decoder.raw_output();
        let Some(layout) = raw.layout() else {
            return false;
        };
        let shape = |i: usize| {
            let p = &layout[i];
            (p.width, p.height, p.stride, p.byte_size)
        };
        // Only use tightly packed natural planes. Other sampling factors
        // use the decoder's scaled YCbCr output below.
        if raw.num_components() == Some(3) && shape(0) == (w, h, w, size) && shape(1) == shape(2) {
            if shape(1) == (w / 2, h / 2, w / 2, size / 4) {
                if raw.decode_into_planes(&mut [y, u, v]).is_err() {
                    return false;
                }
                for p in y {
                    *p = luma(*p);
                }
                for p in uv {
                    *p = chroma(*p);
                }
                return true;
            }
            if shape(1) == (w / 2, h, w / 2, size / 2) {
                scratch.resize(size, 0);
                let (cb, cr) = scratch.split_at_mut(size / 2);
                if raw.decode_into_planes(&mut [y, cb, cr]).is_err() {
                    return false;
                }
                for p in y {
                    *p = luma(*p);
                }
                for (plane, out) in [(cb, u), (cr, v)] {
                    for (rows, row) in plane.chunks_exact(w).zip(out.chunks_exact_mut(w / 2)) {
                        let (a, b) = rows.split_at(w / 2);
                        for ((&top, &bottom), dest) in a.iter().zip(b).zip(row) {
                            *dest = chroma((u16::from(top) + u16::from(bottom)).div_ceil(2) as u8);
                        }
                    }
                }
                return true;
            }
        }
    }
    scratch.resize(size * 3, 0);
    if decoder.decode_into(scratch).is_err() {
        return false;
    }
    for (pixel, dest) in scratch.as_chunks::<3>().0.iter().zip(y) {
        *dest = luma(pixel[0]);
    }
    for ((rows, cb), cr) in scratch
        .chunks_exact(w * 6)
        .zip(u.chunks_exact_mut(w / 2))
        .zip(v.chunks_exact_mut(w / 2))
    {
        let (top, bottom) = rows.split_at(w * 3);
        for (((a, b), du), dv) in top
            .as_chunks::<6>()
            .0
            .iter()
            .zip(bottom.as_chunks::<6>().0)
            .zip(cb)
            .zip(cr)
        {
            let average = |i: usize| {
                chroma(
                    ((u16::from(a[i])
                        + u16::from(a[i + 3])
                        + u16::from(b[i])
                        + u16::from(b[i + 3])
                        + 2)
                        / 4) as u8,
                )
            };
            *du = average(1);
            *dv = average(2);
        }
    }
    true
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
    #[ignore = "Compare steady-state RGB and planar input using local FFmpeg with libx264"]
    fn benchmark_planar_input() {
        use jpeg_encoder::{Encoder as Jpeg, SamplingFactor::*};
        for sampling in [F_2_2, F_2_1] {
            let mut jpeg = Vec::new();
            let mut enc = Jpeg::new(&mut jpeg, 80);
            enc.set_sampling_factor(sampling);
            let pixels: Vec<_> = (0..240)
                .flat_map(|y| (0..320).flat_map(move |x| [x as u8, y as u8, (x ^ y) as u8]))
                .collect();
            enc.encode(&pixels, 320, 240, jpeg_encoder::ColorType::Rgb)
                .unwrap();
            for fmt in ["rgb24", "yuv420p"] {
                let mut child = input_command("libx264", fmt, profile(0)).spawn().unwrap();
                let mut input = child.stdin.take().unwrap();
                let mut sizes = BufReader::new(child.stderr.take().unwrap());
                let mut stream = child.stdout.take().unwrap();
                let mut line = String::new();
                let mut output = Output::default();
                let mut scratch = Vec::new();
                let mut bytes = vec![
                    0;
                    if fmt == "rgb24" {
                        320 * 240 * 3
                    } else {
                        320 * 240 * 3 / 2
                    }
                ];
                let mut times = Vec::with_capacity(200);
                for i in 0..220 {
                    let start = Instant::now();
                    if fmt == "rgb24" {
                        let opts = DecoderOptions::default()
                            .set_max_width(320)
                            .set_max_height(240)
                            .set_strict_mode(true)
                            .jpeg_set_max_scans(1)
                            .jpeg_set_out_colorspace(ColorSpace::RGB);
                        let mut dec = JpegDecoder::new_with_options(ZCursor::new(&jpeg), opts);
                        dec.decode_into(&mut bytes).unwrap();
                    } else {
                        assert!(decode(&jpeg, &mut bytes, &mut scratch, profile(0)));
                    }
                    input.write_all(&bytes).unwrap();
                    let size = packet_length(&mut sizes, &mut line).unwrap();
                    output.packet(&mut stream, size).unwrap();
                    if i >= 20 {
                        times.push(start.elapsed().as_micros());
                    }
                }
                drop(input);
                assert!(child.wait().unwrap().success());
                times.sort_unstable();
                eprintln!(
                    "{sampling:?} {fmt} {} bytes, 200 samples, p50 {} us, p95 {} us",
                    bytes.len(),
                    times[99],
                    times[189]
                );
            }
        }
    }

    #[test]
    fn planar_color_and_range_across_chroma_layouts_and_sizes() {
        use jpeg_encoder::{Encoder as Jpeg, SamplingFactor::*};
        for sampling in [F_2_2, F_2_1, F_1_1] {
            let mut jpeg = Vec::new();
            let mut enc = Jpeg::new(&mut jpeg, 95);
            enc.set_sampling_factor(sampling);
            enc.encode(
                &[255, 0, 0].repeat(320 * 240),
                320,
                240,
                jpeg_encoder::ColorType::Rgb,
            )
            .unwrap();
            for level in 0..=2 {
                let p = profile(level);
                let size = p.dims.0 * p.dims.1;
                let mut video = vec![0; size * 3 / 2];
                let mut scratch = Vec::new();
                assert!(decode(&jpeg, &mut video, &mut scratch, p));
                let (y, uv) = video.split_at(size);
                let (u, v) = uv.split_at(size / 4);
                for (plane, expected) in [(y, 81), (u, 90), (v, 240)] {
                    assert!(
                        plane.iter().all(|&x| x.abs_diff(expected) < 5),
                        "{sampling:?} level {level} expected {expected}, got {}",
                        plane[0]
                    );
                }
                if sampling == F_2_2 && level == 0 {
                    assert!(scratch.is_empty());
                }
            }
        }
    }

    #[test]
    fn adaptive_profiles_bound_bitrate_and_decode_at_target_size() {
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 80)
            .encode(
                &vec![180; 320 * 240 * 3],
                320,
                240,
                jpeg_encoder::ColorType::Rgb,
            )
            .unwrap();
        for (level, dims, rate) in [
            (0, (320, 240), "400k"),
            (1, (240, 180), "240k"),
            (2, (160, 120), "120k"),
        ] {
            let p = profile(level);
            assert_eq!(p.dims, dims);
            let mut video = vec![0; dims.0 * dims.1 * 3 / 2];
            assert!(decode(&jpeg, &mut video, &mut Vec::new(), p));
            let (y, uv) = video.split_at(dims.0 * dims.1);
            assert!(y.iter().all(|&v| v.abs_diff(171) < 4));
            assert!(uv.iter().all(|&v| v.abs_diff(128) < 4));
            for backend in ["h264_vaapi", "h264_v4l2m2m", "h264_nvenc"] {
                for direct in [false, true] {
                    let cmd = command(backend, direct, p);
                    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
                    assert!(args.windows(2).any(|a| a == ["-b:v", rate]));
                    assert!(args
                        .windows(2)
                        .any(|a| a == ["-video_size", if direct { "320x240" } else { p.size }]));
                    assert_eq!(
                        args.iter().any(|s| s.starts_with("scale=")),
                        direct && level != 0
                    );
                    assert_eq!(
                        args.iter().any(|s| s.contains("hwupload")),
                        backend == "h264_vaapi"
                    );
                }
            }
        }
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    #[ignore = "Requires FFmpeg with libx264. No hardware is used."]
    async fn adaptive_encoder_outputs_an_independent_idr_at_each_profile() {
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 80)
            .encode(
                &vec![130; 320 * 240 * 3],
                320,
                240,
                jpeg_encoder::ColorType::Rgb,
            )
            .unwrap();
        for direct in [false, true] {
            for level in 0..=2 {
                let mut worker =
                    Encoder::start("libx264", direct.then_some("front_left"), level).unwrap();
                let bytes = if direct {
                    vec![128; yuyv::SIZE]
                } else {
                    jpeg.clone()
                };
                let image = Image {
                    name: "front_left",
                    bytes: bytes.len(),
                    captured_ms: 1000,
                    preview: true,
                    previous_ms: None,
                    repeat_ms: None,
                    payload: bytes.into(),
                };
                assert!(worker.submit(image, true).is_ok());
                let result = worker.next().await.expect("no IDR on first capture");
                assert_eq!(result.previous_ms, Some(0));
                let mut probe = Command::new("ffprobe")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "h264",
                        "-show_entries",
                        "stream=width,height",
                        "-of",
                        "csv=p=0:s=x",
                        "pipe:0",
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                probe
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(&result.payload)
                    .unwrap();
                let out = probe.wait_with_output().unwrap();
                assert!(out.status.success());
                assert_eq!(
                    String::from_utf8(out.stdout).unwrap().trim(),
                    profile(level).size
                );
            }
        }
    }

    #[cfg(all(
        debug_assertions,
        not(all(target_os = "linux", target_pointer_width = "64"))
    ))]
    #[tokio::test]
    #[ignore = "Uses FFmpeg and a simulated read-only lease without opening hardware"]
    async fn leased_capture_feeds_video_and_snapshot_then_releases_storage() {
        let pixels = Arc::new([76, 85, 76, 255].repeat(yuyv::SIZE / 4));
        let mut worker = Encoder::start("libx264", Some("front_left"), 0).unwrap();
        for video in [true, false] {
            let image = Image {
                name: "front_left",
                bytes: 0,
                captured_ms: if video { 1000 } else { 1100 },
                preview: false,
                previous_ms: None,
                repeat_ms: None,
                payload: Arc::default(),
            };
            assert!(worker
                .submit_source(image, video, Some(Lease::synthetic(pixels.clone())))
                .is_ok());
            let result = worker.next().await.unwrap();
            assert_eq!(Arc::strong_count(&pixels), 1);
            assert_eq!(result.preview, video);
            if video {
                assert_eq!(result.previous_ms, Some(0));
                assert_eq!(access_unit(&result.payload), Some(true));
            } else {
                assert_eq!(result.previous_ms, None);
                let mut decoder = JpegDecoder::new(ZCursor::new(result.payload.as_slice()));
                let rgb = decoder.decode().unwrap();
                assert_eq!(decoder.dimensions(), Some((320, 240)));
                assert!(rgb[0] > 240 && rgb[1] < 12 && rgb[2] < 12);
            }
        }
    }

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
