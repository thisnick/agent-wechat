//! Per-track raw video recording and orientation-normalized MP4 finalization.
//!
//! Incoming call video frames can carry a non-zero display rotation (for example `90°` CW on a
//! portrait phone) and can switch orientation mid-call without starting a new bitstream or IDR
//! keyframe. Standard MP4 files have only one track-level display matrix (`tkhd`), so mid-call
//! orientation changes cannot be represented cleanly with container rotation metadata alone.
//!
//! To keep saved MP4 recordings upright in ordinary players:
//! - Constant `0°` H.264/H.265 streams keep fast lossless `-c:v copy`.
//! - Constant `90°`/`180°`/`270°` streams re-encode with a single rotation filter so the MP4 has
//!   upright dimensions and no black bars.
//! - Mixed-orientation streams decode the continuous raw bitstream once and select per-frame
//!   rotated branches via lockstep `split` + `overlay=0:0:enable=...`, padding to a square canvas
//!   only when portrait and landscape orientations both appear so every frame retains full native
//!   resolution without distortion.

use crate::video::{
    compressed_rx::{extract_config_and_sps, has_vcl_slice, is_idr_frame},
    find_ffmpeg,
};
use anyhow::Result;
use std::{
    ffi::OsString,
    fmt::Write as _,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wechat_call_contracts::call_types::CallVideoCodec;

/// Maximum inline `-filter_complex` string length before writing a temporary script file.
const MAX_INLINE_FILTER_GRAPH_BYTES: usize = 16_384;
const FFMPEG_FINISH_TIMEOUT: Duration = Duration::from_secs(30);

/// One received video frame handed to [`super::CallRecorder::record_rx_track_video`].
#[derive(Clone, Copy, Debug)]
pub struct RecordedVideoFrame<'a> {
    pub codec: CallVideoCodec,
    pub bytes: &'a [u8],
    pub flags: u16,
    pub rotation_degrees: u16,
    pub codec_config: Option<&'a [u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RotationRun {
    pub(super) start_frame: u64,
    pub(super) end_frame: u64,
    pub(super) rotation_degrees: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum VideoExportPlan {
    Copy,
    SimpleTranscode { vf: Option<&'static str> },
    FilterComplex { graph: String },
}

pub(super) fn normalize_rotation(degrees: u16) -> u16 {
    match degrees % 360 {
        90 => 90,
        180 => 180,
        270 => 270,
        _ => 0,
    }
}

fn constant_rotation_filter(degrees: u16) -> Option<&'static str> {
    match normalize_rotation(degrees) {
        90 => Some("transpose=1,pad=ceil(iw/2)*2:ceil(ih/2)*2"),
        180 => Some("hflip,vflip,pad=ceil(iw/2)*2:ceil(ih/2)*2"),
        270 => Some("transpose=2,pad=ceil(iw/2)*2:ceil(ih/2)*2"),
        _ => None,
    }
}

fn branch_rotation_prefix(degrees: u16) -> &'static str {
    match normalize_rotation(degrees) {
        90 => "transpose=1,",
        180 => "hflip,vflip,",
        270 => "transpose=2,",
        _ => "",
    }
}

