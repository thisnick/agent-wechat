use super::*;
use serde::Deserialize as _;
use std::sync::atomic::{AtomicI32, Ordering};
static EXIT: AtomicI32 = AtomicI32::new(0);
pub fn set_exit(code: i32) {
    EXIT.store(code, Ordering::Relaxed);
}
pub fn exit() -> i32 {
    EXIT.load(Ordering::Relaxed)
}
#[derive(Debug)]
struct Error {
    exit: i32,
    code: String,
    reason: Option<String>,
    upstream_status: Option<u16>,
    expired: Vec<ExpiredRecall>,
    message: String,
    retryable: Option<bool>,
    next: Vec<String>,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}

/// Structured classification of a CLI failure for exit status, JSON output,
/// and human next-step hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedError {
    pub exit: i32,
    pub code: String,
    pub reason: Option<String>,
    pub upstream_status: Option<u16>,
    /// The messages that made a batch recall fail because they are too old.
    pub expired: Vec<ExpiredRecall>,
    pub message: String,
    pub retryable: bool,
    pub next: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DaemonErrorEnvelope {
    error: Option<DaemonErrorBody>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DaemonErrorBody {
    #[serde(default)]
    code: Option<Value>,
    #[serde(default)]
    reason: Option<Value>,
    #[serde(default)]
    upstream_status: Option<Value>,
    #[serde(default)]
    service_code: Option<Value>,
    /// The pin that `group_pin_limit_reached` is about.
    #[serde(default)]
    pin: Option<Value>,
    #[serde(default)]
    expired: Option<Value>,
}

/// One message of a batch recall that is too old, as the daemon names it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiredRecall {
    pub message_id: String,
    pub limit: String,
}

/// The late messages an error names, or none when any entry has another form.
fn expired_recalls(value: Option<&Value>) -> Vec<ExpiredRecall> {
    let items = value
        .and_then(|value| Vec::<ExpiredRecall>::deserialize(value).ok())
        .unwrap_or_default();
    let valid = items.len() <= 100
        && items.iter().all(|item| {
            !item.message_id.is_empty()
                && item.message_id.len() <= 4096
                && !item.message_id.chars().any(char::is_control)
                && safe_error_token(Some(&json!(item.limit))).is_some()
        });
    if valid {
        items
    } else {
        Vec::new()
    }
}

fn safe_error_token(value: Option<&Value>) -> Option<String> {
    let value = value?.as_str()?;
    let ok = !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    ok.then(|| value.to_owned())
}

fn valid_upstream_status(value: Option<&Value>) -> Option<u16> {
    value?
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .filter(|status| (100..=599).contains(status))
}

/// The daemon's code for a recall that comes too late. It stored and sent nothing.
pub const RECALL_WINDOW_EXPIRED: &str = "recall_window_expired";

/// What the limit of a refused recall means.
fn recall_limit(reason: &str) -> &str {
    match reason {
        "within_2_minutes" => "messages can be recalled within 2 minutes of sending",
        "within_3_hours" => "files can be recalled within 3 hours of sending",
        "within_5_days" => {
            "a file whose upload was stopped can be recalled within 5 days of sending"
        }
        other => other,
    }
}

pub fn failure(exit: i32, code: &str, message: &str) -> anyhow::Error {
    Error {
        exit,
        code: code.into(),
        reason: None,
        upstream_status: None,
        expired: Vec::new(),
        message: message.into(),
        retryable: None,
        next: Vec::new(),
    }
    .into()
}

pub fn failure_with_next(
    exit: i32,
    code: &str,
    message: impl Into<String>,
    retryable: bool,
    next: Vec<String>,
) -> anyhow::Error {
    Error {
        exit,
        code: code.into(),
        reason: None,
        upstream_status: None,
        expired: Vec::new(),
        message: message.into(),
        retryable: Some(retryable),
        next,
    }
    .into()
}

