//! Per-track raw video recording and orientation-normalized MP4 planning.
//!
//! Incoming call video frames can carry a non-zero display rotation (for example `90°` CW on a
//! portrait phone), can change resolution mid-call, and can switch orientation mid-call without
//! starting a new bitstream or IDR keyframe. Standard MP4 files have only one track-level display
//! matrix (`tkhd`), so mid-call orientation changes cannot be represented with container rotation
//! metadata alone.
//!
//! To keep saved MP4 recordings upright in ordinary players without regressing stream copy:
//! - Constant-orientation H.264/H.265 streams use fast lossless `-c:v copy` (`-display_rotation`
//!   sets the standard MP4 `tkhd` display matrix for `90°`/`180°`/`270°`, preserving mid-call
//!   resolution changes and avoiding re-encode overhead on long calls; older FFmpeg builds fall
//!   back to a single-filter transcode, then plain stream copy).
//! - Mixed-orientation streams decode the continuous raw bitstream once and select per-frame
//!   rotated branches via lockstep `split` + `overlay=0:0:enable=...` keyed by timestamp `t` (so
//!   mid-call resolution changes that reset FFmpeg's filter frame counter `n` keep exact rotation
//!   timing) onto a canvas sized for the largest rotated picture seen during the recording. If
//!   transcoding fails (for example without `libx264`) or exceeds its budget, H.264/H.265
//!   recordings fall back to fast `-c:v copy` so a playable MP4 is still produced.

