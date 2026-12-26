//! Per-track raw video recording and orientation-normalized MP4 finalization.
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
//!   transcoding fails (for example without `libx264`) or exceeds the finalization timeout,
//!   H.264/H.265 recordings fall back to fast `-c:v copy` so a playable MP4 is still produced.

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
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use wechat_call_contracts::{call_types::CallVideoCodec, video_sps::sequence_picture_size};

/// Maximum inline `-filter_complex` string length before writing a temporary script file.
const MAX_INLINE_FILTER_GRAPH_BYTES: usize = 16_384;
/// Shared wall-clock budget for finalizing all video tracks of one recording.
///
/// Kept strictly below the shortest caller wait in `wx` (`45 s` for `hangup`; `60 s` for
/// `record stop` and shutdown drain) so `manifest.json` is always written even on multi-track
/// group calls.
const RECORDING_FINISH_BUDGET: Duration = Duration::from_secs(40);
/// Shared transcode budget across all video tracks in one recording, reserving at least `15 s`
/// inside [`RECORDING_FINISH_BUDGET`] for fallback/remaining stream copies and `manifest.json`.
const RECORDING_TRANSCODE_BUDGET: Duration = Duration::from_secs(25);
/// Per-track timeout for a primary `-c:v copy` attempt (matches `main`'s 30 s limit).
const FFMPEG_PRIMARY_COPY_TIMEOUT: Duration = Duration::from_secs(30);
/// Shorter per-track timeout for a fallback `-c:v copy` after a failed or timed-out transcode.
const FFMPEG_FALLBACK_COPY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug)]
pub(super) struct FinishBudget {
    pub(super) overall_deadline: Instant,
    pub(super) transcode_deadline: Instant,
    pub(super) primary_copy_limit: Duration,
    pub(super) fallback_copy_limit: Duration,
}

impl FinishBudget {
    pub(super) fn default_from(now: Instant) -> Self {
        Self {
            overall_deadline: now + RECORDING_FINISH_BUDGET,
            transcode_deadline: now + RECORDING_TRANSCODE_BUDGET,
            primary_copy_limit: FFMPEG_PRIMARY_COPY_TIMEOUT,
            fallback_copy_limit: FFMPEG_FALLBACK_COPY_TIMEOUT,
        }
    }

    fn remaining_overall(&self, now: Instant) -> Duration {
        self.overall_deadline.saturating_duration_since(now)
    }

    fn remaining_transcode(&self, now: Instant) -> Duration {
        self.transcode_deadline
            .saturating_duration_since(now)
            .min(self.remaining_overall(now))
    }

    fn primary_copy_timeout(&self, now: Instant) -> Duration {
        self.primary_copy_limit.min(self.remaining_overall(now))
    }

