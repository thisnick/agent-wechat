//! Isolated child-process runner for external `wx unsafe pushes listen` and
//! `wx unsafe pushes replay` handlers (never invoked via a shell, strips
//! `AGENT_WECHAT_TOKEN*` by default, bounds stdin+wait under one timeout and
//! Ctrl-C, and terminates the child's entire process group on timeout/cancel).

use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use wechat_core::UnsafePushItem;

pub(crate) enum HandlerOutcome {
    Success,
    Interrupted,
    Failed(String),
}

pub(crate) async fn invoke_handler_cancellable(
    command: &[String],
    account: &str,
    item: &UnsafePushItem,
    raw_bytes: &[u8],
    timeout: Duration,
    inherit_token_env: bool,
    interrupted: Option<&mut crate::ctrl_c::CtrlC>,
) -> HandlerOutcome {
    let mut cmd = tokio::process::Command::new(&command[0]);
    cmd.args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if !inherit_token_env {
        // Strip every AGENT_WECHAT_TOKEN* variable so no scoped or owner bearer
        // token leaks to the external handler unless explicitly opted in.
        for (key, _) in std::env::vars_os() {
            if key
                .to_str()
                .is_some_and(|name| name.starts_with("AGENT_WECHAT_TOKEN"))
            {
                cmd.env_remove(key);
            }
        }
    }
    // Always clear optional WX_* metadata keys before setting only those present
    // on this push so stale values from the parent shell never leak through.
    cmd.env_remove("WX_COMMAND_ID")
        .env_remove("WX_MESSAGE_TYPE")
        .env_remove("WX_APP_MESSAGE_TYPE")
        .env_remove("WX_MESSAGE_ID")
        .env("WX_PUSH_ID", &item.id)
        .env("WX_ACCOUNT_ID", account)
        .env("WX_PUSH_SOURCE", item.source.as_str())
        .env("WX_PUSH_STREAM", &item.stream);
    if let Some(c) = item.command_id {
        cmd.env("WX_COMMAND_ID", c.to_string());
    }
    if let Some(m) = item.message_type {
        cmd.env("WX_MESSAGE_TYPE", m.to_string());
    }
    if let Some(a) = item.app_message_type {
        cmd.env("WX_APP_MESSAGE_TYPE", a.to_string());
    }
    if let Some(mid) = &item.message_id {
        cmd.env("WX_MESSAGE_ID", mid);
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return HandlerOutcome::Failed(format!("spawn failed: {err}")),
    };
    let pid = child.id();
    let pipe = child.stdin.take();

    // Drive stdin write and child wait concurrently under one timeout (and Ctrl-C)
    // so payloads larger than the OS pipe buffer never deadlock when a handler
    // stalls without reading stdin.
    let run_fut = async {
        let write_fut = async move {
            if let Some(mut pipe) = pipe {
                let _ = pipe.write_all(raw_bytes).await;
                let _ = pipe.shutdown().await;
            }
        };
        let wait_fut = child.wait();
        let (_, status_res) = tokio::join!(write_fut, wait_fut);
        status_res
    };

    let waited = match interrupted {
        Some(ctrl_c) => {
            tokio::select! {
                biased;
                _ = ctrl_c => None,
                timed = tokio::time::timeout(timeout, run_fut) => Some(timed),
            }
        }
        None => Some(tokio::time::timeout(timeout, run_fut).await),
    };

    match waited {
        None => {
            kill_child_group(&mut child, pid).await;
            HandlerOutcome::Interrupted
        }
        Some(Ok(Ok(status))) if status.success() => HandlerOutcome::Success,
        Some(Ok(Ok(status))) => match status.code() {
            Some(code) => HandlerOutcome::Failed(format!("exit status {code}")),
            None => HandlerOutcome::Failed("terminated by signal".to_owned()),
        },
        Some(Ok(Err(err))) => HandlerOutcome::Failed(format!("wait failed: {err}")),
        Some(Err(_)) => {
            kill_child_group(&mut child, pid).await;
            HandlerOutcome::Failed(format!("timed out after {}s", timeout.as_secs()))
        }
    }
}

async fn kill_child_group(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0) {
        // SAFETY: `child` was spawned with `process_group(0)` so `-pid` targets
        // only this child's own process group while it is still unwaited.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.kill().await;
    let _ = child.wait().await;
}
