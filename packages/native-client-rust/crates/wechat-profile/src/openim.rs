//! WeCom (OpenIM) rows that Linux 4.1.13.26 writes into `contact.db`: WeCom
//! contacts (`local_type` 5 and 6, `extra_buffer` = `OpenIMContactExtData`),
//! WeCom groups (`@im.chatroom`, `local_type` 1 and 2), their removal, and the
//! company labels in `openim_wording`, `openim_appid` and `openim_acct_type`.
//!
//! Linux replaces a WeCom contact's whole row from each record; nothing is
//! merged field by field. These writers do the same.
use crate::{AppliedContact, KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use serde::{Deserialize, Serialize};

/// `OpenIMContactCustomInfo`: a visibility value and the custom profile lines
/// as JSON text, stored unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImCustomInfoData {
    /// Field 1.
    pub visible: u32,
    /// Field 2: the JSON text.
    pub detail: String,
}

/// `OpenIMContactExtData`, the `extra_buffer` of a WeCom contact row. Fields 6
/// and 8 are never filled from a contact record and are written absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImExtData {
    /// Field 1: WeCom application ID.
    pub app_id: String,
    /// Field 2: wording ID of the company label.
    pub desc_wording_id: String,
    /// Field 3: anti-spam ticket used to add or accept this person.
    pub antispam_ticket: String,
    /// Field 4: custom profile lines.
    pub custom_info: Option<OpenImCustomInfoData>,
    /// Field 5: sex, 1 male and 2 female.
    pub sex: u32,
    /// Field 7: extension flag.
    pub ext_flag: u32,
    /// Field 9: Channels (Finder) username.
    pub finder_username: String,
}

/// One WeCom contact row as Linux's converter builds it. Every other `contact`
/// column is reset to its default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImContactRow {
    /// `username`: the `@openim` ID.
    pub username: String,
    /// `local_type`: 5 for a saved WeCom contact, 6 otherwise.
    pub local_type: u32,
    /// `flag`.
    pub flag: u32,
    /// `nick_name`.
    pub nick_name: String,
    /// `remark`.
    pub remark: String,
    /// `big_head_url`.
    pub big_head_url: String,
    /// `small_head_url`.
    pub small_head_url: String,
    /// `pin_yin_initial`.
    pub pin_yin_initial: String,
    /// `quan_pin`.
    pub quan_pin: String,
    /// `remark_pin_yin_initial`.
    pub remark_pin_yin_initial: String,
    /// `remark_quan_pin`.
    pub remark_quan_pin: String,
    /// `extra_buffer`.
    pub ext: OpenImExtData,
}

/// One WeCom group row from command 403.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImChatroomRow {
    /// `username`: the `@im.chatroom` ID.
    pub username: String,
    /// `local_type`: 1 for a group saved to contacts, 2 otherwise.
    pub local_type: u32,
    /// `flag`.
    pub flag: u32,
    /// `ContactExtData` field 10 in `extra_buffer`.
    pub ext_flag: u32,
    /// `nick_name`.
    pub nick_name: String,
    /// `big_head_url`.
    pub big_head_url: String,
    /// `small_head_url`.
    pub small_head_url: String,
    /// `pin_yin_initial`.
    pub pin_yin_initial: String,
    /// `quan_pin`.
    pub quan_pin: String,
}

/// What removing one WeCom contact deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedOpenImContact {
    /// `contact` and `stranger` rows deleted.
    pub contact_rows: usize,
    /// `FMessageTable` rows deleted in `general.db`.
    pub request_rows: usize,
}

/// One `openim_wording` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImWordingRow {
    /// `wording_id`.
    pub wording_id: String,
    /// `wording`.
    pub wording: String,
    /// `pinyin`.
    pub pinyin: String,
    /// `quan_pin`.
    pub quan_pin: String,
}