pub(super) fn plan_video_export(codec: CallVideoCodec, runs: &[RotationRun]) -> VideoExportPlan {
    let mut angles = Vec::with_capacity(4);
    for &candidate in &[0u16, 90, 180, 270] {
        if runs.iter().any(|r| r.rotation_degrees == candidate) {
            angles.push(candidate);
        }
    }
    if angles.len() <= 1 {
        let degrees = angles.first().copied().unwrap_or(0);
        if let Some(vf) = constant_rotation_filter(degrees) {
            return VideoExportPlan::SimpleTranscode { vf: Some(vf) };
        }
        return match codec {
            CallVideoCodec::Jpeg => VideoExportPlan::SimpleTranscode { vf: None },
            CallVideoCodec::H265 | CallVideoCodec::H264 => VideoExportPlan::Copy,
        };
    }

    let has_even = angles.iter().any(|&a| a == 0 || a == 180);
    let has_odd = angles.iter().any(|&a| a == 90 || a == 270);
    let pad = if has_even && has_odd {
        "pad=w=ceil(max(iw\\,ih)/2)*2:h=ceil(max(iw\\,ih)/2)*2:x=(ow-iw)/2:y=(oh-ih)/2:color=black"
    } else {
        "pad=w=ceil(iw/2)*2:h=ceil(ih/2)*2:x=0:y=0:color=black"
    };

    // Place the angle with the most runs on the base layer so it needs no enable expression.
    let base_angle = *angles
        .iter()
        .max_by(|&&a, &&b| {
            let ca = runs.iter().filter(|r| r.rotation_degrees == a).count();
            let cb = runs.iter().filter(|r| r.rotation_degrees == b).count();
            ca.cmp(&cb).then_with(|| b.cmp(&a))
        })
        .unwrap_or(&angles[0]);

    let mut graph = String::new();
    let _ = write!(graph, "[0:v]setsar=1,split={}", angles.len());
    for &angle in &angles {
        let _ = write!(graph, "[b{angle}]");
    }
    graph.push_str(";\n");

    for &angle in &angles {
        let prefix = branch_rotation_prefix(angle);
        let _ = writeln!(graph, "[b{angle}]{prefix}{pad}[p{angle}];");
    }

    let overlays: Vec<u16> = angles
        .iter()
        .copied()
        .filter(|&a| a != base_angle)
        .collect();
    let mut prev = format!("[p{base_angle}]");
    for (idx, angle) in overlays.iter().copied().enumerate() {
        let mut expr = String::new();
        for run in runs.iter().filter(|r| r.rotation_degrees == angle) {
            if !expr.is_empty() {
                expr.push('+');
            }
            if run.start_frame == run.end_frame {
                let _ = write!(expr, "eq(n,{})", run.start_frame);
            } else {
                let _ = write!(expr, "between(n,{},{})", run.start_frame, run.end_frame);
            }
        }
        let next = if idx + 1 == overlays.len() {
            "[out]".to_string()
        } else {
            format!("[m{idx}]")
        };
        let _ = write!(graph, "{prev}[p{angle}]overlay=0:0:enable='{expr}'{next}");
        if idx + 1 < overlays.len() {
            graph.push_str(";\n");
        }
        prev = next;
    }

    VideoExportPlan::FilterComplex { graph }
}

pub(super) struct RawVideoWriter {
    pub(super) codec: CallVideoCodec,
    pub(super) raw_path: PathBuf,
    file: BufWriter<File>,
    frames: u64,
    cached_config: Option<Vec<u8>>,
    rotation_runs: Vec<RotationRun>,
    started_at: Instant,
    last_at: Instant,
}

impl RawVideoWriter {
    pub(super) fn create(dir: &Path, stem: &str, codec: CallVideoCodec) -> Result<Self> {
        let ext = match codec {
            CallVideoCodec::Jpeg => "mjpeg",
            CallVideoCodec::H265 => "h265",
            CallVideoCodec::H264 => "h264",
        };
        let raw_path = dir.join(format!("{stem}.{ext}"));
        let file = BufWriter::new(File::create(&raw_path)?);
        let now = Instant::now();
        Ok(Self {
            codec,
            raw_path,
            file,
            frames: 0,
            cached_config: None,
            rotation_runs: Vec::new(),
            started_at: now,
            last_at: now,
        })
    }

    pub(super) fn write_frame(&mut self, frame: RecordedVideoFrame<'_>) -> Result<bool> {
        if frame.bytes.is_empty() {
            return Ok(false);
        }
        if matches!(self.codec, CallVideoCodec::H264 | CallVideoCodec::H265) {
            let (inline_cfg, _) = extract_config_and_sps(self.codec, frame.bytes);
            let has_inline_cfg = inline_cfg.is_some();
            if let Some(cfg) = inline_cfg {
                self.cached_config = Some(cfg);
            }
            let has_slice = has_vcl_slice(self.codec, frame.bytes);
            if self.frames == 0 {
                if !has_slice || !is_idr_frame(self.codec, frame.flags, frame.bytes) {
                    return Ok(false);
                }
                if !has_inline_cfg {
                    let Some(cfg) = self.cached_config.as_deref().or(frame.codec_config) else {
                        return Ok(false);
                    };
                    self.file.write_all(cfg)?;
                }
                self.started_at = Instant::now();
            }
            self.file.write_all(frame.bytes)?;
            if !has_slice {
                return Ok(false);
            }
        } else {
            if self.frames == 0 {
                self.started_at = Instant::now();
            }
            self.file.write_all(frame.bytes)?;
        }

        let frame_idx = self.frames;
        self.frames += 1;
        self.last_at = Instant::now();
        self.push_rotation(frame_idx, normalize_rotation(frame.rotation_degrees));
        Ok(true)
    }

