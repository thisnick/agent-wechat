//! FFmpeg decode worker subprocess and Annex-B NAL helpers for local compressed video RX.

use super::super::{extract_jpeg_frame_with_limit, spawn_stderr_drain};
use crate::transport::debug_call;
use anyhow::{Context, Result};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, SyncSender, TrySendError},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};
use wechat_call_contracts::{call_types::CallVideoCodec, pcm_envelope::FLAG_KEYFRAME};

pub(super) const MAX_DECODED_JPEG_BYTES: usize = 2 * 1024 * 1024;
pub(super) const INPUT_QUEUE_FRAMES: usize = 16;
const MAX_PENDING_ROTATIONS: usize = INPUT_QUEUE_FRAMES + 8;
const HEVC_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x46, 0x01, 0x50];
const H264_AUD_NALU: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];

/// Kill and reap an old FFmpeg decode worker off the caller's Tokio/media thread.
pub(super) fn retire_worker(worker: Option<FfmpegDecodeWorker>) {
    let Some(worker) = worker else {
        return;
    };
    if let Err(err) = thread::Builder::new()
        .name("wx-call-rx-reap".into())
        .spawn(move || drop(worker))
    {
        debug_call(
            "video-rx",
            format_args!("local decoder reaper spawn failed (reaping inline): {err}"),
        );
    }
}

pub(super) struct RotationQueue {
    queue: VecDeque<u16>,
    last: u16,
}

impl RotationQueue {
    pub(super) fn new() -> Self {
        Self {
            queue: VecDeque::with_capacity(MAX_PENDING_ROTATIONS),
            last: 0,
        }
    }

    pub(super) fn push(&mut self, rotation_degrees: u16) {
        if self.queue.len() >= MAX_PENDING_ROTATIONS {
            self.queue.pop_front();
        }
        self.queue.push_back(rotation_degrees);
        self.last = rotation_degrees;
    }

    pub(super) fn pop(&mut self) -> u16 {
        self.queue.pop_front().unwrap_or(self.last)
    }
}

pub(super) struct LatestDecodedSlot {
    latest: Mutex<Option<(Vec<u8>, u16)>>,
}

impl LatestDecodedSlot {
    pub(super) fn new() -> Self {
        Self {
            latest: Mutex::new(None),
        }
    }

    pub(super) fn publish(&self, jpeg: Vec<u8>, rotation_degrees: u16) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some((jpeg, rotation_degrees));
        }
    }

    pub(super) fn take(&self) -> Option<(Vec<u8>, u16)> {
        self.latest.lock().ok().and_then(|mut guard| guard.take())
    }
}

pub(super) struct FfmpegDecodeWorker {
    pub(super) initial_sps: Option<Vec<u8>>,
    pub(super) input_tx: Option<SyncSender<Vec<u8>>>,
    pub(super) rotations: Arc<Mutex<RotationQueue>>,
    pub(super) latest: Arc<LatestDecodedSlot>,
    pub(super) child: Option<Child>,
    pub(super) writer: Option<JoinHandle<()>>,
    pub(super) reader: Option<JoinHandle<()>>,
    pub(super) stderr_reader: Option<JoinHandle<()>>,
    pub(super) stderr_buf: Arc<Mutex<Vec<u8>>>,
}

impl FfmpegDecodeWorker {
    pub(super) fn spawn(
        ffmpeg: &Path,
        codec: CallVideoCodec,
        initial_sps: Option<Vec<u8>>,
    ) -> Result<Self> {
        let (fmt, aud) = match codec {
            CallVideoCodec::H265 => ("hevc", HEVC_AUD_NALU),
            CallVideoCodec::H264 => ("h264", H264_AUD_NALU),
            CallVideoCodec::Jpeg => anyhow::bail!("JPEG does not use compressed RX decoder"),
        };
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
            "-format_whitelist",
            fmt,
            "-threads",
            "1",
            "-f",
            fmt,
            "-i",
            "pipe:0",
            "-vf",
            "scale=w='min(iw,if(gte(iw,ih),1920,1080))':h='min(ih,if(gte(iw,ih),1080,1920))':force_original_aspect_ratio=decrease:out_range=full,scale=trunc(iw/2)*2:trunc(ih/2)*2:out_range=full",
            "-an",
            "-sn",
            "-dn",
            "-strict",
            "unofficial",
            "-c:v",
            "mjpeg",
            "-threads",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "pc",
            "-q:v",
            "5",
            "-flush_packets",
            "1",
            "-f",
            "mjpeg",
            "pipe:1",
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn local FFmpeg video decoder")?;
        let mut stdin = child.stdin.take().context("missing FFmpeg decoder stdin")?;
        let stdout = child
            .stdout
            .take()
            .context("missing FFmpeg decoder stdout")?;
        let (stderr_buf, stderr_reader) = spawn_stderr_drain(child.stderr.take(), "wx-call-rx-err");
        let (input_tx, input_rx) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE_FRAMES);
        let rotations = Arc::new(Mutex::new(RotationQueue::new()));
        let reader_rotations = rotations.clone();
        let latest = Arc::new(LatestDecodedSlot::new());
        let reader_latest = latest.clone();
        let writer = thread::Builder::new()
            .name("wx-call-rx-wr".into())
            .spawn(move || {
                while let Ok(frame) = input_rx.recv() {
                    if stdin.write_all(&frame).is_err()
                        || stdin.write_all(aud).is_err()
                        || stdin.flush().is_err()
                    {
                        break;
                    }
                }
            });
        let writer = match writer {
            Ok(handle) => handle,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = stderr_reader {
                    let _ = handle.join();
                }
                return Err(error).context("failed to spawn FFmpeg decoder writer thread");
            }
        };
        let reader = thread::Builder::new()
            .name("wx-call-rx-rd".into())
            .spawn(move || read_decoded_mjpeg(stdout, &reader_rotations, &reader_latest));
        let reader = match reader {
            Ok(handle) => handle,
            Err(error) => {
                drop(input_tx);
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                if let Some(handle) = stderr_reader {
                    let _ = handle.join();
                }
                return Err(error).context("failed to spawn FFmpeg decoder reader thread");
            }
        };
        Ok(Self {
            initial_sps,
            input_tx: Some(input_tx),
            rotations,
            latest,
            child: Some(child),
            writer: Some(writer),
            reader: Some(reader),
            stderr_reader,
            stderr_buf,
        })
    }

    pub(super) fn try_push(
        &self,
        frame: Vec<u8>,
        rotation_degrees: u16,
    ) -> std::result::Result<(), TrySendError<Vec<u8>>> {
        let Some(tx) = self.input_tx.as_ref() else {
            return Err(TrySendError::Disconnected(frame));
        };
        tx.try_send(frame)?;
        if let Ok(mut guard) = self.rotations.lock() {
            guard.push(rotation_degrees);
        }
        Ok(())
    }

    pub(super) fn take_latest(&self) -> Option<(Vec<u8>, u16)> {
        self.latest.take()
    }

    pub(super) fn stderr_summary(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|buf| {
                String::from_utf8_lossy(&buf)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_default()
    }
}

