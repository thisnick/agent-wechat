//! What a projection replay reports about the batches it left held.
//!
//! `projection.blocked` is written once per batch and the event log is
//! trimmed, so the replay result repeats the reason each time.
use serde_json::{json, Value};
use wechat_error::codes;

/// Batches a replay reports with their held commands. Only batches this
/// replay tried are listed; `pendingBatches` counts every unfinished batch.
pub(crate) const HELD_BATCH_REPORT_LIMIT: usize = 20;

/// Pass on an error that holds one command, or end the replay when the account
/// signed out during it: the batch then stays pending for the next sign-in
/// instead of being reported as blocked.
pub(crate) fn unless_signed_out(error: anyhow::Error) -> anyhow::Result<anyhow::Error> {
    if codes::SESSION_SUPERSEDED.is_in(&error) || codes::AUTH_REQUIRED.is_in(&error) {
        return Err(error);
    }
    Ok(error)
}

/// Describe why a command is held, for `projection.blocked` and the replay
/// result. A plain error is reported only when it is an identifier-shaped
/// code; free text could carry account data.
pub(crate) fn held_command(command_id: i32, error: &anyhow::Error) -> Value {
    super::sync_projection::projection_blocker(error).unwrap_or_else(|| {
        let message = error.to_string();
        let code = (!message.is_empty()
            && message.len() <= 64
            && message
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
        .then_some(message);
        json!({"commandId":command_id,"reason":"unsupported_or_unavailable_profile","errorCode":code})
    })
}
