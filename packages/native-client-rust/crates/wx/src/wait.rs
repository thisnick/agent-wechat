//! Shared polling helper for daemon operations, media jobs, and message downloads.
use crate::{ctrl_c::CtrlC, encode, outcome::set_exit, Remote};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{io, time::Duration};

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A daemon resource the CLI polls until it settles.
#[derive(Clone, Copy)]
pub enum Polled {
    Send,
    MediaJob,
    Download,
}
impl Polled {
    /// The path segment of the resource's collection.
    fn segment(self) -> &'static str {
        match self {
            Self::Send => "sends",
            Self::MediaJob => "media-jobs",
            Self::Download => "downloads",
        }
    }
    /// The longest wait, in seconds, a caller may ask for.
    fn max_wait(self) -> u64 {
        match self {
            Self::MediaJob | Self::Download => 3600,
            Self::Send => 900,
        }
    }
}

fn is_active_resource(value: &Value) -> bool {
    matches!(
        value["state"].as_str(),
        Some("queued" | "running" | "preparing" | "uploading" | "submitting")
    )
}

pub(crate) fn is_active_operation(op: &Value) -> bool {
    matches!(
        op["state"].as_str(),
        Some(
            "queued"
                | "running"
                | "starting"
                | "submitting"
                | "resuming"
                | "awaiting_scan"
                | "awaiting_approval"
                | "authenticating"
        )
    )
}

pub(crate) fn is_awaiting_contact_sync(op: &Value) -> bool {
    op["state"].as_str() == Some("succeeded")
        && op["result"]["profileProjection"].as_str() == Some("awaiting_contact_sync")
}

/// Polls a daemon resource until it leaves an active state, the wait expires, or Ctrl-C arrives.
pub async fn wait_resource(r: &Remote, value: Value, kind: Polled, wait: u64) -> Result<Value> {
    let (value, interrupted) =
        wait_resource_with(r, value, kind, wait, POLL_INTERVAL, CtrlC::register, |_| {}).await?;
    if interrupted {
        set_exit(130);
    }
    Ok(value)
}

async fn wait_resource_with(
    r: &Remote,
    mut value: Value,
    kind: Polled,
    wait: u64,
    poll_interval: Duration,
    register_ctrl_c: impl FnOnce() -> io::Result<CtrlC>,
    mut on_response: impl FnMut(&Value),
) -> Result<(Value, bool)> {
    let max_wait = kind.max_wait();
    if wait > max_wait {
        bail!("wait must be at most{max_wait}seconds");
    }
    if wait == 0 || !is_active_resource(&value) {
        return Ok((value, false));
    }
    let mut ctrl_c = register_ctrl_c()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(wait);
    while is_active_resource(&value) {
        if ctrl_c.check()? {
            value["clientInterrupted"] = json!(true);
            return Ok((value, true));
        }
        if std::time::Instant::now() >= deadline {
            value["clientWaitExpired"] = json!(true);
            return Ok((value, false));
        }
        tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result?;
                value["clientInterrupted"] = json!(true);
                return Ok((value, true));
            }
            _ = tokio::time::sleep(poll_interval) => {}
        }
        let id = value["id"].as_str().context("resource identity missing")?;
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let request_path = r.path(&format!("{}/{}", kind.segment(), encode(id)))?;
        let next = tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result?;
                value["clientInterrupted"] = json!(true);
                return Ok((value, true));
            }
            next = tokio::time::timeout(remaining, r.get(&request_path)) => next,
        };
        match next {
            Ok(result) => {
                value = result?;
                on_response(&value);
            }
            Err(_) => {
                value["clientWaitExpired"] = json!(true);
                return Ok((value, false));
            }
        }
    }
    Ok((value, false))
}

/// Polls a daemon account operation until it leaves an active state, the wait
/// expires, or Ctrl-C arrives.
pub(crate) async fn wait_operation(r: &Remote, op: Value, wait: u64) -> Result<Value> {
    wait_operation_checked(r, op, wait, |_| Ok(())).await
}

/// Polls a daemon account operation, running `validate` on the initial value
/// and each response, until it leaves an active state, the wait expires, or
/// Ctrl-C arrives.
pub(crate) async fn wait_operation_checked(
    r: &Remote,
    op: Value,
    wait: u64,
    validate: impl Fn(&Value) -> Result<()>,
) -> Result<Value> {
    let (op, interrupted) =
        wait_operation_checked_with(r, op, wait, POLL_INTERVAL, CtrlC::register, validate).await?;
    if interrupted {
        set_exit(130);
    }
    Ok(op)
}

