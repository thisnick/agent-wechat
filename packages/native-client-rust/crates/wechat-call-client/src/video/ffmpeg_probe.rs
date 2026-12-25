//! Finding FFmpeg and probing which video encoders and options it has.

use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

/// How long the runs of one probe may take together. They normally take well under a
/// second, but a first start on a busy machine can take several.
const FFMPEG_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long FFmpeg may take to list the cameras.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const FFMPEG_TEXT_TIMEOUT: Duration = Duration::from_secs(3);
/// How many times to start FFmpeg while Linux reports its file busy, and the first wait.
/// The waits double, about 0.6 s in all.
const BUSY_ATTEMPTS: u32 = 8;
const BUSY_FIRST_WAIT: Duration = Duration::from_millis(5);

/// Probed local FFmpeg video codec availability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegVideoCapabilities {
    pub ffmpeg_path: Option<PathBuf>,
    pub h265_encode: bool,
    pub h265_decode: bool,
    pub h264_encode: bool,
    pub h264_decode: bool,
    /// Whether FFmpeg exposes the macOS VideoToolbox HEVC encoder.
    pub hevc_videotoolbox: bool,
    /// Whether FFmpeg exposes the macOS VideoToolbox H.264 encoder.
    pub h264_videotoolbox: bool,
    pub jpeg_encode: bool,
    /// Whether FFmpeg has the `-fps_mode` option, which replaced `-vsync` in 5.1.
    pub fps_mode: bool,
}

/// Locate the `ffmpeg` binary via explicit override, `WX_FFMPEG_BIN`, or `PATH`.
pub fn find_ffmpeg(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(explicit) = override_path {
        if explicit.is_file() {
            return Some(explicit.to_path_buf());
        }
    }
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

/// Probe and cache FFmpeg encoder capabilities for the resolved binary.
pub fn probe_ffmpeg_capabilities(override_path: Option<&Path>) -> FfmpegVideoCapabilities {
    static CACHED: OnceLock<Mutex<BTreeMap<Option<PathBuf>, FfmpegVideoCapabilities>>> =
        OnceLock::new();
    let resolved = find_ffmpeg(override_path);
    let cache = CACHED.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(caps) = guard.get(&resolved) {
            return caps.clone();
        }
    }
    let (probed, complete) = match &resolved {
        Some(ffmpeg) => probe(ffmpeg, FFMPEG_PROBE_TIMEOUT),
        None => (FfmpegVideoCapabilities::default(), true),
    };
    // Only a complete answer is cached. A run that didn't start, was killed at the time
    // limit or failed says little or nothing about FFmpeg's encoders, so the next call
    // asks again.
    if complete {
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 8 {
                guard.clear();
            }
            guard.insert(resolved, probed.clone());
        }
    }
    probed
}

/// Asks FFmpeg for its encoders and options. The flag says whether the answer is complete:
/// every run started and exited with status 0, all within `limit`.
fn probe(ffmpeg: &Path, limit: Duration) -> (FfmpegVideoCapabilities, bool) {
    let deadline = Instant::now() + limit;
    let ask = |args: &[&str]| {
        if Instant::now() < deadline {
            return run_ffmpeg(ffmpeg, args, deadline);
        }
        // Another run would only be killed. What the earlier ones said still counts.
        Some(FfmpegOutput {
            text: String::new(),
            succeeded: false,
        })
    };
    let unknown = FfmpegVideoCapabilities {
        ffmpeg_path: Some(ffmpeg.to_path_buf()),
        ..FfmpegVideoCapabilities::default()
    };
    let Some(encoders) = ask(&["-hide_banner", "-encoders"]) else {
        return (unknown, false);
    };
    let Some(decoders) = ask(&["-hide_banner", "-decoders"]) else {
        return (unknown, false);
    };
    let Some(help) = ask(&["-hide_banner", "-h", "long"]) else {
        return (unknown, false);
    };
    let caps = FfmpegVideoCapabilities {
        h265_encode: has_codec(&encoders.text, "libx265"),
        h265_decode: has_codec(&decoders.text, "hevc"),
        h264_encode: has_codec(&encoders.text, "libx264"),
        h264_decode: has_codec(&decoders.text, "h264"),
        hevc_videotoolbox: has_codec(&encoders.text, "hevc_videotoolbox"),
        h264_videotoolbox: has_codec(&encoders.text, "h264_videotoolbox"),
        jpeg_encode: has_codec(&encoders.text, "mjpeg"),
        fps_mode: help.text.lines().any(|line| line.starts_with("-fps_mode")),
        ..unknown
    };
    (
        caps,
        encoders.succeeded && decoders.succeeded && help.succeeded,
    )
}

/// Runs FFmpeg and returns its stdout and stderr, or `None` if it couldn't be started.
/// Camera listing uses it on macOS and Windows.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) fn run_ffmpeg_text(ffmpeg: &Path, args: &[&str]) -> Option<String> {
    run_ffmpeg(ffmpeg, args, Instant::now() + FFMPEG_TEXT_TIMEOUT).map(|output| output.text)
}

struct FfmpegOutput {
    /// Stdout, then stderr.
    text: String,
    /// FFmpeg exited by itself, with status 0, before the deadline.
    succeeded: bool,
}

fn run_ffmpeg(ffmpeg: &Path, args: &[&str], deadline: Instant) -> Option<FfmpegOutput> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = spawn_unless_busy(&mut cmd).ok()?;
    let read_capped = |stream: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(reader) = stream {
                let _ = reader.take(256 * 1024).read_to_end(&mut out);
            }
            out
        })
    };
    let stdout_handle = read_capped(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let stderr_handle = read_capped(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    let mut combined = String::from_utf8_lossy(&stdout).into_owned();
    if !stderr.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&stderr));
    }
    Some(FfmpegOutput {
        text: combined,
        succeeded,
    })
}

/// Starts `cmd`, retrying for a moment while Linux reports the executable busy
/// (`ETXTBSY`). That happens when a child that another thread forked while the file
/// was still open for writing hasn't reached `exec` yet: a test that has just written
/// a fake FFmpeg, or an installer that has just replaced the real one.
fn spawn_unless_busy(cmd: &mut Command) -> std::io::Result<Child> {
    let mut wait = BUSY_FIRST_WAIT;
    for _ in 1..BUSY_ATTEMPTS {
        match cmd.spawn() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                thread::sleep(wait);
                wait *= 2;
            }
            started => return started,
        }
    }
    cmd.spawn()
}

fn has_codec(listing: &str, name: &str) -> bool {
    listing.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let _flags = parts.next();
        parts.next() == Some(name)
    })
}

#[cfg(test)]
#[path = "ffmpeg_probe_tests.rs"]
mod tests;
