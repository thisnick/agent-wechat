//! The payloads for managing a group's administrators and join approval.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A group's administrators after a change, read from WeChat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupAdministrators {
    /// IDs of the group's administrators. The owner is not listed unless WeChat lists them too.
    pub administrator_ids: Vec<String>,
}

/// Whether new members of a group need approval from its owner or an administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupJoinApproval {
    /// True when new members need approval, false when they join directly.
    pub required: bool,
}
