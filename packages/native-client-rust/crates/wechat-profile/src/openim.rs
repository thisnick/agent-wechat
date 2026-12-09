//! WeCom (OpenIM) rows that Linux 4.1.13.26 writes into `contact.db`: WeCom
//! contacts (`local_type` 5 and 6, `extra_buffer` = `OpenIMContactExtData`),
//! WeCom groups (`@im.chatroom`, `local_type` 1 and 2), their removal, and the
//! company labels in `openim_wording`, `openim_appid` and `openim_acct_type`.
//!
//! Linux replaces a WeCom contact's or group's whole row from each record: its
//! converters fill a fresh `Contact`, whose strings are empty and integers
//! zero, and the upsert binds all 22 ORM columns. Nothing is merged field by
//! field. These writers do the same. Both kinds always go to `contact`, never
//! to `stranger` (Linux routes only `@stranger` names there).
//!
//! Not written here: `contact_fts.db`, which Linux also updates on each of
//! these changes (tracked in issue #1092).
use crate::known_tables::check_known_table;
use crate::projection::{apply_row, identity, map_id, ownership, var_out};
use crate::writer::{find_database, open_write};
use crate::{
    AppliedContact, KeyFile, ProfileError, ProfileLocation, RawFields, Result, SqlValue,
    WriteOptions,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

mod details;

/// `contact` text columns other than `id`; a replaced row sets each one.
const TEXT_COLUMNS: [&str; 13] = [
    "username",
    "alias",
    "encrypt_username",
    "remark",
    "remark_quan_pin",
    "remark_pin_yin_initial",
    "nick_name",
    "pin_yin_initial",
    "quan_pin",
    "big_head_url",
    "small_head_url",
    "head_img_md5",
    "description",
];
/// `contact` integer columns; a replaced row sets each one.
const INTEGER_COLUMNS: [&str; 7] = [
    "local_type",
    "flag",
    "delete_flag",
    "verify_flag",
    "chat_room_notify",
    "is_in_chat_room",
    "chat_room_type",
];
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_KEY_BYTES: usize = 1024;
const MAX_EXTRA_BYTES: usize = 1024 * 1024;
const MAX_WORDINGS: usize = 4096;
/// `openim_wording.ext_buffer`: Linux never fills it.
const EMPTY_BLOB: &[u8] = &[];
/// `ContactExtData` field that holds a WeCom group's extension flag.
const GROUP_EXT_FLAG_FIELD: u64 = 10;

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
    /// `contact` rows deleted (0 or 1).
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
/// 400 and CGI 881 replies: `id` from `name2id`, the row's own columns, and
/// every other column reset to `''` or 0. Accepts only `@openim` and
/// `@kefu.openim` names with `local_type` 5 or 6. One `contact.db`
/// transaction; replaying the same row changes nothing and reports
/// `changed: false`.
pub fn apply_openim_contact(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &OpenImContactRow,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    ownership(location, keys, options)?;
    openim_contact_name(&row.username)?;
    if !matches!(row.local_type, 5 | 6) {
        return Err(ProfileError::InvalidMetadata);
    }
    let extra = encode_openim_ext(&row.ext)?;
    replace_contact_row(
        location,
        keys,
        options,
        &row.username,
        &[
            ("local_type", integer(row.local_type)),
            ("flag", integer(row.flag)),
            ("nick_name", text(&row.nick_name)?),
            ("remark", text(&row.remark)?),
            ("big_head_url", text(&row.big_head_url)?),
            ("small_head_url", text(&row.small_head_url)?),
            ("pin_yin_initial", text(&row.pin_yin_initial)?),
            ("quan_pin", text(&row.quan_pin)?),
            ("remark_pin_yin_initial", text(&row.remark_pin_yin_initial)?),
            ("remark_quan_pin", text(&row.remark_quan_pin)?),
            ("extra_buffer", SqlValue::Blob(STANDARD.encode(extra))),
        ],
    )
}

/// Move a WeCom chat in the chat list after a synced pin or unpin, as Linux's
/// command 400 and CGI 881 paths do: `SessionTable.sort_timestamp` becomes
/// `sort_timestamp` when the chat exists and sorts earlier. The pin itself is
/// the contact row's flag bit `0x800`. Returns whether the session changed.
pub fn apply_openim_pin_transition(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    sort_timestamp: u32,
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    identity(username)?;
    if sort_timestamp == 0 {
        return Err(ProfileError::InvalidQuery);
    }
    let db = find_database(location, "session.db")?;
    let mut session = open_write(location, &db, keys, options.allow_plaintext)?;
    check_known_table(&session, "SessionTable")?;
    let tx = session.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE SessionTable SET sort_timestamp=?2 WHERE username=?1 AND COALESCE(sort_timestamp,0)<?2",
        params![username, sort_timestamp],
    )? == 1;
    tx.commit()?;
    Ok(changed)
}

