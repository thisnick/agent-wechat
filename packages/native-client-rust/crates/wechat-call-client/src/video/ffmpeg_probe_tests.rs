use super::*;

/// Lists libx264 and exits 0.
#[cfg(unix)]
const LISTS_LIBX264: &str = "#!/bin/sh\nprintf ' V..... libx264\\n'\n";

/// A fake FFmpeg in a folder of its own, removed on drop.
#[cfg(unix)]
struct FakeFfmpeg {
    dir: PathBuf,
    bin: PathBuf,
}

#[cfg(unix)]
impl FakeFfmpeg {
    fn new(name: &str, script: &str, mode: u32) -> Self {
        let dir =
            std::env::temp_dir().join(format!("wx-ffmpeg-probe-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = Self {
            bin: dir.join("ffmpeg"),
            dir,
        };
        fake.write(script, mode);
        fake
    }

    fn write(&self, script: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&self.bin, script).unwrap();
        std::fs::set_permissions(&self.bin, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for FakeFfmpeg {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A probe that couldn't start FFmpeg used to be cached as "no encoders", so one
/// failed start hid every encoder until the process restarted. That made the fake
/// FFmpeg tests in `video.rs` fail with "ffmpeg has no available H264 encoder"
/// whenever their first start of a newly written script hit `ETXTBSY`.
#[cfg(unix)]
#[test]
fn a_probe_that_cannot_start_ffmpeg_is_not_cached() {
    let fake = FakeFfmpeg::new("not-started", LISTS_LIBX264, 0o644);
    let failed = probe_ffmpeg_capabilities(Some(&fake.bin));
    assert_eq!(failed.ffmpeg_path.as_deref(), Some(fake.bin.as_path()));
    assert!(!failed.h264_encode);

    fake.write(LISTS_LIBX264, 0o755);
    assert!(probe_ffmpeg_capabilities(Some(&fake.bin)).h264_encode);
}

/// A run that exits with an error, like one killed at the time limit, may have cut the
/// listing short. Its answer serves that call only.
#[cfg(unix)]
#[test]
fn a_probe_where_ffmpeg_fails_serves_that_call_only() {
    let failing = "#!/bin/sh\nprintf ' V..... libx264\\n'\nexit 1\n";
    let fake = FakeFfmpeg::new("failed-run", failing, 0o755);
    assert!(probe_ffmpeg_capabilities(Some(&fake.bin)).h264_encode);

    fake.write("#!/bin/sh\nexit 0\n", 0o755);
    assert!(!probe_ffmpeg_capabilities(Some(&fake.bin)).h264_encode);
}

/// The runs of a probe share one time limit. Here the second one uses it up: the third
/// isn't started, and the encoders the first one listed still count.
#[cfg(unix)]
#[test]
fn a_probe_that_runs_out_of_time_keeps_what_it_already_read() {
    let script = concat!(
        "#!/bin/sh\n",
        "echo \"$*\" >> \"$0.starts\"\n",
        "case \"$*\" in *-encoders*) printf ' V..... libx265\\n'; exit 0;; esac\n",
        "exec sleep 60\n",
    );
    let fake = FakeFfmpeg::new("out-of-time", script, 0o755);
    let (caps, complete) = probe(&fake.bin, Duration::from_secs(1));
    assert!(!complete);
    let starts = std::fs::read_to_string(fake.dir.join("ffmpeg.starts")).unwrap_or_default();
    assert!(!starts.contains("-h long"), "{starts}");
    // On a very busy machine the first run alone can use up the time.
    if starts.contains("-decoders") {
        assert!(caps.h265_encode);
    }
}

/// Linux refuses to run a file that is open for writing. A start that hits it retries,
/// gives up with the same error if the file stays busy, and succeeds once it is free.
#[cfg(target_os = "linux")]
#[test]
fn a_busy_ffmpeg_starts_once_it_is_no_longer_open_for_writing() {
    let fake = FakeFfmpeg::new("busy", LISTS_LIBX264, 0o755);
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .open(&fake.bin)
        .unwrap();
    match Command::new(&fake.bin).spawn() {
        Err(error) => {
            assert_eq!(error.kind(), std::io::ErrorKind::ExecutableFileBusy);
            let retried = spawn_unless_busy(&mut Command::new(&fake.bin)).err();
            assert_eq!(
                retried.map(|error| error.kind()),
                Some(std::io::ErrorKind::ExecutableFileBusy)
            );
        }
        // This kernel runs files that are open for writing, so nothing can be busy.
        Ok(mut child) => {
            child.wait().unwrap();
        }
    }
    drop(writer);
    let mut child = spawn_unless_busy(Command::new(&fake.bin).stdout(Stdio::null())).unwrap();
    assert!(child.wait().unwrap().success());
}
