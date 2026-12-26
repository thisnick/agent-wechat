//! FFmpeg export execution, per-track timeouts, and live session-shutdown deadlines for
//! recorded call video tracks.

use super::video_recording::VideoExportPlan;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wechat_call_contracts::call_types::CallVideoCodec;

/// Maximum inline `-filter_complex` string length before writing a temporary script file.
const MAX_INLINE_FILTER_GRAPH_BYTES: usize = 16_384;
/// Per-track timeout for primary stream copy or transcode while the session stays running
/// (matches `main`'s 30 s per-track limit).
pub(super) const FFMPEG_PER_TRACK_TIMEOUT: Duration = Duration::from_secs(30);
/// Shorter per-track timeout for a fallback `-c:v copy` after a failed or timed-out transcode.
pub(super) const FFMPEG_FALLBACK_COPY_TIMEOUT: Duration = Duration::from_secs(15);

/// Shared wall-clock deadlines applied to all video tracks when a session is shutting down.
#[derive(Clone, Copy, Debug)]
pub struct ShutdownBudget {
    pub overall_deadline: Instant,
    pub transcode_deadline: Instant,
}

impl ShutdownBudget {
    /// Build a shared shutdown budget ending at `now + total`, reserving `copy_reserve` (clamped
    /// to `total`) for trailing H.264/H.265 stream copies.
    pub fn from_total(now: Instant, total: Duration, copy_reserve: Duration) -> Self {
        let transcode = total.saturating_sub(copy_reserve);
        Self {
            overall_deadline: now + total,
            transcode_deadline: now + transcode,
        }
    }
}

/// Shared shutdown handle passed to [`super::CallRecorder::finish_with_shutdown`].
///
/// While unset, each track receives its own per-track FFmpeg timeout (matching `main`). Calling
/// [`Self::begin_shutdown`] immediately switches both newly started and already running exports
/// onto one shared overall deadline so `manifest.json` is written before process teardown.
#[derive(Clone, Default, Debug)]
pub struct RecordingShutdown {
    budget: Arc<Mutex<Option<ShutdownBudget>>>,
}

impl RecordingShutdown {
    pub fn new() -> Self {
        Self::default()
    }

    /// Activate a shared shutdown deadline. Repeated calls keep the earlier deadline.
    pub fn begin_shutdown(&self, budget: ShutdownBudget) {
        let mut slot = self.budget.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(match *slot {
            Some(existing) => ShutdownBudget {
                overall_deadline: existing.overall_deadline.min(budget.overall_deadline),
                transcode_deadline: existing.transcode_deadline.min(budget.transcode_deadline),
            },
            None => budget,
        });
    }

