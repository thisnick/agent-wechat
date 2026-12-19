//! Low-latency FFmpeg video codec probing and transcoding bridge for call media.
//!
//! Pass-through tracks whose client codec matches WeChat's active wire codec do
//! not spawn FFmpeg. Transcoders run only when the local client and remote wire
//! codec differ (for example H.264 or JPEG bridged to WeChat H.265/HEVC).

use crate::avi_frames::{AviFrame, AviFrameReader};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        mpsc::{self, Receiver},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
};
use wechat_protocol::calls::video_packet::{split_annexb_nalus, VideoRotation, VideoWireCodec};

/// Video codec exchanged on a call media track or WeChat wire stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    /// Standard Annex-B H.265 / HEVC.
    H265,
    /// Standard Annex-B H.264 / AVC.
    H264,
    /// Standalone JPEG still frames.
    Jpeg,
}

impl VideoCodec {
    /// Convert a standard codec to its WeChat wire codec enum, if directly representable.
    pub const fn to_wire(self) -> Option<VideoWireCodec> {
        match self {
            Self::H265 => Some(VideoWireCodec::H265),
            Self::H264 => Some(VideoWireCodec::H264),
            Self::Jpeg => None,
        }
    }

    /// Convert a WeChat wire codec byte to a standard [`VideoCodec`], if supported.
    pub const fn from_wire(wire: VideoWireCodec) -> Option<Self> {
        match wire {
            VideoWireCodec::H265 => Some(Self::H265),
            VideoWireCodec::H264 => Some(Self::H264),
            _ => None,
        }
    }
}

/// Probed local FFmpeg video codec availability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoCodecCapabilities {
    /// Path to the discovered `ffmpeg` executable, if present.
    pub ffmpeg_path: Option<PathBuf>,
    /// Whether H.265/HEVC software encoding (`libx265`) is available.
    pub h265_encode: bool,
    /// Whether H.265/HEVC decoding (`hevc`) is available.
    pub h265_decode: bool,
    /// Whether H.264/AVC software encoding (`libx264`) is available.
    pub h264_encode: bool,
    /// Whether H.264/AVC decoding (`h264`) is available.
    pub h264_decode: bool,
    /// Whether MJPEG encoding (`mjpeg`) is available.
    pub jpeg_encode: bool,
    /// Whether MJPEG decoding (`mjpeg`) is available.
    pub jpeg_decode: bool,
}

impl VideoCodecCapabilities {
    /// Return whether the local FFmpeg installation can transcode `from -> to`.
    pub fn can_transcode(&self, from: VideoCodec, to: VideoCodec) -> bool {
        if from == to {
            return true;
        }
        self.can_reencode(from, to)
    }

    fn can_reencode(&self, from: VideoCodec, to: VideoCodec) -> bool {
        let dec = match from {
            VideoCodec::H265 => self.h265_decode,
            VideoCodec::H264 => self.h264_decode,
            VideoCodec::Jpeg => self.jpeg_decode,
        };
        let enc = match to {
            VideoCodec::H265 => self.h265_encode,
            VideoCodec::H264 => self.h264_encode,
            VideoCodec::Jpeg => self.jpeg_encode,
        };
        self.ffmpeg_path.is_some() && dec && enc
    }

    /// Return the codecs this daemon can emit to a receive client given an active wire codec.
    pub fn supported_receive_codecs(&self) -> Vec<VideoCodec> {
        let mut out = vec![VideoCodec::H265, VideoCodec::H264];
        if self.ffmpeg_path.is_some() && self.jpeg_encode {
            out.push(VideoCodec::Jpeg);
        }
        out
    }

    /// Return the codecs this daemon can accept from a sending client.
    pub fn supported_send_codecs(&self) -> Vec<VideoCodec> {
        let mut out = vec![VideoCodec::H265, VideoCodec::H264];
        if self.ffmpeg_path.is_some() && self.jpeg_decode && self.h265_encode {
            out.push(VideoCodec::Jpeg);
        }
        out
    }
}

/// Locate the `ffmpeg` binary via `WX_FFMPEG_BIN` or `PATH`.
pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("WX_FFMPEG_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let bin_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(not(windows))]
    for fallback in [
        "/usr/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/opt/homebrew/bin/ffmpeg",
    ] {
        let path = PathBuf::from(fallback);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Probe and cache local FFmpeg encoder/decoder capabilities.
pub fn probe_video_capabilities() -> VideoCodecCapabilities {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::sync::Mutex;

    static CACHED: OnceLock<Mutex<BTreeMap<Option<OsString>, VideoCodecCapabilities>>> =
        OnceLock::new();
    let key = std::env::var_os("WX_FFMPEG_BIN");
    let cache = CACHED.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(caps) = guard.get(&key) {
            return caps.clone();
        }
    }
    let probed = probe_uncached();
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 8 {
            guard.clear();
        }
        guard.insert(key, probed.clone());
    }
    probed
}

