use super::*;
use crate::video::{find_ffmpeg, probe_ffmpeg_capabilities};
use std::{cell::Cell, path::PathBuf, thread};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn export_policy_keeps_30s_primary_copy_and_skips_transcode_on_copy_timeout() {
    let t0 = Instant::now();
    let limits = FinishLimits::default();

    // Plain 0° stream copy gets the full 30 s primary copy limit, not the shorter fallback limit.
    let mut seen = Vec::new();
    let ok = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::H264,
            plan: &VideoExportPlan::Copy {
                display_rotation_ccw: None,
            },
            fallback_constant_transcode: None,
            limits,
            any_copyable_remaining: true,
        },
        || None,
        || t0,
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            FfmpegOutcome::Succeeded
        },
    );
    assert!(ok);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, Duration::from_secs(30));

    // Rotated primary copy also gets 30 s; if it times out on slow I/O, do not launch a slower
    // transcode or a second copy.
    let fallback_tx = VideoExportPlan::SimpleTranscode {
        vf: Some("transpose=1".to_string()),
    };
    seen.clear();
    let ok = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::H264,
            plan: &VideoExportPlan::Copy {
                display_rotation_ccw: Some(-90),
            },
            fallback_constant_transcode: Some(&fallback_tx),
            limits,
            any_copyable_remaining: true,
        },
        || None,
        || t0,
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            FfmpegOutcome::TimedOut
        },
    );
    assert!(!ok);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, Duration::from_secs(30));

    // If `-display_rotation` fails (e.g. older FFmpeg), fall back to 30 s per-track transcode
    // while running, then plain copy with the shorter 15 s fallback limit.
    let clock = Cell::new(t0);
    seen.clear();
    let ok = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::H265,
            plan: &VideoExportPlan::Copy {
                display_rotation_ccw: Some(-90),
            },
            fallback_constant_transcode: Some(&fallback_tx),
            limits,
            any_copyable_remaining: true,
        },
        || None,
        || clock.get(),
        |step, timeout| {
            seen.push((format!("{step:?}"), timeout));
            match step {
                ExportStep::Copy {
                    display_rotation_ccw: Some(_),
                } => FfmpegOutcome::Failed,
                ExportStep::Transcode(_) => {
                    clock.set(clock.get() + Duration::from_secs(5));
                    FfmpegOutcome::Failed
                }
                ExportStep::Copy {
                    display_rotation_ccw: None,
                } => FfmpegOutcome::Succeeded,
            }
        },
    );
    assert!(ok);
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].1, Duration::from_secs(30));
    assert_eq!(seen[1].1, Duration::from_secs(30));
    assert_eq!(seen[2].1, Duration::from_secs(15));
}

#[test]
fn jpeg_only_nine_track_recording_gets_per_track_30s_while_running_and_full_budget_at_shutdown() {
    let t0 = Instant::now();
    let limits = FinishLimits::default();
    let jpeg_plan = VideoExportPlan::SimpleTranscode { vf: None };

    // 1. While session keeps running (shutdown = None): all 9 JPEG tracks get their own 30 s,
    //    even when total conversion time exceeds 60 s (9 * 10 s = 90 s).
    let running_clock = Cell::new(t0);
    let mut running_timeouts = Vec::new();
    for _ in 0..9 {
        let ok = execute_export_policy(
            &ExportTarget {
                codec: CallVideoCodec::Jpeg,
                plan: &jpeg_plan,
                fallback_constant_transcode: None,
                limits,
                any_copyable_remaining: false,
            },
            || None,
            || running_clock.get(),
            |step, timeout| {
                assert!(matches!(step, ExportStep::Transcode(_)));
                running_timeouts.push(timeout);
                running_clock.set(running_clock.get() + Duration::from_secs(10));
                FfmpegOutcome::Succeeded
            },
        );
        assert!(ok);
    }
    assert_eq!(running_timeouts, vec![Duration::from_secs(30); 9]);

    // 2. During shutdown (50 s total, 15 s copy reserve): with only JPEG tracks remaining
    //    (any_copyable_remaining = false), tracks use the full 50 s overall deadline (capped at
    //    30 s per track). Five 10 s tracks convert; the remaining four skip FFmpeg immediately.
    let shutdown = RecordingShutdown::new();
    shutdown.begin_shutdown(ShutdownBudget::from_total(
        t0,
        Duration::from_secs(50),
        Duration::from_secs(15),
    ));
    let shutdown_clock = Cell::new(t0);
    let mut shutdown_results = Vec::new();
    let mut shutdown_timeouts = Vec::new();
    for _ in 0..9 {
        let ok = execute_export_policy(
            &ExportTarget {
                codec: CallVideoCodec::Jpeg,
                plan: &jpeg_plan,
                fallback_constant_transcode: None,
                limits,
                any_copyable_remaining: false,
            },
            || shutdown.current(),
            || shutdown_clock.get(),
            |_, timeout| {
                shutdown_timeouts.push(timeout);
                shutdown_clock.set(shutdown_clock.get() + Duration::from_secs(10));
                FfmpegOutcome::Succeeded
            },
        );
        shutdown_results.push(ok);
    }
    assert_eq!(
        shutdown_results,
        vec![true, true, true, true, true, false, false, false, false]
    );
    assert_eq!(
        shutdown_timeouts,
        vec![
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(20),
            Duration::from_secs(10),
        ]
    );
}

