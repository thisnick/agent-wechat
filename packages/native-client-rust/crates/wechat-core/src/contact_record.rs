//! ModContact records (sync commands 2 and 17, and contact lookups) saved as
//! the official Linux 4.1.13.26 client saves them (`ConvertModContactToContact`
//! and `HandleRespContact`): every `contact` column and the whole
//! `extra_buffer` are rebuilt from the record. A field the record lacks gets
//! its empty value. The record's field controls (field 89) can keep saved
//! values; `wechat_profile::apply_contact_record` applies them. A WeCom
//! (`@openim`) record replaces the columns only.
use super::*;
use wechat_profile::{
    AppliedContact, ContactExtField, ContactFieldControl, ContactRecordProjection, KeyFile,
    ProfileLocation, RawFields, SqlValue, WriteOptions,
};
use wechat_protocol::{protobuf as p, ContactRecord};

/// ModContact field holding the flag mask (`BitMask`).
const FLAG_MASK: u32 = 7;
/// ModContact field holding the flag values (`BitVal`).
const FLAG_VALUE: u32 = 8;

/// `ContactExtData` fields Linux always writes, from 32-bit unsigned ModContact
/// fields: (extra field, ModContact field).
const UINT_FIELDS: [(u32, u32); 13] = [
    (3, 13),
    (8, 27),
    (10, FLAG_MASK),
    (11, 9),
    (12, 86),
    (16, 18),
    (17, 22),
    (18, 23),
    (22, 33),
    (2, 5),
    (19, 26),
    (23, 34),
    (24, 35),
];
/// Of [`UINT_FIELDS`], the extra fields Linux declares as `int32`: a negative
/// value is written sign-extended.
const INT32_FIELDS: [u32; 4] = [2, 19, 23, 24];
/// `ContactExtData` fields Linux always writes, from ModContact text fields:
/// (extra field, ModContact field).
const TEXT_FIELDS: [(u32, u32); 17] = [
    (4, 21),
    (5, 38),
    (6, 19),
    (7, 20),
    (9, 25),
    (15, 16),
    (20, 28),
    (21, 32),
    (25, 36),
    (26, 29),
    (28, 46),
    (29, 47),
    (30, 61),
    (31, 48),
    (32, 49),
    (34, 54),
    (35, 60),
];
/// `ContactExtData` fields copied only when the record has the field:
/// (extra field, ModContact field).
const PRESENT_FIELDS: [(u32, u32); 1] = [(14, 62)];

/// Columns from nested `SKBuiltinString` fields (field 1 holds the text).
const NAME_COLUMNS: [(u32, &str); 6] = [
    (2, "nick_name"),
    (3, "pin_yin_initial"),
    (4, "quan_pin"),
    (10, "remark"),
    (11, "remark_pin_yin_initial"),
    (12, "remark_quan_pin"),
];
/// Columns from plain text fields.
const TEXT_COLUMNS: [(u32, &str); 6] = [
    (30, "alias"),
    (39, "big_head_url"),
    (40, "small_head_url"),
    (44, "head_img_md5"),
    (45, "encrypt_username"),
    (59, "description"),
];
/// Columns from 32-bit unsigned fields.
const UINT_COLUMNS: [(u32, &str); 5] = [
    (24, "verify_flag"),
    (58, "delete_flag"),
    (17, "chat_room_notify"),
    (85, "is_in_chat_room"),
    (56, "chat_room_type"),
];

/// A varint field as the official client's protobuf parser reads it: the
/// last occurrence wins, and one with another wire type is an unknown field,
/// so the field reads as absent.
fn varint(fields: &[p::Field], number: u32) -> Option<u64> {
    fields.iter().rev().find_map(|field| match &field.value {
        p::Value::Varint(value) if field.number == number => Some(*value),
        _ => None,
    })
}

/// A length-delimited field, read like [`varint`].
fn data(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields.iter().rev().find_map(|field| match &field.value {
        p::Value::Bytes(value) if field.number == number => Some(value.as_slice()),
        _ => None,
    })
}

/// A text column's value. Bytes that aren't UTF-8 are stored as received,
/// as Linux stores them.
fn text(bytes: &[u8]) -> SqlValue {
    match std::str::from_utf8(bytes) {
        Ok(text) => SqlValue::Text(text.to_owned()),
        Err(_) => SqlValue::TextBytes(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            bytes,
        )),
    }
}

fn integer(value: impl ToString) -> SqlValue {
    SqlValue::Integer(value.to_string())
}