/// Remove one WeCom contact as command 402 does:
///
/// 1. `contact.db`: `DELETE FROM contact WHERE id = ?`, with `id` looked up in
///    `name2id`. The `name2id` row stays, and nothing is deleted when it is
///    missing, as in Linux.
/// 2. `general.db`: `DELETE FROM FMessageTable WHERE user_name_ = ?`.
///
/// Sessions and messages stay. Linux's Moments (SNS) cache clear for the
/// removed user is in memory only and writes nothing to `sns.db`, so there is
/// nothing to do for it here. The two databases commit separately, contact
/// first as in Linux; both deletes are idempotent, so the caller replays the
/// whole call after a partial failure.
pub fn delete_openim_contact(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    options: &WriteOptions,
) -> Result<RemovedOpenImContact> {
    ownership(location, keys, options)?;
    openim_contact_name(username)?;
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    let transaction = connection.transaction()?;
    check_known_table(&transaction, "name2id")?;
    check_known_table(&transaction, "contact")?;
    let id = transaction
        .query_row(
            "SELECT rowid FROM name2id WHERE username=?1",
            [username],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    let contact_rows = match id {
        Some(id) => transaction.execute("DELETE FROM contact WHERE id=?1", [id])?,
        None => 0,
    };
    transaction.commit()?;
    drop(connection);
    let request_rows = crate::contact_requests::delete_contact_requests_of(
        location,
        keys,
        username,
        options.allow_plaintext,
    )?;
    Ok(RemovedOpenImContact {
        contact_rows,
        request_rows,
    })
}

/// Replace one WeCom group's whole `contact` row, as command 403 and CGI 407
/// replies do. `extra_buffer` is a fresh `ContactExtData` holding only field
/// 10 = `ext_flag`; every column the record does not set is reset to `''` or
/// 0. `chat_room` and `chatroom_member` are not written. Accepts only
/// `@im.chatroom` names with `local_type` 1 or 2.
pub fn apply_openim_chatroom(
    location: &ProfileLocation,
    keys: &KeyFile,
    row: &OpenImChatroomRow,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    ownership(location, keys, options)?;
    identity(&row.username)?;
    let room = row
        .username
        .strip_suffix("@im.chatroom")
        .unwrap_or_default();
    if room.is_empty() || !matches!(row.local_type, 1 | 2) {
        return Err(ProfileError::InvalidMetadata);
    }
    // Linux's converter sets field 10 from record field 9 and nothing else.
    // Whether it skips a zero is not established; field 10 is always written.
    let mut extra = Vec::new();
    var_out(GROUP_EXT_FLAG_FIELD << 3, &mut extra);
    var_out(u64::from(row.ext_flag), &mut extra);
    replace_contact_row(
        location,
        keys,
        options,
        &row.username,
        &[
            ("local_type", integer(row.local_type)),
            ("flag", integer(row.flag)),
            ("nick_name", text(&row.nick_name)?),
            ("big_head_url", text(&row.big_head_url)?),
            ("small_head_url", text(&row.small_head_url)?),
            ("pin_yin_initial", text(&row.pin_yin_initial)?),
            ("quan_pin", text(&row.quan_pin)?),
            ("extra_buffer", SqlValue::Blob(STANDARD.encode(extra))),
        ],
    )
}

/// Save one company-label reply (CGI 453) into `openim_wording`,
/// `openim_appid` and `openim_acct_type` in one `contact.db` transaction.
/// Each row is inserted or replaced by its primary key; rows the reply does
/// not name stay. `openim_wording.ext_buffer` is always empty, as in Linux.
/// Replaying the same reply leaves the same rows.
pub fn save_openim_resource(
    location: &ProfileLocation,
    keys: &KeyFile,
    rows: &OpenImResourceRows,
    options: &WriteOptions,
) -> Result<()> {
    ownership(location, keys, options)?;
    if !matches!(rows.lang_id, 1..=3) || rows.app_id.len() > MAX_KEY_BYTES {
        return Err(ProfileError::InvalidMetadata);
    }
    if rows.wordings.len() > MAX_WORDINGS {
        return Err(ProfileError::ResourceLimit);
    }
    for wording in &rows.wordings {
        if wording.wording_id.len() > MAX_KEY_BYTES {
            return Err(ProfileError::InvalidMetadata);
        }
        for value in [&wording.wording, &wording.pinyin, &wording.quan_pin] {
            bounded(value)?;
        }
    }
    for (id, ext_buffer) in rows.app.iter().chain(&rows.account_type) {
        if id.len() > MAX_KEY_BYTES {
            return Err(ProfileError::InvalidMetadata);
        }
        if ext_buffer.len() > MAX_EXTRA_BYTES {
            return Err(ProfileError::ResourceLimit);
        }
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    let transaction = connection.transaction()?;
    for table in ["openim_wording", "openim_appid", "openim_acct_type"] {
        check_known_table(&transaction, table)?;
    }
    {
        let mut statement = transaction.prepare(
            "INSERT INTO openim_wording(lang_id,app_id,wording_id,wording,pinyin,quan_pin,\
             update_time,ext_buffer) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) \
             ON CONFLICT(app_id,lang_id,wording_id) DO UPDATE SET wording=excluded.wording,\
             pinyin=excluded.pinyin,quan_pin=excluded.quan_pin,\
             update_time=excluded.update_time,ext_buffer=excluded.ext_buffer",
        )?;
        for wording in &rows.wordings {
            statement.execute(params![
                rows.lang_id,
                rows.app_id,
                wording.wording_id,
                wording.wording,
                wording.pinyin,
                wording.quan_pin,
                rows.update_time,
                EMPTY_BLOB,
            ])?;
        }
    }
    if let Some((account_type_id, ext_buffer)) = &rows.app {
        transaction.execute(
            "INSERT INTO openim_appid(lang_id,app_id,acct_type_id,update_time,ext_buffer) \
             VALUES(?1,?2,?3,?4,?5) ON CONFLICT(app_id,lang_id) DO UPDATE SET \
             acct_type_id=excluded.acct_type_id,update_time=excluded.update_time,\
             ext_buffer=excluded.ext_buffer",
            params![
                rows.lang_id,
                rows.app_id,
                account_type_id,
                rows.update_time,
                ext_buffer
            ],
        )?;
    }
    if let Some((account_type_id, ext_buffer)) = &rows.account_type {
        transaction.execute(
            "INSERT INTO openim_acct_type(lang_id,acc_type_id,update_time,ext_buffer) \
             VALUES(?1,?2,?3,?4) ON CONFLICT(acc_type_id,lang_id) DO UPDATE SET \
             update_time=excluded.update_time,ext_buffer=excluded.ext_buffer",
            params![rows.lang_id, account_type_id, rows.update_time, ext_buffer],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/// Accept only a WeCom contact name: `<id>@openim` or `<id>@kefu.openim`.
fn openim_contact_name(username: &str) -> Result<()> {
    identity(username)?;
    let local = username
        .strip_suffix("@openim")
        .or_else(|| username.strip_suffix("@kefu.openim"));
    if local.is_some_and(|local| !local.is_empty()) {
        Ok(())
    } else {
        Err(ProfileError::InvalidMetadata)
    }
}

fn bounded(value: &str) -> Result<&str> {
    if value.len() > MAX_TEXT_BYTES {
        Err(ProfileError::ResourceLimit)
    } else {
        Ok(value)
    }
}

fn text(value: &str) -> Result<SqlValue> {
    Ok(SqlValue::Text(bounded(value)?.to_owned()))
}

fn integer(value: u32) -> SqlValue {
    SqlValue::Integer(value.to_string())
}

/// Write `username`'s whole `contact` row: `set`, and `''`, 0 or an empty
/// blob in every other column.
fn replace_contact_row(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    username: &str,
    set: &[(&str, SqlValue)],
) -> Result<AppliedContact> {
    let mut fields: RawFields = TEXT_COLUMNS
        .iter()
        .map(|column| ((*column).to_owned(), SqlValue::Text(String::new())))
        .chain(
            INTEGER_COLUMNS
                .iter()
                .map(|column| ((*column).to_owned(), SqlValue::Integer("0".into()))),
        )
        .collect();
    fields.insert("extra_buffer".into(), SqlValue::Blob(String::new()));
    fields.insert("username".into(), SqlValue::Text(username.to_owned()));
    for (column, value) in set {
        if fields.insert((*column).to_owned(), value.clone()).is_none() {
            return Err(ProfileError::InvalidMetadata);
        }
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    let transaction = connection.transaction()?;
    check_known_table(&transaction, "name2id")?;
    check_known_table(&transaction, "contact")?;
    let id = map_id(&transaction, "name2id", "username", username)?;
    let changed = apply_row(
        &transaction,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &fields,
        true,
    )?;
    transaction.commit()?;
    Ok(AppliedContact {
        local_id: id,
        changed,
    })
}

/// `OpenIMContactExtData` in field order: f1 app_id, f2 desc_wording_id, f3
/// antispam_ticket, f4 custom_info {1 visible, 2 detail}, f5 sex, f7 ext_flag
/// and f9 finder_username. Fields 6 and 8 are never filled from a contact
/// record. Whether Linux's converter marks an empty string or a zero as
/// present is not established, so empty and zero values are left out. A
/// present `custom_info` is written even when both of its fields are empty.
fn encode_openim_ext(ext: &OpenImExtData) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    put_bytes(&mut out, 1, bounded(&ext.app_id)?.as_bytes());
    put_bytes(&mut out, 2, bounded(&ext.desc_wording_id)?.as_bytes());
    put_bytes(&mut out, 3, bounded(&ext.antispam_ticket)?.as_bytes());
    if let Some(info) = &ext.custom_info {
        let mut inner = Vec::new();
        put_varint(&mut inner, 1, info.visible);
        put_bytes(&mut inner, 2, info.detail.as_bytes());
        var_out(4 << 3 | 2, &mut out);
        var_out(inner.len() as u64, &mut out);
        out.extend_from_slice(&inner);
    }
    put_varint(&mut out, 5, ext.sex);
    put_varint(&mut out, 7, ext.ext_flag);
    put_bytes(&mut out, 9, bounded(&ext.finder_username)?.as_bytes());
    if out.len() > MAX_EXTRA_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(out)
}

fn put_varint(out: &mut Vec<u8>, field: u64, value: u32) {
    if value != 0 {
        var_out(field << 3, out);
        var_out(u64::from(value), out);
    }
}

fn put_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    if !value.is_empty() {
        var_out(field << 3 | 2, out);
        var_out(value.len() as u64, out);
        out.extend_from_slice(value);
    }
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

#[cfg(test)]
mod tests;