/// Build a structured CLI error from a non-success daemon HTTP response.
pub fn daemon_failure(status: reqwest::StatusCode, body: &Value) -> anyhow::Error {
    let parsed = serde_json::from_value::<DaemonErrorEnvelope>(body.clone())
        .ok()
        .and_then(|envelope| envelope.error);
    let code = safe_error_token(parsed.as_ref().and_then(|err| err.code.as_ref()))
        .unwrap_or_else(|| "request_failed".into());
    let reason = safe_error_token(parsed.as_ref().and_then(|err| err.reason.as_ref()));
    let upstream_status =
        valid_upstream_status(parsed.as_ref().and_then(|err| err.upstream_status.as_ref()));
    let service_code = parsed
        .as_ref()
        .and_then(|err| err.service_code.as_ref())
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok());
    let expired = if code == RECALL_WINDOW_EXPIRED {
        expired_recalls(parsed.as_ref().and_then(|err| err.expired.as_ref()))
    } else {
        Vec::new()
    };
    let exit = daemon_failure_exit(status.as_u16(), &code);
    let message = match (&reason, upstream_status, service_code) {
        _ if !expired.is_empty() => {
            let late = expired
                .iter()
                .map(|late| format!("{} ({})", late.message_id, recall_limit(&late.limit)));
            format!(
                "too late to recall ({status}): {code}; nothing was recalled. Too old: {}",
                late.collect::<Vec<_>>().join(", ")
            )
        }
        (Some(reason), _, _) if code == RECALL_WINDOW_EXPIRED => {
            format!(
                "too late to recall ({status}): {code}: {}",
                recall_limit(reason)
            )
        }
        _ if code == "article_blocked" => "WeChat blocked this page".into(),
        (Some(reason), Some(upstream), _) => {
            format!("daemon request failed ({status}): {code} ({reason}, upstream HTTP {upstream})")
        }
        (Some(reason), None, _) => format!("daemon request failed ({status}): {code} ({reason})"),
        (None, Some(upstream), _) => {
            format!("daemon request failed ({status}): {code} (upstream HTTP {upstream})")
        }
        (None, None, Some(svc)) => {
            format!("daemon request failed ({status}): {code} (service code {svc})")
        }
        (None, None, None) => format!("daemon request failed ({status}): {code}"),
    };
    let message = match parsed.as_ref().and_then(|err| err.pin.as_ref()) {
        Some(pin) => format!("{message}: {}", full_group(pin)),
        None => message,
    };
    let next = match code.as_str() {
        "unsafe_protocol_disabled" => vec![
            "Set schemaVersion = 1 and allowUnsafeProtocol = true in ~/.config/agent-wechat/server/config.toml ($XDG_CONFIG_HOME/agent-wechat/server/config.toml, or the file set by --server-config / AGENT_WECHAT_SERVER_CONFIG) and restart the daemon.".into(),
        ],
        "unsafe_rpc_scope_required" => vec![
            "Create a dedicated token with `wx tokens create <NAME> --accounts <ACCOUNT> --scopes unsafe-rpc` and pass it with --token-file or AGENT_WECHAT_TOKEN.".into(),
        ],
        "unsafe_read_scope_required" => vec![
            "Create a dedicated token with `wx tokens create <NAME> --accounts <ACCOUNT> --scopes unsafe-read` and pass it with --token-file or AGENT_WECHAT_TOKEN.".into(),
        ],
        "unsafe_save_scope_required" => vec![
            "Create a dedicated token with `wx tokens create <NAME> --accounts <ACCOUNT> --scopes unsafe-save` and pass it with --token-file or AGENT_WECHAT_TOKEN.".into(),
        ],
        _ => Vec::new(),
    };
    Error {
        exit,
        code,
        reason,
        upstream_status,
        expired,
        message,
        retryable: None,
        next,
    }
    .into()
}