fn probe_uncached() -> VideoCodecCapabilities {
    let Some(ffmpeg) = find_ffmpeg() else {
        return VideoCodecCapabilities::default();
    };
    let encoders = run_list(&ffmpeg, "-encoders");
    let decoders = run_list(&ffmpeg, "-decoders");
    VideoCodecCapabilities {
        ffmpeg_path: Some(ffmpeg),
        h265_encode: has_codec(&encoders, "libx265"),
        h265_decode: has_codec(&decoders, "hevc"),
        h264_encode: has_codec(&encoders, "libx264"),
        h264_decode: has_codec(&decoders, "h264"),
        jpeg_encode: has_codec(&encoders, "mjpeg"),
        jpeg_decode: has_codec(&decoders, "mjpeg"),
    }
}

fn run_list(ffmpeg: &Path, flag: &str) -> String {
    Command::new(ffmpeg)
        .args(["-hide_banner", flag])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

fn has_codec(listing: &str, name: &str) -> bool {
    listing.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _flags = parts.next();
        parts.next() == Some(name)
    })
}

/// Configuration for a streaming [`VideoTranscoder`] worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscodeConfig {
    /// Input codec written to the transcoder.
    pub from: VideoCodec,
    /// Output codec read from the transcoder.
    pub to: VideoCodec,
    /// Target output maximum width in pixels (`64..=1920`).
    pub width: u16,
    /// Target output maximum height in pixels (`64..=1080`).
    pub height: u16,
    /// Target frame rate (`1..=60`).
    pub fps: u8,
    /// Target bitrate in kbps (`64..=8000`) for H.264/H.265 outputs.
    pub bitrate_kbps: u32,
    /// Clockwise display rotation applied before scaling.
    pub rotation: VideoRotation,
}

/// One complete encoded frame produced by a [`VideoTranscoder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedVideoFrame {
    /// Codec of `bytes`.
    pub codec: VideoCodec,
    /// True for keyframes (IDR slices or standalone JPEG frames).
    pub is_keyframe: bool,
    /// True when inline parameter sets (VPS/SPS/PPS) precede the frame.
    pub has_codec_config: bool,
    /// Raw Annex-B access unit or JPEG bytes.
    pub bytes: Vec<u8>,
}

const MAX_TRANSCODE_INPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TRANSCODE_BUFFER_BYTES: usize = 4 * 1024 * 1024;
/// Annex-B Access Unit Delimiter NALUs appended after each raw H.265/H.264
/// access unit so FFmpeg's raw elementary-stream parser flushes the picture immediately instead of holding
/// an extra frame until the next start code arrives.
const HEVC_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x46, 0x01, 0x50];
const H264_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];

/// Latest-frame drop-oldest output slot for standalone JPEG transcoding so a
/// momentarily slow reader always receives the freshest frame without building
/// a multi-frame FIFO backlog.
struct LatestJpegSlot {
    state: Mutex<(Option<EncodedVideoFrame>, bool)>,
    ready: Condvar,
}

impl LatestJpegSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new((None, false)),
            ready: Condvar::new(),
        }
    }

    fn publish(&self, frame: EncodedVideoFrame) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.1 {
                return;
            }
            guard.0 = Some(frame);
        }
        self.ready.notify_one();
    }

    fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.1 = true;
        }
        self.ready.notify_all();
    }

    fn try_recv(&self) -> Option<EncodedVideoFrame> {
        self.state.lock().ok().and_then(|mut guard| guard.0.take())
    }

    fn recv(&self) -> Option<EncodedVideoFrame> {
        let mut guard = self.state.lock().ok()?;
        loop {
            if let Some(frame) = guard.0.take() {
                return Some(frame);
            }
            if guard.1 {
                return None;
            }
            guard = self.ready.wait(guard).ok()?;
        }
    }
}

enum TranscodeOutputRx {
    Fifo(Receiver<EncodedVideoFrame>),
    LatestJpeg(Arc<LatestJpegSlot>),
}

enum TranscodeOutputTx {
    Fifo(mpsc::SyncSender<EncodedVideoFrame>),
    LatestJpeg(Arc<LatestJpegSlot>),
}

/// Streaming low-latency FFmpeg subprocess transcoder.
///
/// Output delivery is codec-aware: inter-frame `H265`/`H264` outputs use a
/// bounded FIFO queue to keep reference frames intact, while standalone `Jpeg`
/// outputs use a latest-frame slot (dropping unread older JPEGs) so live
/// display paths do not build a stale backlog.
///
/// Dropping this handle cleanly closes stdin, terminates the child process and
/// joins the reader thread.
pub struct VideoTranscoder {
    ffmpeg: PathBuf,
    config: TranscodeConfig,
    edge_limits: bool,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    rx: Option<TranscodeOutputRx>,
    reader: Option<JoinHandle<()>>,
}

impl VideoTranscoder {
    /// Start a streaming transcoder for `config`.
    pub fn start(config: TranscodeConfig) -> Result<Self> {
        Self::start_inner(config, false)
    }

    /// Fit the rotated picture within the long and short edges of the configured
    /// rectangle, swapping the limits when the output orientation changes.
    ///
    /// Unlike [`Self::start`], this also accepts same-codec `Deg0` configurations
    /// so oversized receive streams can be downscaled without changing codec or
    /// rotation.
    pub fn start_with_edge_limits(config: TranscodeConfig) -> Result<Self> {
        Self::start_inner(config, true)
    }