impl Drop for FfmpegDecodeWorker {
    fn drop(&mut self) {
        self.input_tx.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.writer.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_reader.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn read_decoded_mjpeg(
    mut stdout: impl Read,
    rotations: &Mutex<RotationQueue>,
    latest: &LatestDecodedSlot,
) {
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = [0u8; 8192];
    loop {
        let n = match stdout.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        while let Some(jpeg) = extract_jpeg_frame_with_limit(&mut buf, MAX_DECODED_JPEG_BYTES) {
            let rotation = rotations.lock().map_or(0, |mut guard| guard.pop());
            if jpeg.len() <= MAX_DECODED_JPEG_BYTES {
                latest.publish(jpeg, rotation);
            }
        }
        if buf.len() > MAX_DECODED_JPEG_BYTES {
            buf.clear();
        }
    }
}

fn for_each_annexb_nalu<'a>(annexb: &'a [u8], mut f: impl FnMut(&'a [u8])) {
    let mut i = 0usize;
    let mut start: Option<usize> = None;
    while i + 3 <= annexb.len() {
        let sc = if annexb[i] == 0 && annexb[i + 1] == 0 {
            if annexb[i + 2] == 1 {
                3
            } else if i + 4 <= annexb.len() && annexb[i + 2] == 0 && annexb[i + 3] == 1 {
                4
            } else {
                0
            }
        } else {
            0
        };
        if sc > 0 {
            if let Some(s) = start {
                f(&annexb[s..i]);
            }
            start = Some(i + sc);
            i += sc;
            continue;
        }
        i += 1;
    }
    if let Some(s) = start {
        if s < annexb.len() {
            f(&annexb[s..]);
        }
    }
}

pub(crate) fn is_idr_frame(codec: CallVideoCodec, flags: u16, annexb: &[u8]) -> bool {
    if (flags & FLAG_KEYFRAME) != 0 {
        return true;
    }
    let mut found = false;
    for_each_annexb_nalu(annexb, |nalu| {
        let Some(&b0) = nalu.first() else {
            return;
        };
        match codec {
            CallVideoCodec::H264 => {
                if (b0 & 0x1f) == 5 {
                    found = true;
                }
            }
            CallVideoCodec::H265 => {
                let nalu_type = (b0 >> 1) & 0x3f;
                if matches!(nalu_type, 19..=21) {
                    found = true;
                }
            }
            CallVideoCodec::Jpeg => {}
        }
    });
    found
}

pub(crate) fn has_vcl_slice(codec: CallVideoCodec, annexb: &[u8]) -> bool {
    let mut found = false;
    for_each_annexb_nalu(annexb, |nalu| {
        let Some(&b0) = nalu.first() else {
            return;
        };
        match codec {
            CallVideoCodec::H264 => {
                if matches!(b0 & 0x1f, 1..=5) {
                    found = true;
                }
            }
            CallVideoCodec::H265 => {
                if ((b0 >> 1) & 0x3f) <= 31 {
                    found = true;
                }
            }
            CallVideoCodec::Jpeg => {}
        }
    });
    found
}

pub(crate) fn extract_config_and_sps(
    codec: CallVideoCodec,
    annexb: &[u8],
) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let mut config = Vec::new();
    let mut sps: Option<Vec<u8>> = None;
    for_each_annexb_nalu(annexb, |nalu| {
        let Some(&b0) = nalu.first() else {
            return;
        };
        let (is_cfg, is_sps) = match codec {
            CallVideoCodec::H264 => {
                let nt = b0 & 0x1f;
                (matches!(nt, 7 | 8), nt == 7)
            }
            CallVideoCodec::H265 => {
                let nt = (b0 >> 1) & 0x3f;
                (matches!(nt, 32..=34), nt == 33)
            }
            CallVideoCodec::Jpeg => (false, false),
        };
        if is_cfg {
            config.extend_from_slice(&[0, 0, 0, 1]);
            config.extend_from_slice(nalu);
        }
        if is_sps {
            sps = Some(nalu.to_vec());
        }
    });
    ((!config.is_empty()).then_some(config), sps)
}