/// Which pin a full group would lose, on one line.
fn full_group(pin: &Value) -> String {
    let summary: String = pin["summary"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let id = pin["id"].as_u64().unwrap_or_default();
    format!("the group has five pins, and another would replace pin {id} ({summary}). Run it again with --replace-earliest to allow that")
}

pub fn classify(error: &anyhow::Error) -> (i32, String) {
    let described = describe(error);
    (described.exit, described.code)
}

pub fn describe(error: &anyhow::Error) -> ClassifiedError {
    if let Some(hint) = error.downcast_ref::<crate::daemon::HintedError>() {
        let mut described = describe(&hint.source);
        if !described.next.iter().any(|step| step == "wx daemon doctor") {
            described.next.push("wx daemon doctor".into());
        }
        return described;
    }
    if let Some(structured) = error.downcast_ref::<Error>() {
        let message = if error.chain().count() > 1 {
            format!("{error:#}")
        } else {
            structured.message.clone()
        };
        return ClassifiedError {
            exit: structured.exit,
            code: structured.code.clone(),
            reason: structured.reason.clone(),
            upstream_status: structured.upstream_status,
            expired: structured.expired.clone(),
            message,
            retryable: structured.retryable.unwrap_or(structured.exit == 3),
            next: structured.next.clone(),
        };
    }
    if error.downcast_ref::<reqwest::Error>().is_some() {
        return ClassifiedError {
            exit: 3,
            code: "endpoint_unavailable".into(),
            reason: None,
            upstream_status: None,
            expired: Vec::new(),
            message: format!("{error:#}"),
            retryable: true,
            next: Vec::new(),
        };
    }
    let message = error.to_string();
    let full = format!("{error:#}");
    let (exit, code) = if message.contains("unsupported_capability") {
        (9, "unsupported_capability")
    } else if message.contains("needs_login") {
        (5, "needs_login")
    } else if message.contains("account_ambiguous") {
        (2, "account_ambiguous")
    } else if message.contains("account_not_configured") {
        (2, "account_not_configured")
    } else if message.contains("account_not_found") {
        (2, "account_not_found")
    } else if message.contains("account_not_") {
        (2, "account_not_selected")
    } else if error.downcast_ref::<std::io::Error>().is_some()
        || [
            "config",
            "must ",
            "invalid ",
            "select ",
            "choose ",
            "required",
            "conflict",
            "already exists",
            "not found",
        ]
        .iter()
        .any(|s| message.contains(s))
    {
        (2, "invalid_configuration_or_input")
    } else {
        (1, "operation_failed")
    };
    ClassifiedError {
        exit,
        code: code.into(),
        reason: None,
        upstream_status: None,
        expired: Vec::new(),
        message: full,
        retryable: exit == 3,
        next: Vec::new(),
    }
}

/// The exit status of a daemon error response. A change whose outcome is
/// unknown exits like a `needs_review` result (8) and one the server refused
/// like a failed result (9), as does a page WeChat blocked. None of them is
/// retryable, since only exit 3 is.
pub fn daemon_failure_exit(status: u16, code: &str) -> i32 {
    match code {
        _ if status == 401 || status == 403 => 4,
        "auth_required"
        | "needs_login"
        | "not_authenticated"
        | "saved_device_unavailable"
        | "upstream_unavailable" => 5,
        "favorite_change_uncertain"
        | "reminder_uncertain"
        | "text_status_uncertain"
        | "unsafe_rpc_uncertain" => 8,
        "favorite_change_rejected"
        | "reminder_refused"
        | "text_status_rejected"
        | "unsafe_rpc_envelope_rejected"
        | "unsafe_rpc_reply_too_large"
        | "article_blocked" => 9,
        _ if (400..500).contains(&status) => 9,
        _ => 3,
    }
}

pub fn result_exit(value: &Value) -> i32 {
    if value["clientWaitExpired"] == true {
        return 7;
    }
    if value["clientInterrupted"] == true {
        return 130;
    }
    match value["state"].as_str() {
        Some("needs_review" | "unknown") => 8,
        Some("needs_login") => 5,
        Some("approval_required" | "challenge_required") => 6,
        Some(
            "failed" | "rejected" | "cancelled" | "expired" | "unavailable" | "unsupported"
            | "not_found" | "not_cached" | "partial",
        ) => 9,
        _ => 0,
    }
}
pub fn record(value: &Value) {
    if exit() == 0 {
        set_exit(result_exit(value));
    }
}
pub fn json_error(described: &ClassifiedError) -> Value {
    let mut error = json!({
        "code": described.code,
        "message": described.message,
        "retryable": described.retryable,
    });
    if let Some(reason) = &described.reason {
        error["reason"] = json!(reason);
    }
    if let Some(upstream_status) = described.upstream_status {
        error["upstreamStatus"] = json!(upstream_status);
    }
    if !described.expired.is_empty() {
        error["expired"] = json!(described.expired);
    }
    if !described.next.is_empty() {
        error["next"] = json!(described.next);
    }
    if described.exit == 1 && described.code == "operation_failed" {
        error["report"] = json!("wx feedback --json");
    }
    json!({ "error": error })
}
pub fn human_error_hint(described: &ClassifiedError) -> Option<&'static str> {
    (described.exit == 1
        && described.code == "operation_failed"
        && !described
            .next
            .iter()
            .any(|step| step.contains("wx feedback")))
    .then_some("If this looks like a bug, run `wx feedback` to file a bug report.")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uncertain_and_pending_results_are_distinct_from_success() {
        assert_eq!(result_exit(&json!({"state":"queued"})), 0);
        assert_eq!(
            result_exit(&json!({"state":"queued","clientWaitExpired":true})),
            7
        );
        assert_eq!(result_exit(&json!({"state":"needs_review"})), 8);
        assert_eq!(result_exit(&json!({"state":"needs_login"})), 5);
        assert_eq!(result_exit(&json!({"state":"expired"})), 9);
        assert_eq!(result_exit(&json!({"state":"partial"})), 9);
    }
    #[test]
    fn unknown_and_refused_changes_are_not_retryable() {
        for (code, exit) in [
            ("favorite_change_uncertain", 8),
            ("favorite_change_rejected", 9),
            ("reminder_uncertain", 8),
            ("reminder_refused", 9),
            ("text_status_uncertain", 8),
            ("text_status_rejected", 9),
            ("article_blocked", 9),
        ] {
            assert_eq!(daemon_failure_exit(502, code), exit);
            let described = describe(&failure(exit, code, "daemon request failed"));
            assert!(!described.retryable, "{code}");
        }
        assert_eq!(daemon_failure_exit(502, "operation_failed"), 3);
        assert_eq!(daemon_failure_exit(404, "favorite_not_found"), 9);
        assert_eq!(daemon_failure_exit(409, "auth_required"), 5);
        assert_eq!(daemon_failure_exit(403, "forbidden"), 4);
    }
    #[test]
    fn a_blocked_page_is_named_in_plain_words() {
        let error = daemon_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            &json!({"error": {"code": "article_blocked"}}),
        );
        let described = describe(&error);
        assert_eq!(described.message, "WeChat blocked this page");
        assert_eq!(described.code, "article_blocked");
        assert_eq!(described.exit, 9);
        assert!(!described.retryable);
    }
    #[test]
    fn access_and_endpoint_errors_are_separate() {
        assert_eq!(classify(&failure(4, "unauthorized", "access denied")).0, 4);
        assert_eq!(
            classify(&anyhow::anyhow!("account_ambiguous: choose one")).0,
            2
        );
        assert_eq!(
            classify(&anyhow::anyhow!("account_not_configured: none")).1,
            "account_not_configured"
        );
    }
    #[test]
    fn unexpected_operation_failed_errors_include_feedback_report_guidance() {
        let described = describe(&anyhow::anyhow!("unexpected internal state"));
        assert_eq!(
            (described.exit, described.code.as_str()),
            (1, "operation_failed")
        );
        let unexpected = json_error(&described);
        assert_eq!(unexpected["error"]["report"], "wx feedback --json");
        assert_eq!(unexpected["error"]["retryable"], false);
        assert!(unexpected["error"].get("next").is_none());
        assert!(human_error_hint(&described)
            .unwrap()
            .contains("wx feedback"));

        // Exit-1 error with a `next` step (e.g. `wx serve` -> `wx daemon doctor`)
        // preserves `next` alongside `report` without duplicating or contradicting it.
        let mut with_doctor = described.clone();
        with_doctor.next.push("wx daemon doctor".into());
        let with_doctor_json = json_error(&with_doctor);
        assert_eq!(
            with_doctor_json["error"]["next"],
            json!(["wx daemon doctor"])
        );
        assert_eq!(with_doctor_json["error"]["report"], "wx feedback --json");
        assert!(human_error_hint(&with_doctor)
            .unwrap()
            .contains("wx feedback"));

        // Classified errors (including #764 structured errors with `next`) omit
        // the bug-report field and hint.
        let daemon_stopped = describe(&failure_with_next(
            3,
            "daemon_not_running",
            "No wx daemon is listening on 127.0.0.1:6174.",
            true,
            vec!["wx daemon start".into()],
        ));
        let daemon_json = json_error(&daemon_stopped);
        assert_eq!(daemon_json["error"]["next"], json!(["wx daemon start"]));
        assert!(daemon_json["error"].get("report").is_none());
        assert!(human_error_hint(&daemon_stopped).is_none());

        for (classified_exit, classified_code) in [
            (2, "invalid_configuration_or_input"),
            (3, "endpoint_unavailable"),
            (4, "unauthorized"),
            (5, "needs_login"),
            (9, "browser_open_failed"),
        ] {
            let classified = describe(&failure(classified_exit, classified_code, "classified"));
            let payload = json_error(&classified);
            assert!(payload["error"].get("report").is_none());
            assert_eq!(payload["error"]["retryable"], classified_exit == 3);
            assert!(human_error_hint(&classified).is_none());
        }
    }

    #[test]
    fn a_late_recall_says_how_long_messages_can_be_recalled() {
        let refused = |reason: &str| {
            describe(&daemon_failure(
                reqwest::StatusCode::CONFLICT,
                &json!({"error": {"code": "recall_window_expired", "reason": reason}}),
            ))
        };
        let described = refused("within_3_hours");
        assert_eq!(described.exit, 9);
        assert_eq!(described.reason.as_deref(), Some("within_3_hours"));
        assert!(described.message.contains("within 3 hours of sending"));
        let batch = describe(&daemon_failure(
            reqwest::StatusCode::CONFLICT,
            &json!({"error": {"code": "recall_window_expired", "expired": [
                {"messageId": "msg_a", "limit": "within_2_minutes"}]}}),
        ));
        assert_eq!(batch.code, "recall_window_expired");
        assert!(batch.message.contains("msg_a (messages can be recalled"));
        assert_eq!(
            json_error(&batch)["error"]["expired"],
            json!([{"messageId": "msg_a", "limit": "within_2_minutes"}])
        );
        for bad in [
            json!(null),
            json!("msg_a"),
            json!([null]),
            json!([{"messageId": 1, "limit": "within_2_minutes"}]),
            json!([{"messageId": "a\u{1b}[2J", "limit": "within_2_minutes"}]),
            json!([{"messageId": "msg_a", "limit": "Some text"}]),
        ] {
            let other = describe(&daemon_failure(
                reqwest::StatusCode::CONFLICT,
                &json!({"error": {"code": "recall_window_expired", "expired": bad}}),
            ));
            assert_eq!(other.code, "recall_window_expired");
            assert!(other.expired.is_empty());
        }
        assert!(refused("within_5_days")
            .message
            .contains("within 5 days of sending"));
        assert!(refused("within_2_minutes")
            .message
            .contains("within 2 minutes of sending"));
    }

    #[test]
    fn daemon_failure_surfaces_safe_reason_and_upstream_status() {
        let http_err = daemon_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            &json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "http_status",
                    "upstreamStatus": 404,
                }
            }),
        );
        let described = describe(&http_err);
        assert_eq!(described.exit, 3);
        assert_eq!(described.code, "article_unavailable");
        assert_eq!(described.reason.as_deref(), Some("http_status"));
        assert_eq!(described.upstream_status, Some(404));
        assert_eq!(
            described.message,
            "daemon request failed (502 Bad Gateway): article_unavailable (http_status, upstream HTTP 404)"
        );
        assert_eq!(
            json_error(&described),
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "http_status",
                    "upstreamStatus": 404,
                    "message": "daemon request failed (502 Bad Gateway): article_unavailable (http_status, upstream HTTP 404)",
                    "retryable": true,
                }
            })
        );

        let timeout_err = daemon_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            &json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "timeout",
                }
            }),
        );
        let described = describe(&timeout_err);
        assert_eq!(described.reason.as_deref(), Some("timeout"));
        assert_eq!(described.upstream_status, None);
        assert_eq!(
            described.message,
            "daemon request failed (502 Bad Gateway): article_unavailable (timeout)"
        );
        assert!(json_error(&described)["error"]
            .get("upstreamStatus")
            .is_none());

        // Unsafe reason text and out-of-range statuses are dropped instead of echoed.
        let unsafe_err = daemon_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            &json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "https://mp.weixin.qq.com/s?key=signed-secret",
                    "upstreamStatus": 999,
                }
            }),
        );
        let described = describe(&unsafe_err);
        assert_eq!(described.code, "article_unavailable");
        assert_eq!(described.reason, None);
        assert_eq!(described.upstream_status, None);
        assert!(!described.message.contains("secret"));
        assert_eq!(
            described.message,
            "daemon request failed (502 Bad Gateway): article_unavailable"
        );

        // Invalid field types in one optional field must not drop valid sibling fields.
        let malformed_status = daemon_failure(
            reqwest::StatusCode::BAD_GATEWAY,
            &json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "http_status",
                    "upstreamStatus": "404",
                }
            }),
        );
        let described = describe(&malformed_status);
        assert_eq!(described.code, "article_unavailable");
        assert_eq!(described.reason.as_deref(), Some("http_status"));
        assert_eq!(described.upstream_status, None);
    }
}