    pub(super) fn current(&self) -> Option<ShutdownBudget> {
        *self.budget.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FinishLimits {
    pub(super) per_track_limit: Duration,
    pub(super) fallback_copy_limit: Duration,
}

impl Default for FinishLimits {
    fn default() -> Self {
        Self {
            per_track_limit: FFMPEG_PER_TRACK_TIMEOUT,
            fallback_copy_limit: FFMPEG_FALLBACK_COPY_TIMEOUT,
        }
    }
}

impl FinishLimits {
    fn copy_timeout(
        &self,
        now: Instant,
        primary: bool,
        shutdown: Option<ShutdownBudget>,
    ) -> Duration {
        let limit = if primary {
            self.per_track_limit
        } else {
            self.fallback_copy_limit
        };
        match shutdown {
            Some(sd) => limit.min(sd.overall_deadline.saturating_duration_since(now)),
            None => limit,
        }
    }

    fn transcode_timeout(
        &self,
        now: Instant,
        any_copyable_remaining: bool,
        shutdown: Option<ShutdownBudget>,
    ) -> Duration {
        match shutdown {
            Some(sd) => {
                let cap = if any_copyable_remaining {
                    sd.transcode_deadline.min(sd.overall_deadline)
                } else {
                    sd.overall_deadline
                };
                self.per_track_limit.min(cap.saturating_duration_since(now))
            }
            None => self.per_track_limit,
        }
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

pub(super) struct ExportTarget<'a> {
    pub(super) codec: CallVideoCodec,
    pub(super) plan: &'a VideoExportPlan,
    pub(super) fallback_constant_transcode: Option<&'a VideoExportPlan>,
    pub(super) limits: FinishLimits,
    pub(super) any_copyable_remaining: bool,
}

pub(super) struct FfmpegIo<'a> {
    pub(super) ffmpeg: &'a Path,
    pub(super) input_fmt: &'a str,
    pub(super) fps_arg: &'a str,
    pub(super) input_arg: &'a OsString,
    pub(super) output_arg: &'a OsString,
    pub(super) abs_raw: &'a Path,
    pub(super) mp4_path: &'a Path,
}

pub(super) fn run_export_with_ffmpeg(
    io: &FfmpegIo<'_>,
    target: &ExportTarget<'_>,
    shutdown: &RecordingShutdown,
) -> bool {
    let any_copyable_remaining = target.any_copyable_remaining;
    execute_export_policy(
        target,
        || shutdown.current(),
        Instant::now,
        |step, timeout| match step {
            ExportStep::Copy {
                display_rotation_ccw,
            } => export_copy(io, display_rotation_ccw, timeout, || {
                shutdown.current().map(|sd| sd.overall_deadline)
            }),
            ExportStep::Transcode(tx_plan) => export_transcode(io, tx_plan, timeout, || {
                shutdown.current().map(|sd| {
                    if any_copyable_remaining {
                        sd.transcode_deadline.min(sd.overall_deadline)
                    } else {
                        sd.overall_deadline
                    }
                })
            }),
        },
    )
}

pub(super) fn execute_export_policy(
    target: &ExportTarget<'_>,
    mut shutdown: impl FnMut() -> Option<ShutdownBudget>,
    mut now: impl FnMut() -> Instant,
    mut run: impl FnMut(ExportStep<'_>, Duration) -> FfmpegOutcome,
) -> bool {
    let is_copyable = matches!(target.codec, CallVideoCodec::H264 | CallVideoCodec::H265);
    match target.plan {
        VideoExportPlan::Copy {
            display_rotation_ccw: None,
        } => {
            let timeout = target.limits.copy_timeout(now(), true, shutdown());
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
            let timeout = target.limits.copy_timeout(now(), true, shutdown());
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
                // Older FFmpeg builds (<6.0) may reject `-display_rotation`; fall back to a
                // single-filter transcode while transcode budget remains, then plain stream copy.
                FfmpegOutcome::Failed => {
                    let tx_timeout = target.limits.transcode_timeout(
                        now(),
                        target.any_copyable_remaining,
                        shutdown(),
                    );
                    if !tx_timeout.is_zero() {
                        if let Some(tx_plan) = target.fallback_constant_transcode {
                            if run(ExportStep::Transcode(tx_plan), tx_timeout)
                                == FfmpegOutcome::Succeeded
                            {
                                return true;
                            }
                        }
                    }
                    let copy_timeout = target.limits.copy_timeout(now(), false, shutdown());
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
            let tx_timeout =
                target
                    .limits
                    .transcode_timeout(now(), target.any_copyable_remaining, shutdown());
            if !tx_timeout.is_zero()
                && run(ExportStep::Transcode(target.plan), tx_timeout) == FfmpegOutcome::Succeeded
            {
                return true;
            }
            if !is_copyable {
                return false;
            }
            // Once transcoding fails, times out, or the shutdown transcode budget is exhausted,
            // go straight to stream copy within the remaining shutdown deadline.
            let copy_timeout = target.limits.copy_timeout(now(), false, shutdown());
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

fn export_copy(
    io: &FfmpegIo<'_>,
    display_rotation_ccw: Option<i16>,
    timeout: Duration,
    live_deadline: impl Fn() -> Option<Instant>,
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
    run_ffmpeg_to_mp4(cmd, io.mp4_path, timeout, live_deadline)
}

fn export_transcode(
    io: &FfmpegIo<'_>,
    plan: &VideoExportPlan,
    timeout: Duration,
    live_deadline: impl Fn() -> Option<Instant>,
) -> FfmpegOutcome {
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

    let outcome = run_ffmpeg_to_mp4(cmd, io.mp4_path, timeout, live_deadline);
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

pub(super) fn run_ffmpeg_to_mp4(
    mut cmd: Command,
    mp4_path: &Path,
    timeout: Duration,
    live_deadline: impl Fn() -> Option<Instant>,
) -> FfmpegOutcome {
    let Ok(mut child) = cmd.spawn() else {
        return FfmpegOutcome::Failed;
    };
    let step_deadline = Instant::now() + timeout;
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
                let effective = match live_deadline() {
                    Some(shared) => step_deadline.min(shared),
                    None => step_deadline,
                };
                if Instant::now() >= effective {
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
#[path = "video_export_tests.rs"]
mod tests;
