//! How long after sending an own message can still be recalled.
//!
//! WeChat's reply does not enforce the limit: it answers a recall of an old
//! message with status 0, like any other, and tells nobody. The official client
//! stops offering Recall instead, so an expired message is refused here, before
//! anything is stored or sent.

/// What a limit applies to. The first matching kind counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecallKind {
    /// The account's own pat line.
    Pat,
    /// Every other message.
    Other,
}

/// Seconds after sending during which each kind can be recalled. `None` means
/// the official limit is not established, so the message is not refused.
const LIMITS: &[(RecallKind, Option<i64>)] =
    &[(RecallKind::Pat, Some(120)), (RecallKind::Other, None)];

fn kind(msg: &wechat_profile::Message) -> RecallKind {
    if crate::pats::is_pat(msg) {
        RecallKind::Pat
    } else {
        RecallKind::Other
    }
}

/// Whether an own message is too old to recall at `now` (Unix seconds).
pub(crate) fn expired(msg: &wechat_profile::Message, now: i64) -> bool {
    let kind = kind(msg);
    LIMITS
        .iter()
        .find(|(limited, _)| *limited == kind)
        .and_then(|(_, seconds)| *seconds)
        .is_some_and(|seconds| now.saturating_sub(msg.create_time) > seconds)
}
