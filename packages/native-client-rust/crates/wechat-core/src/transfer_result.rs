//! What accepting or refusing a received transfer returns.
use crate::TransferStatus;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How an accept or refuse ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferActionOutcome {
    /// WeChat carried out the action.
    Done,
    /// WeChat refused the action; `errorMessage` says why. Nothing changed.
    Refused,
    /// The transfer was already settled, so nothing was sent; or the reply was
    /// lost and the transfer turned out settled another way.
    Settled,
    /// The action was sent but its reply was lost, and the transfer still
    /// shows as pending. Check the transfer in WeChat on your phone before
    /// trying again.
    Unknown,
}

/// The result of accepting or refusing a received transfer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferActionResult {
    /// The transfer message the action was for.
    pub message_id: String,
    /// How the action ended.
    pub outcome: TransferActionOutcome,
    /// Whether the accept or refuse request was sent to WeChat.
    pub sent: bool,
    /// The transfer's status from WeChat's last answer. Omitted when no status
    /// query was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transfer_status: Option<TransferStatus>,
    /// WeChat's base result code when it refused the action there, for example
    /// a sign-in problem. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_code: Option<i32>,
    /// WeChat's result code for a refused action. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retcode: Option<String>,
    /// WeChat's message for a refused action, in the account's language.
    /// Omitted when WeChat sent none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error_message: Option<String>,
}