#[test]
fn mixed_jpeg_and_h264_shutdown_reserves_copy_window_and_switches_live_mid_export() {
    let t0 = Instant::now();
    let limits = FinishLimits::default();
    let jpeg_plan = VideoExportPlan::SimpleTranscode { vf: None };
    let mixed_plan = VideoExportPlan::FilterComplex {
        graph: "[0:v]null[out]".to_string(),
    };
    let shutdown = RecordingShutdown::new();
    let clock = Cell::new(t0);

    // Track 1 (JPEG) starts while the session is still running (shutdown = None -> 30 s limit),
    // and shutdown starts mid-export at t = 10 s with a 25 s total budget (15 s copy reserve ->
    // 10 s transcode budget ending at t = 20 s, overall ending at t = 35 s).
    let mut track1_timeouts = Vec::new();
    let ok1 = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::Jpeg,
            plan: &jpeg_plan,
            fallback_constant_transcode: None,
            limits,
            any_copyable_remaining: true,
        },
        || shutdown.current(),
        || clock.get(),
        |_, timeout| {
            track1_timeouts.push(timeout);
            shutdown.begin_shutdown(ShutdownBudget::from_total(
                t0 + Duration::from_secs(10),
                Duration::from_secs(25),
                Duration::from_secs(15),
            ));
            // Track 1 finishes right when the new transcode deadline expires at t = 20 s.
            clock.set(t0 + Duration::from_secs(20));
            FfmpegOutcome::TimedOut
        },
    );
    assert!(!ok1);
    assert_eq!(track1_timeouts, vec![Duration::from_secs(30)]);

    // Track 2 (mixed H.264) starts at t = 20 s: shutdown transcode budget is exhausted, so it
    // skips transcoding completely and goes straight to stream copy using the 15 s copy reserve.
    let mut track2_steps = Vec::new();
    let ok2 = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::H264,
            plan: &mixed_plan,
            fallback_constant_transcode: None,
            limits,
            any_copyable_remaining: true,
        },
        || shutdown.current(),
        || clock.get(),
        |step, timeout| {
            track2_steps.push((matches!(step, ExportStep::Transcode(_)), timeout));
            clock.set(clock.get() + Duration::from_secs(3));
            FfmpegOutcome::Succeeded
        },
    );
    assert!(ok2);
    assert_eq!(track2_steps, vec![(false, Duration::from_secs(15))]);

    // Track 3 (trailing JPEG after all H.264 tracks finished -> any_copyable_remaining = false)
    // gets the remaining 12 s up to the 35 s overall deadline.
    let mut track3_steps = Vec::new();
    let ok3 = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::Jpeg,
            plan: &jpeg_plan,
            fallback_constant_transcode: None,
            limits,
            any_copyable_remaining: false,
        },
        || shutdown.current(),
        || clock.get(),
        |step, timeout| {
            track3_steps.push((matches!(step, ExportStep::Transcode(_)), timeout));
            clock.set(clock.get() + Duration::from_secs(12));
            FfmpegOutcome::Succeeded
        },
    );
    assert!(ok3);
    assert_eq!(track3_steps, vec![(true, Duration::from_secs(12))]);

    // Track 4 at t = 35 s (overall deadline reached) spawns nothing so manifest.json is written.
    let mut track4_calls = 0usize;
    let ok4 = execute_export_policy(
        &ExportTarget {
            codec: CallVideoCodec::H264,
            plan: &mixed_plan,
            fallback_constant_transcode: None,
            limits,
            any_copyable_remaining: true,
        },
        || shutdown.current(),
        || clock.get(),
        |_, _| {
            track4_calls += 1;
            FfmpegOutcome::Succeeded
        },
    );
    assert!(!ok4);
    assert_eq!(track4_calls, 0);
}

#[test]
fn run_ffmpeg_to_mp4_switches_to_shutdown_deadline_while_already_running() {
    let Some(ffmpeg) = find_ffmpeg(None) else {
        return;
    };
    if !probe_ffmpeg_capabilities(Some(&ffmpeg)).h264_encode {
        return;
    }
    let dir = temp_dir("wx-rec-live-shutdown");
    let mp4_path = dir.join("live.mp4");
    // Slow synthetic encode that would run well past 500 ms unless interrupted by shutdown.
    let mut cmd = Command::new(&ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=1280x720:r=30:d=120",
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-pix_fmt",
        "yuv420p",
        "-y",
    ])
    .arg(&mp4_path)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());

    let shutdown = RecordingShutdown::new();
    let bg_shutdown = shutdown.clone();
    let trigger = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        bg_shutdown.begin_shutdown(ShutdownBudget::from_total(
            Instant::now(),
            Duration::from_millis(120),
            Duration::ZERO,
        ));
    });

    let started = Instant::now();
    let outcome = run_ffmpeg_to_mp4(cmd, &mp4_path, Duration::from_secs(30), || {
        shutdown.current().map(|sd| sd.overall_deadline)
    });
    let elapsed = started.elapsed();
    trigger.join().unwrap();

    assert_eq!(outcome, FfmpegOutcome::TimedOut);
    assert!(
        elapsed < Duration::from_secs(5),
        "expected live shutdown deadline to interrupt 30 s FFmpeg wait promptly, took {elapsed:?}"
    );
    assert!(
        !mp4_path.exists(),
        "timed-out partial mp4 should be removed"
    );
    let _ = fs::remove_dir_all(&dir);
}