    fn start_inner(config: TranscodeConfig, edge_limits: bool) -> Result<Self> {
        ensure!(
            edge_limits || config.from != config.to || config.rotation != VideoRotation::Deg0,
            "Pass-through codecs without rotation must not spawn a transcoder"
        );
        ensure!(
            (64..=1920).contains(&config.width)
                && (64..=1080).contains(&config.height)
                && (1..=60).contains(&config.fps)
                && (64..=8000).contains(&config.bitrate_kbps),
            "Invalid video transcode configuration"
        );
        let caps = probe_video_capabilities();
        ensure!(
            caps.can_reencode(config.from, config.to),
            "Required FFmpeg video codec unavailable"
        );
        let ffmpeg = caps
            .ffmpeg_path
            .context("FFmpeg binary unavailable for video transcoding")?;
        let (child, stdin, rx, reader) = spawn_worker(&ffmpeg, config, edge_limits)?;
        Ok(Self {
            ffmpeg,
            config,
            edge_limits,
            child: Some(child),
            stdin: Some(stdin),
            rx: Some(rx),
            reader: Some(reader),
        })
    }

    /// Push one complete input frame (Annex-B access unit or JPEG) into the transcoder.
    pub fn push(&mut self, input: &[u8]) -> Result<()> {
        ensure!(
            !input.is_empty() && input.len() <= MAX_TRANSCODE_INPUT_BYTES,
            "Invalid video transcode input size"
        );
        if self
            .child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_)) | Err(_)))
            || self
                .reader
                .as_ref()
                .is_some_and(|reader| reader.is_finished())
        {
            bail!("Video transcoder worker exited");
        }
        let stdin = self
            .stdin
            .as_mut()
            .context("Video transcoder input closed")?;
        match self.config.from {
            VideoCodec::H265 => {
                stdin.write_all(input)?;
                stdin.write_all(HEVC_AUD_NALU)?;
            }
            VideoCodec::H264 => {
                stdin.write_all(input)?;
                stdin.write_all(H264_AUD_NALU)?;
            }
            VideoCodec::Jpeg => {
                // The `mjpeg` demuxer finds the end of an image at the start of the next one.
                // `mpjpeg` takes the length up front and passes each image on at once.
                write!(
                    stdin,
                    "--frame\r\nContent-type: image/jpeg\r\nContent-length: {}\r\n\r\n",
                    input.len()
                )?;
                stdin.write_all(input)?;
                stdin.write_all(b"\r\n")?;
            }
        }
        stdin.flush()?;
        Ok(())
    }

    /// Close stdin so FFmpeg flushes any buffered trailing output frames (used for batch/test teardown).
    pub fn finish_input(&mut self) {
        self.stdin.take();
    }

    /// Non-blocking poll for the next completed output frame (latest unread frame for `VideoCodec::Jpeg`, FIFO for `H265`/`H264`).
    pub fn try_recv(&mut self) -> Option<EncodedVideoFrame> {
        match self.rx.as_ref()? {
            TranscodeOutputRx::Fifo(rx) => rx.try_recv().ok(),
            TranscodeOutputRx::LatestJpeg(slot) => slot.try_recv(),
        }
    }

    /// Blocking receive for the next completed output frame until the stream closes (latest unread frame for `VideoCodec::Jpeg`, FIFO for `H265`/`H264`).
    pub fn recv(&mut self) -> Option<EncodedVideoFrame> {
        match self.rx.as_ref()? {
            TranscodeOutputRx::Fifo(rx) => rx.recv().ok(),
            TranscodeOutputRx::LatestJpeg(slot) => slot.recv(),
        }
    }

    /// Restart the underlying encoder so the very next pushed frame emits a fresh keyframe
    /// with inline parameter sets (`VPS`/`SPS`/`PPS` + `IDR`).
    pub fn request_keyframe(&mut self) -> Result<()> {
        self.shutdown_worker();
        let (child, stdin, rx, reader) = spawn_worker(&self.ffmpeg, self.config, self.edge_limits)?;
        self.child = Some(child);
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        self.reader = Some(reader);
        Ok(())
    }

    fn shutdown_worker(&mut self) {
        self.stdin.take();
        // Drop or close the output receiver before joining the stdout reader thread so a
        // full channel can never deadlock shutdown.
        if let Some(TranscodeOutputRx::LatestJpeg(slot)) = self.rx.take() {
            slot.close();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VideoTranscoder {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

#[expect(clippy::too_many_lines)]
fn spawn_worker(
    ffmpeg: &Path,
    config: TranscodeConfig,
    edge_limits: bool,
) -> Result<(Child, ChildStdin, TranscodeOutputRx, JoinHandle<()>)> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "pipe",
        "-filter_threads",
        "1",
        "-fflags",
        "+genpts",
        "-flags",
        "low_delay",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
    ]);
    match config.from {
        VideoCodec::H265 => {
            cmd.args([
                "-format_whitelist",
                "hevc",
                "-threads",
                "1",
                "-f",
                "hevc",
                "-i",
                "pipe:0",
            ]);
        }
        VideoCodec::H264 => {
            cmd.args([
                "-format_whitelist",
                "h264",
                "-threads",
                "1",
                "-f",
                "h264",
                "-i",
                "pipe:0",
            ]);
        }
        VideoCodec::Jpeg => {
            cmd.args([
                "-format_whitelist",
                "mpjpeg",
                "-f",
                "mpjpeg",
                "-i",
                "pipe:0",
            ]);
        }
    }

    let rotate_prefix = match config.rotation {
        VideoRotation::Deg0 => "",
        VideoRotation::Deg90 => "transpose=1,",
        VideoRotation::Deg180 => "hflip,vflip,",
        VideoRotation::Deg270 => "transpose=2,",
    };
    let (width, height) = if edge_limits {
        let long = config.width.max(config.height);
        let short = config.width.min(config.height);
        (
            format!("if(gte(iw,ih),{long},{short})"),
            format!("if(gte(iw,ih),{short},{long})"),
        )
    } else {
        (config.width.to_string(), config.height.to_string())
    };
    // MJPEG needs a full-range conversion for FFmpeg 7.1/8.0 strict compliance.
    let range = if config.to == VideoCodec::Jpeg {
        ":out_range=full"
    } else {
        ""
    };
    let scale = format!(
        "{rotate_prefix}scale=w='min(iw,{width})':h='min(ih,{height})':force_original_aspect_ratio=decrease{range},scale=trunc(iw/2)*2:trunc(ih/2)*2{range}"
    );
    let scale = if config.from == VideoCodec::Jpeg {
        // `mpjpeg` input is stamped at 25 fps; give every image its own frame slot. `setpts=N`
        // would start again whenever the image size changes.
        cmd.args(["-r", &config.fps.to_string()]);
        format!("setpts=PTS*25/{},{scale}", config.fps)
    } else {
        scale
    };
    cmd.args(["-vf", &scale, "-an", "-sn", "-dn"]);

    let gop = u32::from(config.fps).max(1);
    let bitrate = format!("{}k", config.bitrate_kbps);
    let maxrate = format!("{}k", config.bitrate_kbps.saturating_mul(3) / 2);
    let bufsize = format!("{}k", config.bitrate_kbps);
    match config.to {
        VideoCodec::H265 => {
            let x265_params = format!(
                "repeat-headers=1:bframes=0:frame-threads=1:keyint={gop}:min-keyint=1:scenecut=0:rc-lookahead=0:log-level=error"
            );
            cmd.args([
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &bitrate,
                "-maxrate",
                &maxrate,
                "-bufsize",
                &bufsize,
                "-x265-params",
                &x265_params,
                "-flush_packets",
                "1",
                "-f",
                "avi",
                "pipe:1",
            ]);
        }
        VideoCodec::H264 => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-g",
                &gop.to_string(),
                "-keyint_min",
                "1",
                "-sc_threshold",
                "0",
                "-bf",
                "0",
                "-b:v",
                &bitrate,
                "-maxrate",
                &maxrate,
                "-bufsize",
                &bufsize,
                "-x264-params",
                "repeat-headers=1:threads=1",
                "-flush_packets",
                "1",
                "-f",
                "avi",
                "pipe:1",
            ]);
        }
        VideoCodec::Jpeg => {
            cmd.args([
                "-strict",
                "unofficial",
                "-c:v",
                "mjpeg",
                // With a fixed quality the encoder otherwise uses frame threads, which hold
                // a frame back.
                "-threads",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-color_range",
                "pc",
                "-q:v",
                "6",
                "-flush_packets",
                "1",
                "-f",
                "mjpeg",
                "pipe:1",
            ]);
        }
    }

    let stderr = if std::env::var("WX_CALL_VIDEO_TRACE").as_deref() == Ok("1") {
        Stdio::inherit()
    } else {
        Stdio::null()
    };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .context("Failed to spawn FFmpeg video transcoder")?;
    let stdin = child
        .stdin
        .take()
        .context("Missing FFmpeg transcoder stdin")?;
    let stdout = child
        .stdout
        .take()
        .context("Missing FFmpeg transcoder stdout")?;
    let out_codec = config.to;
    let (out_tx, out_rx) = if out_codec == VideoCodec::Jpeg {
        let slot = Arc::new(LatestJpegSlot::new());
        (
            TranscodeOutputTx::LatestJpeg(slot.clone()),
            TranscodeOutputRx::LatestJpeg(slot),
        )
    } else {
        let (tx, rx) = mpsc::sync_channel(16);
        (TranscodeOutputTx::Fifo(tx), TranscodeOutputRx::Fifo(rx))
    };
    let reader = match thread::Builder::new()
        .name("wechat-video-transcode".into())
        .spawn(move || read_output_stream(stdout, out_codec, out_tx))
    {
        Ok(reader) => reader,
        Err(error) => {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(error).context("Failed to spawn FFmpeg stdout reader");
        }
    };
    Ok((child, stdin, out_rx, reader))
}