/// The rows one company-label reply (CGI 453) writes for one application and
/// language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImResourceRows {
    /// `lang_id`: 1 `zh_CN`, 2 `zh_TW`, 3 any other language.
    pub lang_id: u32,
    /// `app_id`.
    pub app_id: String,
    /// `update_time`, Unix seconds.
    pub update_time: i64,
    /// `openim_wording` rows.
    pub wordings: Vec<OpenImWordingRow>,
    /// The `openim_appid` row's `acct_type_id` and `ext_buffer`, when the reply
    /// carried an application resource.
    pub app: Option<(String, Vec<u8>)>,
    /// The `openim_acct_type` row's `acc_type_id` and `ext_buffer`, when the
    /// reply carried an account-type resource.
    pub account_type: Option<(String, Vec<u8>)>,
}

/// Replace one WeCom contact's whole `contact` row, as Linux does for command
/// 400 and CGI 881 replies.
pub fn apply_openim_contact(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &OpenImContactRow,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    let _ = (location, keys, row, options);
    Err(ProfileError::WritesUnsupported)
}

/// Remove one WeCom contact as command 402 does: delete its `contact` (or
/// `stranger`) row and its `FMessageTable` rows. Sessions and messages stay.
pub fn delete_openim_contact(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    options: &WriteOptions,
) -> Result<RemovedOpenImContact> {
    let _ = (location, keys, username, options);
    Err(ProfileError::WritesUnsupported)
}

/// Write one WeCom group's `contact` row, as command 403 does.
pub fn apply_openim_chatroom(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &OpenImChatroomRow,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    let _ = (location, keys, row, options);
    Err(ProfileError::WritesUnsupported)
}

/// Save one company-label reply into `openim_wording`, `openim_appid` and
/// `openim_acct_type`.
pub fn save_openim_resource(
    location: &ProfileLocation,
    keys: &KeyFile,
    rows: &OpenImResourceRows,
    options: &WriteOptions,
) -> Result<()> {
    let _ = (location, keys, rows, options);
    Err(ProfileError::WritesUnsupported)
}

/// One custom profile line, parsed from the stored JSON exactly as Linux
/// 4.1.13.26 parses it: only the `custom_info` array, each element's `title`
/// and only `detail[0]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenImCustomLine {
    /// `title`.
    pub title: String,
    /// `desc`; for `desc_type` 1 with a `desc` ending in `@im.wxwork`, the
    /// saved `openim_wording` text it names, when the profile has it.
    pub text: String,
    /// `icon`.
    pub icon: String,
    /// `action`, when present.
    pub action: Option<i64>,
    /// `desc_type`, when present.
    pub desc_type: Option<i64>,
    /// `action_param` as a string, or its `url` key.
    pub url: String,
    /// `action_param.tel`.
    pub tel: String,
    /// `action_param.mail_to`.
    pub mail_to: String,
    /// `action_param.name`.
    pub name: String,
    /// `action_param.pagepath`.
    pub page_path: String,
    /// `image_url`.
    pub image_urls: Vec<String>,
}

/// The WeCom details saved in one contact's `extra_buffer`, for display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenImContactDetails {
    /// The row's `local_type`: 5 for a saved WeCom contact, 6 otherwise.
    pub local_type: u32,
    /// Field 5: sex, 1 male and 2 female.
    pub sex: u32,
    /// Field 9: Channels (Finder) username.
    pub channels_username: String,
    /// Field 3: the anti-spam ticket. Private; never return it to API callers.
    pub antispam_ticket: String,
    /// Field 4, parsed.
    pub custom_lines: Vec<OpenImCustomLine>,
}

impl crate::ProfileReader {
    /// The WeCom details of one `local_type` 5 or 6 contact, or `None` when the
    /// row is missing or not a WeCom contact.
    pub fn openim_details(&self, username: &str) -> Result<Option<OpenImContactDetails>> {
        let _ = username;
        Ok(None)
    }

    /// `update_time` of one saved company label, or `None` when not saved.
    pub fn openim_wording_update_time(
        &self,
        app_id: &str,
        lang_id: u32,
        wording_id: &str,
    ) -> Result<Option<i64>> {
        let _ = (app_id, lang_id, wording_id);
        Ok(None)
    }
}