    fn push_rotation(&mut self, frame_idx: u64, rotation_degrees: u16) {
        if let Some(last) = self.rotation_runs.last_mut() {
            if last.rotation_degrees == rotation_degrees && last.end_frame + 1 == frame_idx {
                last.end_frame = frame_idx;
                return;
            }
        }
        self.rotation_runs.push(RotationRun {
            start_frame: frame_idx,
            end_frame: frame_idx,
            rotation_degrees,
        });
    }

    pub(super) fn finish(mut self) -> Result<PathBuf> {
        self.file.flush()?;
        drop(self.file);
        if self.frames == 0 {
            return Ok(self.raw_path);
        }
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return Ok(self.raw_path);
        };

        let span = self
            .last_at
            .saturating_duration_since(self.started_at)
            .as_secs_f64();
        let fps = if span > 0.25 && self.frames > 1 {
            ((self.frames - 1) as f64 / span).clamp(1.0, 30.0)
        } else {
            10.0
        };
        let abs_raw = fs::canonicalize(&self.raw_path).unwrap_or_else(|_| self.raw_path.clone());
        let mp4_path = self.raw_path.with_extension("mp4");
        let abs_mp4 = abs_raw.with_extension("mp4");
        let mut input_arg = OsString::from("file:");
        input_arg.push(abs_raw.as_os_str());
        let mut output_arg = OsString::from("file:");
        output_arg.push(abs_mp4.as_os_str());
        let input_fmt = match self.codec {
            CallVideoCodec::Jpeg => "mjpeg",
            CallVideoCodec::H265 => "hevc",
            CallVideoCodec::H264 => "h264",
        };

        let plan = plan_video_export(self.codec, &self.rotation_runs);
        let mut script_path: Option<PathBuf> = None;
        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-r",
            &format!("{fps:.2}"),
            "-f",
            input_fmt,
            "-i",
        ])
        .arg(&input_arg);

        match &plan {
            VideoExportPlan::Copy => {
                cmd.args(["-c:v", "copy", "-movflags", "+faststart", "-y"]);
            }
            VideoExportPlan::SimpleTranscode { vf } => {
                if let Some(filter) = vf {
                    cmd.args(["-vf", filter]);
                }
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-pix_fmt",
                    "yuv420p",
                    "-movflags",
                    "+faststart",
                    "-y",
                ]);
            }
            VideoExportPlan::FilterComplex { graph } => {
                if graph.len() <= MAX_INLINE_FILTER_GRAPH_BYTES {
                    cmd.args(["-filter_complex", graph, "-map", "[out]"]);
                } else {
                    let path = abs_raw.with_extension("ffgraph");
                    if fs::write(&path, graph).is_err() {
                        return Ok(self.raw_path);
                    }
                    let script_arg = if path.is_absolute() {
                        path.clone()
                    } else {
                        Path::new(".").join(&path)
                    };
                    cmd.arg("-filter_complex_script")
                        .arg(&script_arg)
                        .args(["-map", "[out]"]);
                    script_path = Some(path);
                }
                cmd.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-pix_fmt",
                    "yuv420p",
                    "-movflags",
                    "+faststart",
                    "-y",
                ]);
            }
        }

        cmd.arg(&output_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }

        let converted = run_ffmpeg_to_mp4(cmd, &mp4_path);
        if let Some(path) = script_path {
            let _ = fs::remove_file(path);
        }
        if converted {
            Ok(mp4_path)
        } else {
            Ok(self.raw_path)
        }
    }
}

fn run_ffmpeg_to_mp4(mut cmd: Command, mp4_path: &Path) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = Instant::now() + FFMPEG_FINISH_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && mp4_path.is_file() {
                    return true;
                }
                let _ = fs::remove_file(mp4_path);
                return false;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(mp4_path);
                    return false;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(mp4_path);
                return false;
            }
        }
    }
}

#[cfg(test)]
#[path = "video_recording_tests.rs"]
mod tests;