fn read_output_stream(mut stdout: impl Read, codec: VideoCodec, tx: TranscodeOutputTx) {
    let mut buf = Vec::new();
    let mut frames = AviFrameReader::new(MAX_TRANSCODE_BUFFER_BYTES);
    let mut chunk = [0u8; 8192];

    loop {
        let n = match stdout.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        match codec {
            VideoCodec::Jpeg => {
                if buf.len().saturating_add(n) > MAX_TRANSCODE_BUFFER_BYTES {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Some(frame) = extract_jpeg_frame(&mut buf) {
                    let encoded = EncodedVideoFrame {
                        codec: VideoCodec::Jpeg,
                        is_keyframe: true,
                        has_codec_config: false,
                        bytes: frame,
                    };
                    match &tx {
                        TranscodeOutputTx::LatestJpeg(slot) => slot.publish(encoded),
                        TranscodeOutputTx::Fifo(fifo) => {
                            let _ = fifo.try_send(encoded);
                        }
                    }
                }
            }
            VideoCodec::H265 | VideoCodec::H264 => {
                frames.push(&chunk[..n]);
                loop {
                    match frames.next_frame() {
                        Ok(Some(AviFrame::Frame(bytes))) => {
                            if let TranscodeOutputTx::Fifo(fifo) = &tx {
                                let _ = fifo.try_send(encoded_frame(codec, bytes));
                            }
                        }
                        Ok(Some(AviFrame::TooLarge)) => {}
                        Ok(None) => break,
                        Err(_) => return,
                    }
                }
            }
        }
    }

    if let TranscodeOutputTx::LatestJpeg(slot) = &tx {
        slot.close();
    }
}

/// Describe one complete Annex-B frame.
fn encoded_frame(codec: VideoCodec, bytes: Vec<u8>) -> EncodedVideoFrame {
    let mut is_keyframe = false;
    let mut has_codec_config = false;
    for (start, _, sc_len) in split_annexb_nalus(&bytes) {
        let (is_param, is_idr) = classify_output_nalu(codec, bytes[start + sc_len]);
        has_codec_config |= is_param;
        is_keyframe |= is_idr;
    }
    EncodedVideoFrame {
        codec,
        is_keyframe,
        has_codec_config,
        bytes,
    }
}

fn extract_jpeg_frame(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    loop {
        let Some(start) = buf.windows(2).position(|w| w == [0xff, 0xd8]) else {
            if buf.len() > 1 {
                let keep = usize::from(*buf.last().unwrap_or(&0) == 0xff);
                let drop_len = buf.len() - keep;
                buf.drain(..drop_len);
            }
            return None;
        };
        if start > 0 {
            buf.drain(..start);
        }
        let mut pos = 2usize;
        let mut in_scan = false;
        let mut frame_end = None;
        let mut invalid = false;

        while pos < buf.len() {
            if !in_scan {
                if buf[pos] != 0xff {
                    invalid = true;
                    break;
                }
                while pos < buf.len() && buf[pos] == 0xff {
                    pos += 1;
                }
                if pos >= buf.len() {
                    break;
                }
                let marker = buf[pos];
                pos += 1;
                if marker == 0xd9 {
                    frame_end = Some(pos);
                    break;
                }
                if marker == 0x00 || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
                    continue;
                }
                if pos + 2 > buf.len() {
                    break;
                }
                let seg_len = usize::from(u16::from_be_bytes([buf[pos], buf[pos + 1]]));
                if seg_len < 2 {
                    invalid = true;
                    break;
                }
                if pos + seg_len > buf.len() {
                    break;
                }
                pos += seg_len;
                if marker == 0xda {
                    in_scan = true;
                }
            } else {
                let Some(rel) = buf[pos..].iter().position(|&b| b == 0xff) else {
                    break;
                };
                pos += rel;
                while pos < buf.len() && buf[pos] == 0xff {
                    pos += 1;
                }
                if pos >= buf.len() {
                    break;
                }
                let marker = buf[pos];
                pos += 1;
                if marker == 0x00 || (0xd0..=0xd7).contains(&marker) {
                    continue;
                }
                if marker == 0xd9 {
                    frame_end = Some(pos);
                    break;
                }
                in_scan = false;
                if marker != 0x01 && marker != 0xd8 {
                    if pos + 2 > buf.len() {
                        break;
                    }
                    let seg_len = usize::from(u16::from_be_bytes([buf[pos], buf[pos + 1]]));
                    if seg_len < 2 {
                        invalid = true;
                        break;
                    }
                    if pos + seg_len > buf.len() {
                        break;
                    }
                    pos += seg_len;
                    if marker == 0xda {
                        in_scan = true;
                    }
                }
            }
        }

        if let Some(end) = frame_end {
            return Some(buf.drain(..end).collect());
        }
        if invalid {
            buf.drain(..2);
            continue;
        }
        if buf.len() > MAX_TRANSCODE_BUFFER_BYTES {
            buf.clear();
        }
        return None;
    }
}