    fn fallback_copy_timeout(&self, now: Instant) -> Duration {
        self.fallback_copy_limit.min(self.remaining_overall(now))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FfmpegOutcome {
    Succeeded,
    Failed,
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExportStep<'a> {
    Copy { display_rotation_ccw: Option<i16> },
    Transcode(&'a VideoExportPlan),
}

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

    pub(super) fn finish(mut self, budget: &FinishBudget) -> Result<Option<PathBuf>> {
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
        Ok(Some(self.export_with_plan(
            &ffmpeg, fps_centi, canvas, &plan, budget,
        )))
    }

    fn export_with_plan(
        &self,
        ffmpeg: &Path,
        fps_centi: u64,
        canvas: Option<(u32, u32)>,
        plan: &VideoExportPlan,
        budget: &FinishBudget,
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

        let converted = execute_export_policy(
            self.codec,
            plan,
            fallback_constant.as_ref(),
            budget,
            Instant::now,
            |step, timeout| match step {
                ExportStep::Copy {
                    display_rotation_ccw,
                } => export_copy(&io, display_rotation_ccw, timeout),
                ExportStep::Transcode(tx_plan) => export_transcode(&io, tx_plan, timeout),
            },
        );

        if converted {
            mp4_path
        } else {
            self.raw_path.clone()
        }
    }
}

pub(super) fn execute_export_policy(
    codec: CallVideoCodec,
    plan: &VideoExportPlan,
    fallback_constant_transcode: Option<&VideoExportPlan>,
    budget: &FinishBudget,
    mut now: impl FnMut() -> Instant,
    mut run: impl FnMut(ExportStep<'_>, Duration) -> FfmpegOutcome,
) -> bool {
    let is_copyable = matches!(codec, CallVideoCodec::H264 | CallVideoCodec::H265);
    match plan {
        VideoExportPlan::Copy {
            display_rotation_ccw: None,
        } => {
            let timeout = budget.primary_copy_timeout(now());
            !timeout.is_zero()
                && run(
                    ExportStep::Copy {
                        display_rotation_ccw: None,
                    },
                    timeout,
                ) == FfmpegOutcome::Succeeded
        }
        VideoExportPlan::Copy {
            display_rotation_ccw: Some(ccw),
        } => {
            let timeout = budget.primary_copy_timeout(now());
            if timeout.is_zero() {
                return false;
            }
            match run(
                ExportStep::Copy {
                    display_rotation_ccw: Some(*ccw),
                },
                timeout,
            ) {
                FfmpegOutcome::Succeeded => true,
                // If stream copy itself timed out (for example a very large file on a slow disk),
                // do not start a slower transcode or another copy.
                FfmpegOutcome::TimedOut => false,
                // Older FFmpeg builds (<5.1) may reject `-display_rotation`; fall back to a
                // single-filter transcode while transcode budget remains, then plain stream copy.
                FfmpegOutcome::Failed => {
                    let tx_timeout = budget.remaining_transcode(now());
                    if !tx_timeout.is_zero() {
                        if let Some(tx_plan) = fallback_constant_transcode {
                            if run(ExportStep::Transcode(tx_plan), tx_timeout)
                                == FfmpegOutcome::Succeeded
                            {
                                return true;
                            }
                        }
                    }
                    let copy_timeout = budget.fallback_copy_timeout(now());
                    !copy_timeout.is_zero()
                        && run(
                            ExportStep::Copy {
                                display_rotation_ccw: None,
                            },
                            copy_timeout,
                        ) == FfmpegOutcome::Succeeded
                }
            }
        }
        VideoExportPlan::SimpleTranscode { .. } | VideoExportPlan::FilterComplex { .. } => {
            let tx_timeout = budget.remaining_transcode(now());
            if !tx_timeout.is_zero()
                && run(ExportStep::Transcode(plan), tx_timeout) == FfmpegOutcome::Succeeded
            {
                return true;
            }
            if !is_copyable {
                return false;
            }
            // Once transcoding fails, times out, or the shared transcode budget is exhausted,
            // go straight to stream copy within the remaining overall recording deadline.
            let copy_timeout = budget.fallback_copy_timeout(now());
            !copy_timeout.is_zero()
                && run(
                    ExportStep::Copy {
                        display_rotation_ccw: None,
                    },
                    copy_timeout,
                ) == FfmpegOutcome::Succeeded
        }
    }
}

struct FfmpegIo<'a> {
    ffmpeg: &'a Path,
    input_fmt: &'a str,
    fps_arg: &'a str,
    input_arg: &'a OsString,
    output_arg: &'a OsString,
    abs_raw: &'a Path,
    mp4_path: &'a Path,
}

fn export_copy(
    io: &FfmpegIo<'_>,
    display_rotation_ccw: Option<i16>,
    timeout: Duration,
) -> FfmpegOutcome {
    let mut cmd = Command::new(io.ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-r",
        io.fps_arg,
        "-f",
        io.input_fmt,
    ]);
    if let Some(ccw) = display_rotation_ccw {
        cmd.args(["-display_rotation:v:0", &ccw.to_string()]);
    }
    cmd.arg("-i")
        .arg(io.input_arg)
        .args(["-c:v", "copy", "-movflags", "+faststart", "-y"])
        .arg(io.output_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_hidden_window(&mut cmd);
    run_ffmpeg_to_mp4(cmd, io.mp4_path, timeout)
}

fn export_transcode(io: &FfmpegIo<'_>, plan: &VideoExportPlan, timeout: Duration) -> FfmpegOutcome {
    let mut script_path: Option<PathBuf> = None;
    let mut cmd = Command::new(io.ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-r",
        io.fps_arg,
        "-f",
        io.input_fmt,
        "-i",
    ])
    .arg(io.input_arg);

    match plan {
        VideoExportPlan::SimpleTranscode { vf } => {
            if let Some(filter) = vf {
                cmd.args(["-vf", filter]);
            }
        }
        VideoExportPlan::FilterComplex { graph } => {
            if graph.len() <= MAX_INLINE_FILTER_GRAPH_BYTES {
                cmd.args(["-filter_complex", graph, "-map", "[out]"]);
            } else {
                let path = io.abs_raw.with_extension("ffgraph");
                if fs::write(&path, graph).is_err() {
                    return FfmpegOutcome::Failed;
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
        }
        VideoExportPlan::Copy { .. } => return FfmpegOutcome::Failed,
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
    ])
    .arg(io.output_arg)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    configure_hidden_window(&mut cmd);

    let outcome = run_ffmpeg_to_mp4(cmd, io.mp4_path, timeout);
    if let Some(path) = script_path {
        let _ = fs::remove_file(path);
    }
    outcome
}

fn configure_hidden_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn run_ffmpeg_to_mp4(mut cmd: Command, mp4_path: &Path, timeout: Duration) -> FfmpegOutcome {
    let Ok(mut child) = cmd.spawn() else {
        return FfmpegOutcome::Failed;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && mp4_path.is_file() {
                    return FfmpegOutcome::Succeeded;
                }
                let _ = fs::remove_file(mp4_path);
                return FfmpegOutcome::Failed;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(mp4_path);
                    return FfmpegOutcome::TimedOut;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(mp4_path);
                return FfmpegOutcome::Failed;
            }
        }
    }
}

#[cfg(test)]
#[path = "video_recording_tests.rs"]
mod tests;
