//! The pinned-message payloads the API returns and takes.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A message pinned at the top of a group for every member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupPin {
    /// Pin ID: the pin's number in this group. Use it to remove the pin.
    pub id: i32,
    /// ID of the pinned message on this daemon. Null when the daemon has no copy it can
    /// read, for example because the message was sent before the account joined.
    pub message_id: Option<String>,
    /// The pinned message's WeChat server ID, an unsigned 64-bit number written in decimal.
    pub server_id: String,
    /// The pinned message's WeChat type; 1 is text.
    pub message_type: i32,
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
    /// ID of a text message in this group's saved history.
    pub message_id: String,
}