/// Polls a daemon account operation until `still_waiting` returns false, the
/// wait expires, or Ctrl-C arrives.
pub(crate) async fn wait_operation_until(
    r: &Remote,
    op: Value,
    wait: u64,
    still_waiting: impl Fn(&Value) -> bool,
) -> Result<Value> {
    let (op, interrupted) = wait_operation_until_with(
        r,
        op,
        wait,
        POLL_INTERVAL,
        CtrlC::register,
        |_| Ok(()),
        still_waiting,
    )
    .await?;
    if interrupted {
        set_exit(130);
    }
    Ok(op)
}

async fn wait_operation_checked_with(
    r: &Remote,
    op: Value,
    wait: u64,
    poll_interval: Duration,
    register_ctrl_c: impl FnOnce() -> io::Result<CtrlC>,
    validate: impl Fn(&Value) -> Result<()>,
) -> Result<(Value, bool)> {
    wait_operation_until_with(
        r,
        op,
        wait,
        poll_interval,
        register_ctrl_c,
        validate,
        is_active_operation,
    )
    .await
}

async fn wait_operation_until_with(
    r: &Remote,
    mut op: Value,
    wait: u64,
    poll_interval: Duration,
    register_ctrl_c: impl FnOnce() -> io::Result<CtrlC>,
    validate: impl Fn(&Value) -> Result<()>,
    still_waiting: impl Fn(&Value) -> bool,
) -> Result<(Value, bool)> {
    validate(&op)?;
    if wait == 0 {
        return Ok((op, false));
    }
    if wait > 900 {
        bail!("wait must be at most900seconds");
    }
    if !still_waiting(&op) {
        return Ok((op, false));
    }
    let mut ctrl_c = register_ctrl_c()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(wait);
    while still_waiting(&op) {
        if ctrl_c.check()? {
            op["clientInterrupted"] = json!(true);
            return Ok((op, true));
        }
        if std::time::Instant::now() >= deadline {
            op["clientWaitExpired"] = json!(true);
            return Ok((op, false));
        }
        let id = op["id"]
            .as_str()
            .context("operation identity missing")?
            .to_string();
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let next = tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result?;
                op["clientInterrupted"] = json!(true);
                return Ok((op, true));
            }
            next = tokio::time::timeout(remaining, async {
                tokio::time::sleep(poll_interval).await;
                r.get(&r.path(&format!("account-operations/{}", encode(&id)))?)
                    .await
            }) => next,
        };
        match next {
            Ok(result) => {
                op = result.with_context(|| {
                    format!("operation {id} remains owned by the daemon; inspect its status")
                })?;
                validate(&op)?;
            }
            Err(_) => {
                op["clientWaitExpired"] = json!(true);
                return Ok((op, false));
            }
        }
    }
    Ok((op, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctrl_c::simulated_sigint;
    use axum::{routing::get, Json, Router};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    async fn mock_daemon(route: &str, body: Value) -> (Remote, Arc<AtomicUsize>) {
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = requests.clone();
        let app = Router::new().route(
            route,
            get(move || {
                let seen = seen.clone();
                let body = body.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Json(body)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        (remote, requests)
    }

    #[tokio::test]
    async fn wait_operation_sees_sigint_delivered_while_loop_body_runs() {
        let (remote, requests) = mock_daemon(
            "/v1/accounts/synthetic/account-operations/op_1",
            json!({"id": "op_1", "state": "running"}),
        )
        .await;
        let (tx, _) = tokio::sync::broadcast::channel(4);
        let validate_calls = Arc::new(AtomicUsize::new(0));

        let tx_validate = tx.clone();
        let calls_validate = validate_calls.clone();
        let (result, interrupted) = wait_operation_checked_with(
            &remote,
            json!({"id": "op_1", "state": "running"}),
            30,
            Duration::from_millis(1),
            || CtrlC::from_future(simulated_sigint(tx.clone())),
            move |_| {
                let call = calls_validate.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    // Initial validation runs before the listener is registered.
                    assert_eq!(tx_validate.receiver_count(), 0);
                } else if call == 1 {
                    // Inside the loop body after poll #1: the listener must still be alive
                    // so a SIGINT landing here is seen before poll #2 starts.
                    assert_eq!(tx_validate.receiver_count(), 1);
                    assert_eq!(tx_validate.send(()).unwrap(), 1);
                }
                Ok(())
            },
        )
        .await
        .unwrap();

        assert!(interrupted);
        assert_eq!(result["clientInterrupted"], json!(true));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(validate_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn wait_resource_sees_sigint_delivered_while_loop_body_runs() {
        let (remote, requests) = mock_daemon(
            "/v1/accounts/synthetic/media-jobs/job_1",
            json!({"id": "job_1", "state": "uploading"}),
        )
        .await;
        let (tx, _) = tokio::sync::broadcast::channel(4);
        let responses = Arc::new(AtomicUsize::new(0));

        let tx_body = tx.clone();
        let responses_body = responses.clone();
        let (result, interrupted) = wait_resource_with(
            &remote,
            json!({"id": "job_1", "state": "running"}),
            Polled::MediaJob,
            30,
            Duration::from_millis(1),
            || CtrlC::from_future(simulated_sigint(tx.clone())),
            move |value| {
                let count = responses_body.fetch_add(1, Ordering::SeqCst);
                assert_eq!(count, 0);
                assert_eq!(value["state"], "uploading");
                // Deliver SIGINT inside the loop body, after select! #2 returned
                // and before the next iteration's select! #1 begins.
                assert_eq!(tx_body.receiver_count(), 1);
                assert_eq!(tx_body.send(()).unwrap(), 1);
            },
        )
        .await
        .unwrap();

        assert!(interrupted);
        assert_eq!(result["state"], "uploading");
        assert_eq!(result["clientInterrupted"], json!(true));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert_eq!(responses.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn registration_errors_are_returned_and_terminal_states_skip_registration() {
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse("http://127.0.0.1:1/").unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );

        let err = wait_resource_with(
            &remote,
            json!({"id": "job_1", "state": "running"}),
            Polled::MediaJob,
            30,
            Duration::from_millis(1),
            || Err(io::Error::other("ctrl-c unavailable")),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("ctrl-c unavailable"));

        let err = wait_operation_checked_with(
            &remote,
            json!({"id": "op_1", "state": "running"}),
            30,
            Duration::from_millis(1),
            || Err(io::Error::other("ctrl-c unavailable")),
            |_| Ok(()),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("ctrl-c unavailable"));

        // Already-terminal states do not register a Ctrl-C listener at all.
        let mut registered = false;
        let (res, interrupted) = wait_resource_with(
            &remote,
            json!({"id": "job_1", "state": "available"}),
            Polled::MediaJob,
            30,
            Duration::from_millis(1),
            || {
                registered = true;
                Err(io::Error::other("should not register"))
            },
            |_| {},
        )
        .await
        .unwrap();
        assert!(!registered);
        assert!(!interrupted);
        assert_eq!(res["state"], "available");

        let (op, interrupted) = wait_operation_checked_with(
            &remote,
            json!({"id": "op_1", "state": "succeeded"}),
            30,
            Duration::from_millis(1),
            || {
                registered = true;
                Err(io::Error::other("should not register"))
            },
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert!(!registered);
        assert!(!interrupted);
        assert_eq!(op["state"], "succeeded");
    }

    #[tokio::test]
    async fn wait_operation_until_polls_through_awaiting_contact_sync() {
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = requests.clone();
        let app = Router::new().route(
            "/v1/accounts/synthetic/account-operations/op_oa",
            get(move || {
                let n = seen.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Json(json!({
                            "id": "op_oa",
                            "state": "succeeded",
                            "result": { "profileProjection": "awaiting_contact_sync" }
                        }))
                    } else {
                        Json(json!({
                            "id": "op_oa",
                            "state": "succeeded",
                            "result": { "profileProjection": "complete", "relationship": "followed" }
                        }))
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        let (tx, _) = tokio::sync::broadcast::channel::<()>(1);
        let (op, interrupted) = wait_operation_until_with(
            &remote,
            json!({
                "id": "op_oa",
                "state": "succeeded",
                "result": { "profileProjection": "awaiting_contact_sync" }
            }),
            10,
            Duration::from_millis(1),
            || CtrlC::from_future(simulated_sigint(tx.clone())),
            |_| Ok(()),
            |op| is_active_operation(op) || is_awaiting_contact_sync(op),
        )
        .await
        .unwrap();
        assert!(!interrupted);
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        assert_eq!(op["result"]["profileProjection"], "complete");
    }
}