use super::video_export::{
    run_export_with_ffmpeg, ExportTarget, FfmpegIo, FinishLimits, RecordingShutdown,
};
use crate::video::{
    compressed_rx::{extract_config_and_sps, has_vcl_slice, is_idr_frame},
    find_ffmpeg,
};
use anyhow::Result;
use std::{
    ffi::OsString,
    fmt::Write as _,
    fs::{self, File},
    io::{BufWriter, Cursor, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use wechat_call_contracts::{call_types::CallVideoCodec, video_sps::sequence_picture_size};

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
    Copy { display_rotation_ccw: Option<i16> },
    SimpleTranscode { vf: Option<String> },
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

/// FFmpeg `-display_rotation` counter-clockwise degrees corresponding to clockwise display
/// `degrees` (`90° CW -> -90`, `180° -> 180`, `270° CW -> 90`, `0° -> None`).
pub(super) fn display_rotation_ccw(degrees: u16) -> Option<i16> {
    match normalize_rotation(degrees) {
        90 => Some(-90),
        180 => Some(180),
        270 => Some(90),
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

fn branch_scale_pad(canvas: Option<(u32, u32)>, mixed_aspect: bool) -> String {
    if let Some((cw, ch)) = canvas {
        format!(
            "scale=w={cw}:h={ch}:force_original_aspect_ratio=decrease:force_divisible_by=2,\
             pad=w={cw}:h={ch}:x=(ow-iw)/2:y=(oh-ih)/2:color=black"
        )
    } else if mixed_aspect {
        "pad=w=ceil(max(iw\\,ih)/2)*2:h=ceil(max(iw\\,ih)/2)*2:x=(ow-iw)/2:y=(oh-ih)/2:color=black"
            .to_string()
    } else {
        "pad=w=ceil(iw/2)*2:h=ceil(ih/2)*2:x=0:y=0:color=black".to_string()
    }
}

fn single_angle_vf(degrees: u16, canvas: Option<(u32, u32)>, size_varied: bool) -> Option<String> {
    let norm = normalize_rotation(degrees);
    if norm == 0 && !size_varied {
        return None;
    }
    let prefix = branch_rotation_prefix(norm);
    let pad = branch_scale_pad(canvas, false);
    Some(format!("{prefix}{pad}"))
}

pub(super) fn plan_video_export(
    codec: CallVideoCodec,
    runs: &[RotationRun],
    fps_centi: u64,
    canvas: Option<(u32, u32)>,
    size_varied: bool,
) -> VideoExportPlan {
    let mut angles = Vec::with_capacity(4);
    for &candidate in &[0u16, 90, 180, 270] {
        if runs.iter().any(|r| r.rotation_degrees == candidate) {
            angles.push(candidate);
        }
    }
    if angles.len() <= 1 {
        let degrees = angles.first().copied().unwrap_or(0);
        return match codec {
            CallVideoCodec::H265 | CallVideoCodec::H264 => VideoExportPlan::Copy {
                display_rotation_ccw: display_rotation_ccw(degrees),
            },
            CallVideoCodec::Jpeg => VideoExportPlan::SimpleTranscode {
                vf: single_angle_vf(degrees, canvas, size_varied),
            },
        };
    }

    let has_even = angles.iter().any(|&a| a == 0 || a == 180);
    let has_odd = angles.iter().any(|&a| a == 90 || a == 270);
    let pad = branch_scale_pad(canvas, has_even && has_odd);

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

    let fps = (fps_centi.max(100) as f64) / 100.0;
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
            let t_end = (run.end_frame as f64 + 0.5) / fps;
            if run.start_frame == 0 {
                let _ = write!(expr, "lte(t,{t_end:.6})");
            } else {
                let t_start = (run.start_frame as f64 - 0.5) / fps;
                let _ = write!(expr, "between(t,{t_start:.6},{t_end:.6})");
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
    file: Option<BufWriter<File>>,
    frames: u64,
    cached_config: Option<Vec<u8>>,
    current_size: Option<(u32, u32)>,
    first_size: Option<(u32, u32)>,
    size_varied: bool,
    max_upright_size: Option<(u32, u32)>,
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
            file: Some(file),
            frames: 0,
            cached_config: None,
            current_size: None,
            first_size: None,
            size_varied: false,
            max_upright_size: None,
            rotation_runs: Vec::new(),
            started_at: now,
            last_at: now,
        })
    }

    pub(super) fn has_frames(&self) -> bool {
        self.frames > 0
    }

    pub(super) fn write_frame(&mut self, frame: RecordedVideoFrame<'_>) -> Result<bool> {
        if frame.bytes.is_empty() {
            return Ok(false);
        }
        let Some(file) = self.file.as_mut() else {
            return Ok(false);
        };
        if matches!(self.codec, CallVideoCodec::H264 | CallVideoCodec::H265) {
            let (inline_cfg, _) = extract_config_and_sps(self.codec, frame.bytes);
            let has_inline_cfg = inline_cfg.is_some();
            if let Some(cfg) = inline_cfg {
                self.cached_config = Some(cfg);
            }
            if let Some(size) = sequence_picture_size(self.codec, frame.bytes) {
                self.current_size = Some(size);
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
                    if self.current_size.is_none() {
                        self.current_size = sequence_picture_size(self.codec, cfg);
                    }
                    file.write_all(cfg)?;
                }
                self.started_at = Instant::now();
            }
            file.write_all(frame.bytes)?;
            if !has_slice {
                return Ok(false);
            }
        } else {
            if let Ok(size) =
                image::ImageReader::with_format(Cursor::new(frame.bytes), image::ImageFormat::Jpeg)
                    .into_dimensions()
            {
                self.current_size = Some(size);
            }
            if self.frames == 0 {
                self.started_at = Instant::now();
            }
            file.write_all(frame.bytes)?;
        }

        let rot = normalize_rotation(frame.rotation_degrees);
        self.record_size_for_frame(rot);
        let frame_idx = self.frames;
        self.frames += 1;
        self.last_at = Instant::now();
        self.push_rotation(frame_idx, rot);
        Ok(true)
    }

    fn record_size_for_frame(&mut self, rot: u16) {
        let Some((w, h)) = self.current_size else {
            return;
        };
        match self.first_size {
            None => self.first_size = Some((w, h)),
            Some(first) if first != (w, h) => self.size_varied = true,
            _ => {}
        }
        let (uw, uh) = if matches!(rot, 90 | 270) {
            (h, w)
        } else {
            (w, h)
        };
        self.max_upright_size = Some(match self.max_upright_size {
            Some((mw, mh)) => (mw.max(uw), mh.max(uh)),
            None => (uw, uh),
        });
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

    fn canvas_size(&self) -> Option<(u32, u32)> {
        self.max_upright_size
            .map(|(w, h)| (w.max(2).div_ceil(2) * 2, h.max(2).div_ceil(2) * 2))
    }

    fn close_raw_file(&mut self) -> Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        Ok(())
    }

    pub(super) fn finish(
        mut self,
        shutdown: &RecordingShutdown,
        limits: FinishLimits,
        any_copyable_remaining: bool,
    ) -> Result<Option<PathBuf>> {
        self.close_raw_file()?;
        if self.frames == 0 {
            let _ = fs::remove_file(&self.raw_path);
            return Ok(None);
        }
        let Some(ffmpeg) = find_ffmpeg(None) else {
            return Ok(Some(self.raw_path));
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
        let fps_centi = (fps * 100.0).round().clamp(100.0, 3000.0) as u64;
        let canvas = self.canvas_size();
        let plan = plan_video_export(
            self.codec,
            &self.rotation_runs,
            fps_centi,
            canvas,
            self.size_varied,
        );
        let fallback_constant = matches!(
            plan,
            VideoExportPlan::Copy {
                display_rotation_ccw: Some(_)
            }
        )
        .then(|| {
            let degrees = self.rotation_runs.first().map_or(0, |r| r.rotation_degrees);
            VideoExportPlan::SimpleTranscode {
                vf: single_angle_vf(degrees, canvas, self.size_varied),
            }
        });
        let target = ExportTarget {
            codec: self.codec,
            plan: &plan,
            fallback_constant_transcode: fallback_constant.as_ref(),
            limits,
            any_copyable_remaining,
        };
        Ok(Some(
            self.export_with_plan(&ffmpeg, fps_centi, &target, shutdown),
        ))
    }

    fn export_with_plan(
        &self,
        ffmpeg: &Path,
        fps_centi: u64,
        target: &ExportTarget<'_>,
        shutdown: &RecordingShutdown,
    ) -> PathBuf {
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
        let fps_arg = format!("{fps_centi}/100");
        let io = FfmpegIo {
            ffmpeg,
            input_fmt,
            fps_arg: &fps_arg,
            input_arg: &input_arg,
            output_arg: &output_arg,
            abs_raw: &abs_raw,
            mp4_path: &mp4_path,
        };

        if run_export_with_ffmpeg(&io, target, shutdown) {
            mp4_path
        } else {
            self.raw_path.clone()
        }
    }
}

#[cfg(test)]
#[path = "video_recording_tests.rs"]
mod tests;
