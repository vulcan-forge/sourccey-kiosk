//! One opt-in hardware encoder per native connection. No driver or control
//! handles leave the host. Inputs are bounded JPEGs or packed YUYV.
//! No shell, caller-selected executable, file input or network output.
use super::Image;
use crate::drivers::cameras::yuyv;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{sync_channel, SyncSender},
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
                while let Ok((mut image, video)) = jobs.recv() {
                    let pixels = if direct.is_some() {
                        if direct != Some(image.name) || image.payload.len() != yuyv::SIZE {
                            break;
                        }
                        if !video {
                            let Some(snapshot) = yuyv::snapshot(&image.payload) else {
                                break;
                            };
                            image.bytes = snapshot.len();
                            image.payload = snapshot.into();
                            image.preview = false;
                            if results.blocking_send(image).is_err() {
                                break;
                            }
                            continue;
                        }
                        image.payload.as_slice()
                    } else {
                        if !video || !decode(&image.payload, &mut rgb) {
                            break;
                        }
                        rgb.as_slice()
                    };
                    if input.write_all(pixels).is_err() {
                        break;
                    }
                    let Some(length) = packet_length(&mut sizes, &mut line) else {
                        break;
                    };
                    let mut coded = vec![0; length];
                    if bytes.read_exact(&mut coded).is_err() {
                        break;
                    }
                    let Some(key) = access_unit(&coded) else {
                        break;
                    };
                    if (!key && previous == 0) || image.captured_ms <= previous {
                        break;
                    }
                    image.previous_ms = Some(if key { 0 } else { previous });
                    previous = image.captured_ms;
                    image.preview = true;
                    image.bytes = length;
                    image.payload = coded.into();
                    if results.blocking_send(image).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(encoder)
    }

    pub fn submit(&mut self, image: &Image, video: bool) -> bool {
        // A host publication can include the same capture multiple times.
        // Do not let a repeated sample disrupt the decoder reference chain.
        if image.captured_ms <= self.last_submit
            || self.deadline.is_some()
            || self.input.try_send((image.clone(), video)).is_err()
        {
            return false;
        }
        self.last_submit = image.captured_ms;
        let now = Instant::now();
        self.direct_until = self.direct.map(|_| now + Duration::from_secs(2));
        self.deadline = Some(now + Duration::from_millis(300));
        true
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
