//! Contact label contracts: the account's labels and a contact's labels.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A label on one contact.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactLabelRef {
    /// Label ID, as in `GET /contact-labels`.
    pub id: u32,
    /// Label name.
    pub name: String,
}
/// One of the account's contact labels (tags), as saved in the profile.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactLabel {
    /// Label ID assigned by WeChat.
    pub id: u32,
    /// Label name.
    pub name: String,
    /// Position in the list WeChat last returned, from 0.
    pub sort_order: i64,
}
/// The name of a label to create, or a label's new name.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeContactLabelName {
    /// Not blank, at most 36 UTF-16 units and none of `、，；,;`. Creating a
    /// label with the name of an existing one returns that label; renaming a
    /// label to another label's name is refused.
    pub name: String,
}
/// The account's contact labels, read from the profile without asking WeChat.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContactLabelList {
    /// Every label, in `sortOrder` order.
    pub items: Vec<NativeContactLabel>,
    /// True while a fetch from WeChat is queued: after the daemon starts, or when a
    /// contact names a label not in this list. It runs once the account is
    /// connected. WeChat doesn't announce label changes made on other devices;
    /// `POST /contact-labels/refresh` fetches them.
    pub refresh_pending: bool,
}