/// The flag column a record sets: mask & value, with bit 1 added for the
/// account itself (`MergeAccountInfoToSelfContact`).
fn flag(fields: &[p::Field], own: bool) -> u32 {
    let flag =
        (varint(fields, FLAG_MASK).unwrap_or(0) & varint(fields, FLAG_VALUE).unwrap_or(0)) as u32;
    if own {
        flag | 1
    } else {
        flag
    }
}

/// The contact type Linux derives from the record's flag bits and username:
/// bit 1 friend (5 for OpenIM), bit 2 group (4 for `@stranger`), bit 4
/// stranger; otherwise 6 for OpenIM, 4 for `@stranger`, 1 for the account
/// itself and 0 for anything else.
fn local_type(username: &str, flag: u32, own: bool) -> i64 {
    let openim = username.ends_with("@openim");
    let stranger = username.ends_with("@stranger");
    if flag & 1 != 0 {
        if openim {
            5
        } else {
            1
        }
    } else if flag & 2 != 0 {
        if stranger {
            4
        } else {
            2
        }
    } else if flag & 4 != 0 {
        3
    } else if openim {
        6
    } else if stranger {
        4
    } else {
        i64::from(own)
    }
}

/// Every column a record sets, except `id`, `username` and `extra_buffer`.
fn record_columns(record: &ContactRecord, fields: &[p::Field], own: bool) -> Result<RawFields> {
    let mut out = RawFields::new();
    for (number, column) in NAME_COLUMNS {
        let value = match data(fields, number) {
            Some(nested) => p::decode(nested)
                .map(|nested| data(&nested, 1).unwrap_or_default().to_vec())
                .context(codes::INVALID_CONTACT_RECORD)?,
            None => Vec::new(),
        };
        out.insert(column.into(), text(&value));
    }
    for (number, column) in TEXT_COLUMNS {
        out.insert(
            column.into(),
            text(data(fields, number).unwrap_or_default()),
        );
    }
    for (number, column) in UINT_COLUMNS {
        out.insert(
            column.into(),
            integer(varint(fields, number).unwrap_or(0) as u32),
        );
    }
    let flag = flag(fields, own);
    out.insert("flag".into(), integer(flag));
    out.insert(
        "local_type".into(),
        integer(local_type(&record.username, flag, own)),
    );
    Ok(out)
}