fn classify_output_nalu(codec: VideoCodec, header_byte: u8) -> (bool, bool) {
    match codec {
        VideoCodec::H265 => {
            let nal_type = (header_byte >> 1) & 0x3f;
            (matches!(nal_type, 32..=34), matches!(nal_type, 16..=21))
        }
        VideoCodec::H264 => {
            let nal_type = header_byte & 0x1f;
            (matches!(nal_type, 7 | 8), nal_type == 5)
        }
        VideoCodec::Jpeg => (false, true),
    }
}

/// Choose the local client codec and mode (`passthrough = true` when matching
/// WeChat's active wire codec, otherwise transcoding to the client's first
/// supported codec).
pub fn negotiate_video_codec(
    wire: VideoCodec,
    client_codecs: &[VideoCodec],
    caps: &VideoCodecCapabilities,
    is_send: bool,
) -> Option<(VideoCodec, bool)> {
    if client_codecs.contains(&wire) {
        return Some((wire, true));
    }
    for &candidate in client_codecs {
        let supported = if is_send {
            caps.can_transcode(candidate, wire)
        } else {
            caps.can_transcode(wire, candidate)
        };
        if supported {
            return Some((candidate, false));
        }
    }
    None
}

/// Encode a synthetic solid/gradient JPEG image via `ffmpeg` (only for tests/diagnostics).
#[cfg(test)]
pub fn synthetic_test_jpeg(width: u16, height: u16, shift: u8) -> Result<Vec<u8>> {
    let ffmpeg = find_ffmpeg().context("Missing ffmpeg for synthetic JPEG")?;
    let mut rgb = Vec::with_capacity(usize::from(width) * usize::from(height) * 3);
    for y in 0..height {
        for x in 0..width {
            rgb.push((x.wrapping_add(u16::from(shift)) & 0xff) as u8);
            rgb.push((y & 0xff) as u8);
            rgb.push(shift.wrapping_mul(3));
        }
    }
    let mut child = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &format!("{width}x{height}"),
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "5",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&rgb)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() || out.stdout.len() < 4 {
        anyhow::bail!("Failed to generate synthetic JPEG");
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn negotiation_prefers_passthrough_before_transcoding() {
        let caps = VideoCodecCapabilities {
            ffmpeg_path: Some(PathBuf::from("/usr/bin/ffmpeg")),
            h265_encode: true,
            h265_decode: true,
            h264_encode: true,
            h264_decode: true,
            jpeg_encode: true,
            jpeg_decode: true,
        };
        assert_eq!(
            negotiate_video_codec(
                VideoCodec::H265,
                &[VideoCodec::H264, VideoCodec::H265, VideoCodec::Jpeg],
                &caps,
                false
            ),
            Some((VideoCodec::H265, true))
        );
        assert_eq!(
            negotiate_video_codec(
                VideoCodec::H265,
                &[VideoCodec::H264, VideoCodec::Jpeg],
                &caps,
                false
            ),
            Some((VideoCodec::H264, false))
        );
        assert_eq!(
            negotiate_video_codec(VideoCodec::H265, &[VideoCodec::Jpeg], &caps, true),
            Some((VideoCodec::Jpeg, false))
        );
    }

    #[test]
    fn hd_edge_limits_follow_rotated_h264_and_hevc_pictures() {
        let caps = probe_video_capabilities();
        for codec in [VideoCodec::H264, VideoCodec::H265] {
            if !caps.can_transcode(VideoCodec::Jpeg, codec)
                || !caps.can_transcode(codec, VideoCodec::Jpeg)
            {
                continue;
            }
            for (source, bounds, expected) in [
                ((1920, 1080), (1920, 1080), (1080, 1920)),
                ((1080, 1920), (1280, 720), (1280, 720)),
                ((1440, 1080), (1280, 720), (720, 960)),
                ((1920, 864), (1280, 720), (576, 1280)),
            ] {
                let config = TranscodeConfig {
                    from: VideoCodec::Jpeg,
                    to: codec,
                    width: bounds.0,
                    height: bounds.1,
                    fps: 15,
                    bitrate_kbps: 2400,
                    rotation: VideoRotation::Deg270,
                };
                let mut enc = VideoTranscoder::start_with_edge_limits(config).unwrap();
                enc.push(&synthetic_test_jpeg(source.0, source.1, 0).unwrap())
                    .unwrap();
                enc.finish_input();
                let frame = enc.recv().expect("encoded frame");
                let mut dec = VideoTranscoder::start_with_edge_limits(TranscodeConfig {
                    from: codec,
                    to: VideoCodec::Jpeg,
                    rotation: VideoRotation::Deg0,
                    width: 1920,
                    height: 1080,
                    ..config
                })
                .unwrap();
                dec.push(&frame.bytes).unwrap();
                dec.finish_input();
                let jpg = dec.recv().expect("decoded frame");
                assert_eq!(
                    jpeg_dimensions(&jpg.bytes),
                    Some(expected),
                    "{codec:?} {source:?}"
                );
            }
        }
    }

    #[test]
    fn ffmpeg_jpeg_to_hevc_to_jpeg_roundtrip_when_ffmpeg_available() {
        let caps = probe_video_capabilities();
        if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H265)
            || !caps.can_transcode(VideoCodec::H265, VideoCodec::Jpeg)
        {
            return;
        }
        let mut enc = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::Jpeg,
            to: VideoCodec::H265,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .unwrap();
        for i in 0..4u8 {
            let jpg = synthetic_test_jpeg(320, 240, i * 25).unwrap();
            enc.push(&jpg).unwrap();
        }
        enc.finish_input();
        let mut hevc_frames = Vec::new();
        while let Some(frame) = enc.recv() {
            hevc_frames.push(frame);
        }
        assert!(!hevc_frames.is_empty(), "expected encoded HEVC frames");
        assert!(hevc_frames[0].is_keyframe);
        assert!(hevc_frames[0].has_codec_config);

        let mut dec = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H265,
            to: VideoCodec::Jpeg,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .unwrap();
        for frame in &hevc_frames {
            dec.push(&frame.bytes).unwrap();
        }
        dec.finish_input();
        let decoded = dec.recv().expect("expected decoded JPEG frame");
        assert_eq!(&decoded.bytes[..2], &[0xff, 0xd8]);
        assert_eq!(&decoded.bytes[decoded.bytes.len() - 2..], &[0xff, 0xd9]);

        // Verify 90° clockwise rotation flips a landscape 320x240 stream to portrait (180x240 inside 320x240 bounds).
        let mut rotated = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H265,
            to: VideoCodec::Jpeg,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg90,
        })
        .unwrap();
        for frame in &hevc_frames {
            rotated.push(&frame.bytes).unwrap();
        }
        rotated.finish_input();
        let rotated_jpg = rotated.recv().expect("expected rotated JPEG frame");
        let (rot_w, rot_h) = jpeg_dimensions(&rotated_jpg.bytes).expect("JPEG SOF dimensions");
        assert!(
            rot_h > rot_w,
            "expected portrait dimensions after 90° CW rotation, got {rot_w}x{rot_h}"
        );

        // Same-codec rotation (Deg270) is allowed and rotates landscape HEVC into portrait HEVC,
        // while same-codec Deg0 remains rejected.
        assert!(VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H265,
            to: VideoCodec::H265,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .is_err());

        let mut rot_hevc = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H265,
            to: VideoCodec::H265,
            width: 320,
            height: 320,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg270,
        })
        .unwrap();
        for frame in &hevc_frames {
            rot_hevc.push(&frame.bytes).unwrap();
        }
        rot_hevc.finish_input();
        let mut rot_frames = Vec::new();
        while let Some(frame) = rot_hevc.recv() {
            rot_frames.push(frame);
        }
        assert!(
            !rot_frames.is_empty(),
            "expected rotated HEVC output frames"
        );
        let mut check_dec = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H265,
            to: VideoCodec::Jpeg,
            width: 320,
            height: 320,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .unwrap();
        for frame in &rot_frames {
            check_dec.push(&frame.bytes).unwrap();
        }
        check_dec.finish_input();
        let check_jpg = check_dec.recv().expect("expected decoded rotated JPEG");
        let (ccw_w, ccw_h) = jpeg_dimensions(&check_jpg.bytes).expect("JPEG SOF dimensions");
        assert_eq!(
            (ccw_w, ccw_h),
            (240, 320),
            "expected 320x240 landscape rotated 90° CCW to 240x320"
        );
    }

    #[test]
    fn edge_limits_downscales_same_codec_deg0_for_h264_and_hevc() {
        let caps = probe_video_capabilities();
        for codec in [VideoCodec::H264, VideoCodec::H265] {
            if !caps.can_reencode(VideoCodec::Jpeg, codec)
                || !caps.can_reencode(codec, codec)
                || !caps.can_reencode(codec, VideoCodec::Jpeg)
            {
                continue;
            }
            let mut src_enc = VideoTranscoder::start_with_edge_limits(TranscodeConfig {
                from: VideoCodec::Jpeg,
                to: codec,
                width: 1280,
                height: 720,
                fps: 15,
                bitrate_kbps: 1500,
                rotation: VideoRotation::Deg270,
            })
            .unwrap();
            src_enc
                .push(&synthetic_test_jpeg(1280, 720, 0).unwrap())
                .unwrap();
            src_enc.finish_input();
            let hd_portrait = src_enc.recv().expect("encoded HD portrait frame");

            let mut down = VideoTranscoder::start_with_edge_limits(TranscodeConfig {
                from: codec,
                to: codec,
                width: 640,
                height: 480,
                fps: 15,
                bitrate_kbps: 500,
                rotation: VideoRotation::Deg0,
            })
            .unwrap();
            down.push(&hd_portrait.bytes).unwrap();
            down.finish_input();
            let sd_portrait = down.recv().expect("downscaled frame");

            let mut dec = VideoTranscoder::start_with_edge_limits(TranscodeConfig {
                from: codec,
                to: VideoCodec::Jpeg,
                width: 1920,
                height: 1080,
                fps: 15,
                bitrate_kbps: 500,
                rotation: VideoRotation::Deg0,
            })
            .unwrap();
            dec.push(&sd_portrait.bytes).unwrap();
            dec.finish_input();
            let jpg = dec.recv().expect("decoded downscaled frame");
            assert_eq!(jpeg_dimensions(&jpg.bytes), Some((360, 640)), "{codec:?}");
        }
    }

    /// Push each frame only after the one before it came out, so a frame held until the next
    /// one arrives fails here.
    fn push_one_by_one(
        from: VideoCodec,
        to: VideoCodec,
        rotation: VideoRotation,
        inputs: &[Vec<u8>],
    ) -> Vec<Vec<u8>> {
        let mut transcoder = VideoTranscoder::start(TranscodeConfig {
            from,
            to,
            width: 320,
            height: 320,
            fps: 15,
            bitrate_kbps: 400,
            rotation,
        })
        .unwrap();
        inputs
            .iter()
            .enumerate()
            .map(|(i, input)| {
                transcoder.push(input).unwrap();
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    if let Some(frame) = transcoder.try_recv() {
                        return frame.bytes;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "{from:?} to {to:?} held back frame {i}"
                    );
                    thread::sleep(Duration::from_millis(2));
                }
            })
            .collect()
    }

    #[test]
    fn transcoder_returns_each_frame_before_the_next_is_pushed() {
        let caps = probe_video_capabilities();
        if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H265)
            || !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H264)
            || !caps.can_transcode(VideoCodec::H264, VideoCodec::H265)
        {
            return;
        }
        let jpegs: Vec<_> = (0..6u8)
            .map(|i| synthetic_test_jpeg(320, 240, i * 25).unwrap())
            .collect();
        // A rotated phone changes the image size during a call.
        let turned = (0..6u8).map(|i| synthetic_test_jpeg(240, 320, i * 25).unwrap());
        let resized: Vec<_> = jpegs.iter().cloned().chain(turned).collect();
        push_one_by_one(
            VideoCodec::Jpeg,
            VideoCodec::H264,
            VideoRotation::Deg0,
            &resized,
        );
        let h264 = push_one_by_one(
            VideoCodec::Jpeg,
            VideoCodec::H264,
            VideoRotation::Deg0,
            &jpegs,
        );
        push_one_by_one(
            VideoCodec::Jpeg,
            VideoCodec::H265,
            VideoRotation::Deg270,
            &jpegs,
        );
        let h265 = push_one_by_one(
            VideoCodec::H264,
            VideoCodec::H265,
            VideoRotation::Deg0,
            &h264,
        );
        push_one_by_one(
            VideoCodec::H264,
            VideoCodec::H264,
            VideoRotation::Deg270,
            &h264,
        );
        push_one_by_one(
            VideoCodec::H265,
            VideoCodec::Jpeg,
            VideoRotation::Deg0,
            &h265,
        );
    }

    fn jpeg_dimensions(bytes: &[u8]) -> Option<(u16, u16)> {
        if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
            return None;
        }
        let mut i = 2usize;
        while i + 4 <= bytes.len() {
            if bytes[i] != 0xff {
                return None;
            }
            while i < bytes.len() && bytes[i] == 0xff {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if matches!(marker, 0xd8 | 0xd9 | 0x01) || (0xd0..=0xd7).contains(&marker) {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
            if len < 2 || i + len > bytes.len() {
                break;
            }
            if matches!(marker, 0xc0..=0xc2) && len >= 7 {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]);
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]);
                return Some((w, h));
            }
            i += len;
        }
        None
    }

    #[test]
    fn latest_jpeg_slot_drops_stale_frames_and_keeps_newest() {
        let slot = LatestJpegSlot::new();
        for seq in 0..5u8 {
            slot.publish(EncodedVideoFrame {
                codec: VideoCodec::Jpeg,
                is_keyframe: true,
                has_codec_config: false,
                bytes: vec![0xff, 0xd8, seq, 0xff, 0xd9],
            });
        }
        let latest = slot.try_recv().expect("latest JPEG present");
        assert_eq!(latest.bytes, vec![0xff, 0xd8, 4, 0xff, 0xd9]);
        assert!(slot.try_recv().is_none());

        slot.close();
        assert!(slot.recv().is_none());
    }

    #[test]
    fn ffmpeg_jpeg_to_h264_to_jpeg_roundtrip_when_ffmpeg_available() {
        let caps = probe_video_capabilities();
        if !caps.can_transcode(VideoCodec::Jpeg, VideoCodec::H264)
            || !caps.can_transcode(VideoCodec::H264, VideoCodec::Jpeg)
        {
            return;
        }
        let mut enc = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::Jpeg,
            to: VideoCodec::H264,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .unwrap();
        for i in 0..4u8 {
            let jpg = synthetic_test_jpeg(320, 240, i * 30).unwrap();
            enc.push(&jpg).unwrap();
        }
        enc.finish_input();
        let mut h264_frames = Vec::new();
        while let Some(frame) = enc.recv() {
            h264_frames.push(frame);
        }
        assert!(!h264_frames.is_empty(), "expected encoded H.264 frames");

        let mut dec = VideoTranscoder::start(TranscodeConfig {
            from: VideoCodec::H264,
            to: VideoCodec::Jpeg,
            width: 320,
            height: 240,
            fps: 15,
            bitrate_kbps: 400,
            rotation: VideoRotation::Deg0,
        })
        .unwrap();
        for frame in &h264_frames {
            dec.push(&frame.bytes).unwrap();
        }
        dec.finish_input();
        let decoded = dec.recv().expect("expected decoded H.264->JPEG frame");
        assert_eq!(&decoded.bytes[..2], &[0xff, 0xd8]);
        assert_eq!(&decoded.bytes[decoded.bytes.len() - 2..], &[0xff, 0xd9]);
        let (w, h) = jpeg_dimensions(&decoded.bytes).expect("JPEG SOF dimensions");
        assert_eq!((w, h), (320, 240));
    }
}
