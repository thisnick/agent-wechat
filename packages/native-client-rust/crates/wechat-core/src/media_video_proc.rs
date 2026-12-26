//! Bounded FFmpeg/FFprobe process execution with cancellation, timeout,
//! output-size and report-size guards.
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use wechat_error::codes;

pub(super) const OUTPUT_LIMIT: usize = wechat_protocol::media::MAX_NATIVE_UPLOAD_BYTES;
pub(super) const REPORT_LIMIT: usize = 65_536;
const STDERR_LIMIT: usize = 16_384;
const IGNORED_STDERR_LIMIT: usize = 4 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn read_pipe(
    mut pipe: impl Read,
    limit: usize,
    overflow: Arc<AtomicBool>,
) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            return Ok(result);
        }
        if count > limit.saturating_sub(result.len()) {
            overflow.store(true, Ordering::Relaxed);
            bail!(codes::MEDIA_ENCODER_REPORT_LIMIT);
        }
        result.extend_from_slice(&buffer[..count]);
    }
}

/// Drain stderr without retaining bytes, reporting whether any error text was
/// written while still stopping unbounded log floods.
fn drain_pipe(mut pipe: impl Read, limit: usize, overflow: Arc<AtomicBool>) -> Result<bool> {
    let mut seen = 0usize;
    let mut buffer = [0; 4096];
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            return Ok(seen > 0);
        }
        if count > limit.saturating_sub(seen) {
            overflow.store(true, Ordering::Relaxed);
            bail!(codes::MEDIA_ENCODER_REPORT_LIMIT);
        }
        seen += count;
    }
}

fn check_output_limit(path: &Path, output_limit: usize) -> Result<()> {
    match std::fs::metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.len() <= output_limit as u64,
                codes::MEDIA_ENCODER_OUTPUT_LIMIT
            );
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug)]
pub(super) struct RunOutput {
    pub(super) stdout: Vec<u8>,
    pub(super) had_stderr: bool,
}

/// What an error message from a command that succeeded means. A flood of them
/// stops the command either way.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reports {
    Refused,
    Ignored,
}

pub(super) fn run(
    command: Command,
    output: Option<&Path>,
    reports: Reports,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<RunOutput> {
    run_with_limit(command, output, OUTPUT_LIMIT, reports, deadline, cancelled)
}

pub(super) fn run_with_limit(
    mut command: Command,
    output: Option<&Path>,
    output_limit: usize,
    reports: Reports,
    deadline: Instant,
    cancelled: &mut impl FnMut() -> Result<()>,
) -> Result<RunOutput> {
    cancelled()?;
    ensure!(Instant::now() < deadline, codes::MEDIA_ENCODER_TIMEOUT);
    let mut child = OwnedChild(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| anyhow::anyhow!(codes::MEDIA_ENCODER_UNAVAILABLE))?,
    );
    let stdout = child.0.stdout.take().context(codes::MEDIA_ENCODER_FAILED)?;
    let stderr = child.0.stderr.take().context(codes::MEDIA_ENCODER_FAILED)?;
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout_overflow = overflow.clone();
    let stderr_overflow = overflow.clone();
    let stdout = thread::spawn(move || read_pipe(stdout, REPORT_LIMIT, stdout_overflow));
    let stderr_limit = match reports {
        Reports::Refused => STDERR_LIMIT,
        Reports::Ignored => IGNORED_STDERR_LIMIT,
    };
    let stderr = thread::spawn(move || drain_pipe(stderr, stderr_limit, stderr_overflow));
    let status = (|| -> Result<()> {
        loop {
            cancelled()?;
            ensure!(Instant::now() < deadline, codes::MEDIA_ENCODER_TIMEOUT);
            ensure!(
                !overflow.load(Ordering::Relaxed),
                codes::MEDIA_ENCODER_REPORT_LIMIT
            );
            if let Some(path) = output {
                check_output_limit(path, output_limit)?;
            }
            if let Some(status) = child.0.try_wait()? {
                ensure!(status.success(), codes::MEDIA_ENCODER_FAILED);
                // Re-check after exit so bytes flushed after the previous poll
                // cannot slip past the output limit.
                if let Some(path) = output {
                    check_output_limit(path, output_limit)?;
                }
                return Ok(());
            }
            thread::sleep(POLL_INTERVAL);
        }
    })();
    // Kill and reap before joining pipe readers on every failure path.
    drop(child);
    let stdout = stdout
        .join()
        .map_err(|_| anyhow::anyhow!(codes::MEDIA_ENCODER_FAILED))?;
    let stderr = stderr
        .join()
        .map_err(|_| anyhow::anyhow!(codes::MEDIA_ENCODER_FAILED))?;
    status?;
    let bytes = stdout?;
    let had_stderr = stderr?;
    ensure!(
        !had_stderr || reports == Reports::Ignored,
        codes::MEDIA_ENCODER_FAILED
    );
    cancelled()?;
    Ok(RunOutput {
        stdout: bytes,
        had_stderr,
    })
}