/// The `ContactExtData` fields a record sets, without field 43 and the
/// business fields.
fn record_extra(fields: &[p::Field]) -> Result<Vec<ContactExtField>> {
    let mut out = Vec::new();
    for (number, source) in UINT_FIELDS {
        let value = varint(fields, source).unwrap_or(0) as u32;
        let value = if INT32_FIELDS.contains(&number) {
            i64::from(value as i32) as u64
        } else {
            u64::from(value)
        };
        out.push(ContactExtField::varint(number, value));
    }
    for (number, source) in TEXT_FIELDS {
        let value = data(fields, source).unwrap_or_default().to_vec();
        out.push(ContactExtField::bytes(number, value));
    }
    for (number, source) in PRESENT_FIELDS {
        if let Some(value) = data(fields, source) {
            out.push(ContactExtField::bytes(number, value.to_vec()));
        }
    }
    // Additional contacts (33) keep only the list's entries (field 1): the
    // official client saved a received {1: "", 2: 0, 3: 0} as {1: ""}.
    if let Some(list) = data(fields, 50) {
        let list = p::decode(list).context(codes::INVALID_CONTACT_RECORD)?;
        let entries = list
            .iter()
            .filter_map(|field| match &field.value {
                p::Value::Bytes(entry) if field.number == 1 => Some(p::bytes(1, entry)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .concat();
        out.push(ContactExtField::bytes(33, entries));
    }
    // Moments details (37) only when present and not empty.
    if let Some(value) = data(fields, 37).filter(|value| !value.is_empty()) {
        out.push(ContactExtField::bytes(27, value.to_vec()));
    }
    if let Some(nested) = data(fields, 84) {
        let nested = p::decode(nested).context(codes::INVALID_CONTACT_RECORD)?;
        let value = data(&nested, 1).unwrap_or_default().to_vec();
        out.push(ContactExtField::bytes(36, value));
    }
    let mask = varint(fields, 82).unwrap_or(0);
    out.push(ContactExtField::varint(
        37,
        u64::from((mask & varint(fields, 83).unwrap_or(0)) as u32),
    ));
    out.push(ContactExtField::varint(38, u64::from(mask as u32)));
    if let Some(added) = varint(fields, 87) {
        out.push(ContactExtField::varint(41, u64::from(added as u32)));
    }
    Ok(out)
}

/// A record's field controls, as the profile writer takes them. `None` when
/// the record has none.
fn record_controls(record: &ContactRecord) -> Result<Option<Vec<ContactFieldControl>>> {
    Ok(
        wechat_protocol::contact_fields::contact_field_controls(&record.raw)?.map(|controls| {
            controls
                .into_iter()
                .map(|control| {
                    ContactFieldControl::new(
                        control.group_id,
                        control.version,
                        control.fields,
                        control.raw,
                    )
                })
                .collect()
        }),
    )
}

/// The official code path a record takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordPath {
    /// `HandleRespContact`: sync commands 2 and 17 and contact lookups (CGI
    /// 182). The record's field controls apply.
    Contacts,
    /// Group metadata pages (CGI 15595): Linux converts each record and saves
    /// the new row directly, without field controls, so the saved ones are
    /// cleared.
    GroupMetadata,
}

/// Whether the record is a WeCom contact (`@openim`, `@kefu.openim`). Linux
/// keeps another format in a WeCom row's `extra_buffer`, which this build doesn't rebuild: such a
/// record replaces the row's columns and keeps its `extra_buffer`.
fn wecom(record: &ContactRecord) -> bool {
    crate::peer_classification::openim_peer(&record.username)
}

/// The flag column a projection writes, `None` when its controls keep the
/// saved one. The contact type is still the record's: Linux's field-8
/// rollback restores the flag word only, not the type.
pub(super) fn written_flag(projection: &ContactRecordProjection) -> Option<u32> {
    if projection.plan.kept.contains(&FLAG_VALUE) {
        return None;
    }
    match projection.fields.get("flag") {
        Some(SqlValue::Integer(value)) => value.parse().ok(),
        _ => None,
    }
}

/// The label list (`extra_buffer` field 30) a projection writes, `None` when
/// its controls keep the saved one.
fn written_labels(projection: &ContactRecordProjection) -> Option<String> {
    if projection.plan.kept.contains(&61) {
        return None;
    }
    projection
        .extra
        .iter()
        .find_map(|field| match (&field.number, &field.value) {
            (30, wechat_profile::ContactExtValue::Bytes(value)) => {
                String::from_utf8(value.clone()).ok()
            }
            _ => None,
        })
}

impl Core {
    /// The row one ModContact record gives, planned against the field
    /// controls saved for the contact.
    pub(super) fn contact_record_projection(
        &self,
        account: &str,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        record: &ContactRecord,
        path: RecordPath,
    ) -> Result<ContactRecordProjection> {
        let fields = p::decode(&record.raw).context(codes::INVALID_CONTACT_RECORD)?;
        let own = self.profile_username(account)?.as_deref() == Some(record.username.as_str());
        if wecom(record) {
            return Ok(ContactRecordProjection::new(
                record.username.clone(),
                record_columns(record, &fields, own)?,
                Vec::new(),
                wechat_profile::plan_contact_field_controls(Vec::new(), None),
            ));
        }
        let incoming = match path {
            RecordPath::Contacts => {
                record_controls(record).context(codes::INVALID_CONTACT_RECORD)?
            }
            RecordPath::GroupMetadata => None,
        };
        let saved = wechat_profile::saved_contact_field_controls(
            location,
            keys,
            &record.username,
            options,
        )?;
        Ok(ContactRecordProjection::new(
            record.username.clone(),
            record_columns(record, &fields, own)?,
            record_extra(&fields)?,
            wechat_profile::plan_contact_field_controls(saved, incoming.as_deref()),
        ))
    }

    /// Replace the contact's saved row with `projection`, with the business
    /// details a verified account's record carries. A label list naming a
    /// label the profile doesn't have queues a label list refresh, as the
    /// official client does.
    pub(super) fn save_contact_record(
        &self,
        account: &str,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        record: &ContactRecord,
        projection: &ContactRecordProjection,
    ) -> Result<AppliedContact> {
        if wecom(record) {
            return Ok(wechat_profile::apply_contact_patch(
                location,
                keys,
                &wechat_profile::ContactProjection {
                    username: projection.username.clone(),
                    fields: projection.fields.clone(),
                },
                options,
            )?);
        }
        let business = crate::business_contacts::business_contact_patch(record)?;
        let applied = wechat_profile::apply_contact_record(
            location,
            keys,
            projection,
            business.as_ref(),
            options,
        )?;
        if let Some(list) = written_labels(projection) {
            self.queue_unknown_contact_labels(account, &list)?;
        }
        Ok(applied)
    }
}

#[cfg(test)]
#[path = "contact_record_tests.rs"]
mod tests;
