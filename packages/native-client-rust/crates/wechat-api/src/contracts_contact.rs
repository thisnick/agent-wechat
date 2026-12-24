//! The contact contract: a contact saved in the account's profile, with its
//! relationship settings, labels and profile details.
use super::*;

/// A contact saved in the account's profile.
#[derive(Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeContact {
    /// Contact ID. It is the same as `username`.
    pub id: String,
    /// The contact's WeChat username.
    pub username: String,
    /// Name to show: the remark if set, else the nickname, else the username.
    pub display_name: Option<String>,
    /// The name the contact chose for themselves. Null when none is saved.
    pub nickname: Option<String>,
    /// Your private name for the contact. Null when none is saved.
    pub remark: Option<String>,
    /// The custom WeChat ID the contact chose, which they can change. Null when none is saved.
    pub alias: Option<String>,
    /// The contact's gender, as their profile shows it: from the saved profile details, or the
    /// saved WeCom details for a WeCom (`@openim`) contact. Null when nothing is saved or the
    /// value is neither male nor female.
    #[serde(default)]
    pub gender: Option<wechat_core::ContactGender>,
    /// Relationship evidence: `friend` when membership is established, `non_contact` when
    /// known flags do not establish membership, or `unknown` when flags are unavailable.
    pub relation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub classification: Option<wechat_core::PeerClassification>,
    /// Current relationship settings, when available for this friend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy: Option<NativeContactPrivacySettings>,
    /// Version to send as `expectedVersion` when changing this contact's privacy
    /// or remark. It changes when the privacy or the relationship changes. A
    /// WeCom contact has one too, for its remark, alongside `privacyUnavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy_version: Option<String>,
    /// True while an accepted relationship edit is awaiting contact sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy_pending: Option<bool>,
    /// True while the contact is being fetched from WeChat: after this account
    /// changed the remark, the private description or the remark image, or after an update the daemon couldn't read. Edits are
    /// still accepted meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remark_pending: Option<bool>,
    /// Why a friend has no `privacy` or `privacyVersion`, so it can't be edited yet:
    /// `contact_privacy_unresolved` (refresh the contact),
    /// `ordinary_contact_required` (no privacy settings for this contact; a
    /// WeCom contact still has a `privacyVersion` for its remark),
    /// `profile_identity_unavailable` or `contact_flags_unresolved`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub privacy_unavailable: Option<String>,
    /// Whether this friend is starred. Absent for anyone who isn't a friend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starred: Option<bool>,
    /// Whether this friend is blocked (on the blacklist). Absent for anyone
    /// who isn't a friend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<bool>,
    /// The contact's labels (tags), in the order the contact's saved list names
    /// them. Empty when none are saved. A label not in the account's label list
    /// (deleted, or not fetched yet) is left out, as the official client does.
    #[serde(default)]
    pub labels: Vec<NativeContactLabelRef>,
    /// Where the contact says they are, as WeChat sent it. Null when not set.
    #[serde(default)]
    pub region: Option<wechat_core::ContactRegion>,
    /// The contact's "What's Up" text. Null when not set.
    #[serde(default)]
    pub signature: Option<String>,
    /// How the contact was added. Null when WeChat sent none.
    #[serde(default)]
    pub source: Option<wechat_core::ContactSource>,
    /// This account's private description of the contact. Null when not set.
    #[serde(default)]
    pub description: Option<String>,
    /// Changes when the contact's private remark image does. Null when the
    /// contact has none. `GET /contacts/{id}/remark-image` returns the image.
    #[serde(default)]
    pub remark_image_revision: Option<String>,
    /// When the contact was added, in RFC 3339. Null when WeChat sent no time.
    #[serde(default)]
    pub added_at: Option<String>,
}
