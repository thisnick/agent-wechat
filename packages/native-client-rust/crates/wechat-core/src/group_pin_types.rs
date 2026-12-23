//! The pinned-message payloads the API returns and takes.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A message pinned at the top of a group for every member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupPin {
    /// Pin ID: the pin's number in this group. A later pin has a higher number. Use it to remove
    /// the pin.
    pub id: u32,
    /// ID of the pinned message on this daemon. Null when the daemon has no copy it can
    /// read, for example because the message was sent before the account joined.
    pub message_id: Option<String>,
    /// The pinned message's WeChat server ID, an unsigned 64-bit number written in decimal.
    pub server_id: String,
    /// The pinned message's WeChat type; 1 is text and 49 is every application message, such as a
    /// link or a file.
    pub message_type: u32,
    /// The text WeChat shows for the pin.
    pub summary: String,
    /// ID of the member who sent the message. Null when WeChat doesn't name them.
    pub sender_id: Option<String>,
    /// ID of the member who pinned it.
    pub pinned_by_id: String,
}

/// The messages pinned in a group, in the order WeChat lists them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupPinList {
    /// One entry for each pinned message. Empty when nothing is pinned.
    pub items: Vec<GroupPin>,
}

/// The message to pin in a group.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupPinRequest {
    /// ID of a message in this group's saved history.
    pub message_id: String,
    /// A group holds at most five pins. When true, a message pinned in a full group replaces the
    /// earliest pin. When false or omitted, that is refused with `group_pin_limit_reached`, whose
    /// `pin` is the one that would be replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replace_earliest: Option<bool>,
}

/// The group already holds five pins, so pinning another message would replace
/// the earliest one, which the request didn't allow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupPinLimit {
    /// The pin that would be replaced.
    pub earliest: GroupPin,
}

impl std::fmt::Display for GroupPinLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        wechat_error::codes::GROUP_PIN_LIMIT_REACHED.fmt(f)
    }
}

impl std::error::Error for GroupPinLimit {}
