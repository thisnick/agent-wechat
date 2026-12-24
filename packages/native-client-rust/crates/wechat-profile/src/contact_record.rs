//! A contact row rebuilt from one ModContact record, as the official Linux
//! 4.1.13.26 client saves it.
//!
//! `HandleRespContact` builds a new contact from each record (sync commands 2
//! and 17, and exact lookups) and replaces every `contact` column and the whole
//! `extra_buffer` (`ContactExtData`). It keeps saved values in two cases only:
//! - the record's field controls (ModContact field 89) carry, for a saved
//!   group, a version that is not newer than the saved one. The fields that
//!   group lists keep their saved values.
//! - a group's record has no small avatar URL. The saved one stays.
//!
//! The newest control of each group is saved in `extra_buffer` field 43
//! (`FieldUpdateCtrlInfoList`: 1 = count, 2 = repeated entries). A record
//! without field 89 clears it.
//!
//! Fields this build doesn't rebuild are kept byte for byte: 13, 39 and 42,
//! which Linux derives for business and app accounts, and any unknown number.
//! A saved `extra_buffer` that doesn't parse reads as empty, as the official
//! parser leaves it.
use crate::known_tables::check_known_table;
use crate::projection::{
    apply_row, business_fields, checked_identity, identity, map_id, nullable_fields, ownership,
    proto_chunks, proto_var, var_out, AppliedContact, BusinessContactProjection,
};
use crate::writer::{find_database, open_write};
use crate::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet};

/// `extra_buffer` field holding the saved field controls.
const CONTROLS_FIELD: u32 = 43;
/// `extra_buffer` field holding a business account's service type.
const SERVICE_TYPE_FIELD: u32 = 13;
/// `extra_buffer` field holding the record's raw flag mask (ModContact field 7).
/// Linux writes it for every record, so a row without it was not rebuilt.
const RAW_MASK_FIELD: u64 = 10;
const MAX_EXTRA_BYTES: usize = 1024 * 1024;

/// Whether a record rebuilds `extra_buffer` field `number` (set or cleared).
fn rebuilt(number: u32) -> bool {
    matches!(number, 2..=12 | 14..=38 | 41 | 43)
}

/// The columns and `extra_buffer` fields that keep their saved values when a
/// field control keeps ModContact field `field`.
fn kept_storage(field: u32) -> (&'static [&'static str], &'static [u32]) {
    match field {
        8 => (&["flag"], &[]),
        10 => (&["remark"], &[]),
        11 => (&["remark_pin_yin_initial"], &[]),
        12 => (&["remark_quan_pin"], &[]),
        59 => (&["description"], &[]),
        27 => (&[], &[8]),
        60 => (&[], &[35]),
        61 => (&[], &[30]),
        62 => (&[], &[14]),
        // Linux restores field 34, which it fills from ModContact field 54.
        68 => (&[], &[34]),
        83 => (&[], &[37, 38]),
        84 => (&[], &[36]),
        87 => (&[], &[41]),
        _ => (&[], &[]),
    }
}

/// A value of one `ContactExtData` field.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContactExtValue {
    /// A varint, as encoded. An int32 field's negative value is sign-extended
    /// to 64 bits.
    Varint(u64),
    /// A length-delimited field's bytes.
    Bytes(Vec<u8>),
}

/// One `ContactExtData` field a record sets.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContactExtField {
    /// Field number in `ContactExtData`.
    pub number: u32,
    /// Its value.
    pub value: ContactExtValue,
}

impl ContactExtField {
    /// A varint field.
    pub fn varint(number: u32, value: u64) -> Self {
        Self {
            number,
            value: ContactExtValue::Varint(value),
        }
    }
    /// A length-delimited field.
    pub fn bytes(number: u32, value: Vec<u8>) -> Self {
        Self {
            number,
            value: ContactExtValue::Bytes(value),
        }
    }
}

/// One field-control entry (`FieldUpdateCtrlInfo`), received in ModContact
/// field 89 or saved in `extra_buffer` field 43.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContactFieldControl {
    /// Group ID (field 1).
    pub group_id: u32,
    /// Version (field 2). 0 when absent.
    pub version: u64,
    /// The ModContact field numbers the entry covers (field 4).
    pub fields: Vec<u32>,
    /// The entry's bytes, saved verbatim.
    pub raw: Vec<u8>,
}

impl ContactFieldControl {
    /// An entry with its parts and bytes.
    pub fn new(group_id: u32, version: u64, fields: Vec<u32>, raw: Vec<u8>) -> Self {
        Self {
            group_id,
            version,
            fields,
            raw,
        }
    }
}

/// What a record's field controls do against the saved ones. Made by
/// [`plan_contact_field_controls`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactControlPlan {
    /// ModContact field numbers whose saved values stay.
    pub kept: BTreeSet<u32>,
    /// The saved controls the plan was made against. The write refuses to
    /// apply the plan if they changed meanwhile.
    saved: Vec<ContactFieldControl>,
    /// The controls to save in field 43; `None` saves none.
    stored: Option<Vec<ContactFieldControl>>,
}

/// Compare a record's field controls with the saved ones, as Linux does:
/// - an entry with version 0 is ignored;
/// - an entry for a saved group whose version is not newer keeps the saved
///   entry and the saved values of the fields either entry lists;
/// - any other entry is accepted and saved;
/// - saved entries for groups the record doesn't name are kept;
/// - a record without field 89 (`incoming` is `None`) saves no controls.
pub fn plan_contact_field_controls(
    saved: Vec<ContactFieldControl>,
    incoming: Option<&[ContactFieldControl]>,
) -> ContactControlPlan {
    let Some(incoming) = incoming else {
        return ContactControlPlan {
            kept: BTreeSet::new(),
            saved,
            stored: None,
        };
    };
    let mut kept = BTreeSet::new();
    let mut stored: Vec<ContactFieldControl> = Vec::new();
    let mut store = |entry: ContactFieldControl| {
        if let Some(slot) = stored.iter_mut().find(|s| s.group_id == entry.group_id) {
            *slot = entry;
        } else {
            stored.push(entry);
        }
    };
    for control in incoming.iter().filter(|control| control.version != 0) {
        match saved
            .iter()
            .find(|prior| prior.group_id == control.group_id)
        {
            Some(prior) if control.version <= prior.version => {
                kept.extend(control.fields.iter().chain(&prior.fields).copied());
                store(prior.clone());
            }
            _ => store(control.clone()),
        }
    }
    for prior in &saved {
        let named = incoming
            .iter()
            .any(|control| control.version != 0 && control.group_id == prior.group_id);
        if !named {
            store(prior.clone());
        }
    }
    ContactControlPlan {
        kept,
        saved,
        stored: Some(stored),
    }
}

/// A contact as one ModContact record gives it, ready to replace the saved row
/// with [`apply_contact_record`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ContactRecordProjection {
    /// The contact's username.
    pub username: String,
    /// Every column the record sets, replacing the saved value. Not `id`,
    /// `username` or `extra_buffer`.
    pub fields: RawFields,
    /// The `ContactExtData` fields the record sets, without field 43. A
    /// rebuilt field the record doesn't set is cleared.
    pub extra: Vec<ContactExtField>,
    /// What the record's field controls keep.
    pub plan: ContactControlPlan,
}

impl ContactRecordProjection {
    /// A projection from its parts.
    pub fn new(
        username: String,
        fields: RawFields,
        extra: Vec<ContactExtField>,
        plan: ContactControlPlan,
    ) -> Self {
        Self {
            username,
            fields,
            extra,
            plan,
        }
    }
}

/// The field controls saved for `username` (`extra_buffer` field 43), in
/// order. Empty when the profile has no row or the row has none.
pub fn saved_contact_field_controls(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    options: &WriteOptions,
) -> Result<Vec<ContactFieldControl>> {
    ownership(location, keys, options)?;
    identity(username)?;
    let database = find_database(location, "contact.db")?;
    let connection = open_write(location, &database, keys, options.allow_plaintext)?;
    check_known_table(&connection, "contact")?;
    let rows = connection
        .prepare("SELECT extra_buffer FROM contact WHERE username=?1 LIMIT 2")?
        .query_map([username], |row| row.get::<_, Option<Vec<u8>>>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    match rows.as_slice() {
        [] => Ok(Vec::new()),
        [extra] => Ok(readable_controls(extra.as_deref().unwrap_or_default())),
        _ => Err(ProfileError::InvalidMetadata),
    }
}

/// The saved controls, or none when the saved `extra_buffer` (or its field 43)
/// can't be read: the official parser then leaves the whole `ContactExtData`
/// empty, so a record replaces it.
fn readable_controls(extra: &[u8]) -> Vec<ContactFieldControl> {
    saved_controls(extra).unwrap_or_default()
}

fn saved_controls(extra: &[u8]) -> Result<Vec<ContactFieldControl>> {
    let mut controls = Vec::new();
    for chunk in proto_chunks(extra)? {
        if chunk.field != u64::from(CONTROLS_FIELD) {
            continue;
        }
        if chunk.wire != 2 {
            return Err(ProfileError::InvalidMetadata);
        }
        for entry in proto_chunks(chunk.value)? {
            if entry.field == 2 {
                if entry.wire != 2 {
                    return Err(ProfileError::InvalidMetadata);
                }
                controls.push(control_entry(entry.value)?);
            }
        }
    }
    Ok(controls)
}

fn control_entry(raw: &[u8]) -> Result<ContactFieldControl> {
    let mut control = ContactFieldControl::new(0, 0, Vec::new(), raw.to_vec());
    for chunk in proto_chunks(raw)? {
        match (chunk.field, chunk.wire) {
            (1, 0) => {
                control.group_id = u32::try_from(varint(chunk.value)?)
                    .map_err(|_| ProfileError::InvalidMetadata)?;
            }
            (2, 0) => control.version = varint(chunk.value)?,
            (4, 2) => {
                for item in proto_chunks(chunk.value)? {
                    if (item.field, item.wire) == (1, 0) {
                        control.fields.push(
                            u32::try_from(varint(item.value)?)
                                .map_err(|_| ProfileError::InvalidMetadata)?,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    Ok(control)
}

fn varint(bytes: &[u8]) -> Result<u64> {
    proto_var(bytes, &mut 0)
}

/// The saved row's parts a rebuild reads, when the row exists.
struct SavedRow {
    local_type: Option<i64>,
    verify_flag: Option<i64>,
    extra: Vec<u8>,
}

fn saved_row(connection: &Connection, id: i64, username: &str) -> Result<Option<SavedRow>> {
    if !checked_identity(connection, "contact", id, username)? {
        return Ok(None);
    }
    Ok(connection
        .query_row(
            "SELECT local_type,verify_flag,extra_buffer FROM contact WHERE id=?1",
            params![id],
            |row| {
                Ok(SavedRow {
                    local_type: row.get(0)?,
                    verify_flag: row.get(1)?,
                    extra: row.get::<_, Option<Vec<u8>>>(2)?.unwrap_or_default(),
                })
            },
        )
        .optional()?)
}

/// Replace a contact's saved row with what one ModContact record gives, in one
/// transaction, keeping saved values where the plan says so (see the module
/// documentation). With `business`, also replace the account's `biz_info` row
/// and save its service type in `extra_buffer` field 13; the contact must then
/// be an ordinary username with type 0 to 4 and the verified-account bit.
pub fn apply_contact_record(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &ContactRecordProjection,
    business: Option<&BusinessContactProjection>,
    options: &WriteOptions,
) -> Result<AppliedContact> {
    ownership(location, keys, options)?;
    identity(&input.username)?;
    if ["id", "username", "extra_buffer"]
        .iter()
        .any(|column| input.fields.contains_key(*column))
        || input
            .extra
            .iter()
            .any(|field| !rebuilt(field.number) || field.number == CONTROLS_FIELD)
        || (business.is_some() && input.username.contains('@'))
    {
        return Err(ProfileError::InvalidMetadata);
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    check_known_table(&connection, "name2id")?;
    check_known_table(&connection, "contact")?;
    if business.is_some() {
        check_known_table(&connection, "biz_info")?;
    }
    let transaction = connection.transaction()?;
    let id = map_id(&transaction, "name2id", "username", &input.username)?;
    let saved = saved_row(&transaction, id, &input.username)?;
    let saved_extra = saved
        .as_ref()
        .map(|row| row.extra.as_slice())
        .unwrap_or_default();
    if readable_controls(saved_extra) != input.plan.saved {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut fields = if saved.is_some() {
        RawFields::new()
    } else {
        nullable_fields(&transaction, &database, "contact", &["id", "username"])?
    };
    fields.extend(input.fields.clone());
    if saved.is_some() {
        for field in &input.plan.kept {
            for column in kept_storage(*field).0 {
                fields.remove(*column);
            }
        }
        let empty_small_head = matches!(
            fields.get("small_head_url"),
            Some(SqlValue::Text(value)) if value.is_empty()
        );
        if input.username.ends_with("@chatroom") && empty_small_head {
            fields.remove("small_head_url");
        }
    }
    if business.is_some() {
        check_business_row(&fields, saved.as_ref())?;
    }
    let extra = rebuilt_extra(input, saved_extra, business)?;
    fields.insert("username".into(), SqlValue::Text(input.username.clone()));
    fields.insert(
        "extra_buffer".into(),
        SqlValue::Blob(STANDARD.encode(extra)),
    );
    let mut changed = apply_row(
        &transaction,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &fields,
        true,
    )?;
    if let Some(business) = business {
        checked_identity(&transaction, "biz_info", id, &input.username)?;
        changed |= apply_row(
            &transaction,
            "biz_info",
            "id",
            SqlValue::Integer(id.to_string()),
            &business_fields(&input.username, business),
            true,
        )?;
    }
    transaction.commit()?;
    Ok(AppliedContact {
        local_id: id,
        changed,
    })
}

/// A business account's row needs type 0 to 4 and the verified-account bit,
/// from the record or else the saved row.
fn check_business_row(fields: &RawFields, saved: Option<&SavedRow>) -> Result<()> {
    let effective = |column: &str, previous: Option<i64>| -> Result<Option<i64>> {
        match fields.get(column) {
            None | Some(SqlValue::Null) => Ok(previous),
            Some(SqlValue::Integer(value)) => value
                .parse()
                .map(Some)
                .map_err(|_| ProfileError::InvalidMetadata),
            Some(_) => Err(ProfileError::InvalidMetadata),
        }
    };
    let local_type = effective("local_type", saved.and_then(|row| row.local_type))?;
    let verify_flag = effective("verify_flag", saved.and_then(|row| row.verify_flag))?;
    if !matches!(local_type, Some(0..=4))
        || verify_flag
            .and_then(|value| u32::try_from(value).ok())
            .is_none_or(|value| value & 8 == 0)
    {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(())
}

/// The new `extra_buffer`: the record's fields, saved values the plan keeps,
/// the controls to save, and saved fields this build doesn't rebuild, in field
/// order.
fn rebuilt_extra(
    input: &ContactRecordProjection,
    saved: &[u8],
    business: Option<&BusinessContactProjection>,
) -> Result<Vec<u8>> {
    let mut saved_fields: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    // A saved buffer that doesn't parse has nothing to carry forward.
    for chunk in proto_chunks(saved).unwrap_or_default() {
        let number = u32::try_from(chunk.field).map_err(|_| ProfileError::InvalidMetadata)?;
        saved_fields
            .entry(number)
            .or_default()
            .extend_from_slice(chunk.raw);
    }
    let mut output: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    for field in &input.extra {
        let slot = output.entry(field.number).or_default();
        slot.clear();
        encode(field, slot);
    }
    for field in &input.plan.kept {
        for number in kept_storage(*field).1 {
            output.remove(number);
            if let Some(raw) = saved_fields.get(number) {
                output.insert(*number, raw.clone());
            }
        }
    }
    // A record with field 89 saves its list even when empty ({1: 0}), as
    // Linux does; one without clears it.
    if let Some(stored) = input.plan.stored.as_ref() {
        let mut list = Vec::new();
        var_out(1 << 3, &mut list);
        var_out(stored.len() as u64, &mut list);
        for entry in stored {
            var_out(2 << 3 | 2, &mut list);
            var_out(entry.raw.len() as u64, &mut list);
            list.extend_from_slice(&entry.raw);
        }
        let mut slot = Vec::new();
        encode(&ContactExtField::bytes(CONTROLS_FIELD, list), &mut slot);
        output.insert(CONTROLS_FIELD, slot);
    }
    for (number, raw) in &saved_fields {
        if !(rebuilt(*number) || business.is_some() && *number == SERVICE_TYPE_FIELD) {
            output.entry(*number).or_insert_with(|| raw.clone());
        }
    }
    if let Some(business) = business {
        let mut slot = Vec::new();
        encode(
            &ContactExtField::varint(SERVICE_TYPE_FIELD, business.service_type as i64 as u64),
            &mut slot,
        );
        output.insert(SERVICE_TYPE_FIELD, slot);
    }
    let extra: Vec<u8> = output.into_values().flatten().collect();
    if extra.len() > MAX_EXTRA_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(extra)
}

fn encode(field: &ContactExtField, out: &mut Vec<u8>) {
    let number = u64::from(field.number);
    match &field.value {
        ContactExtValue::Varint(value) => {
            var_out(number << 3, out);
            var_out(*value, out);
        }
        ContactExtValue::Bytes(value) => {
            var_out(number << 3 | 2, out);
            var_out(value.len() as u64, out);
            out.extend_from_slice(value);
        }
    }
}

/// Profile details saved in a contact's `extra_buffer`, as the official
/// client's profile card shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContactProfile {
    /// Field 2 (ModContact field 5): 1 male, 2 female, 0 not shown.
    pub sex: i64,
    /// Field 4 (ModContact field 21), the "What's Up" text. `None` when empty.
    pub signature: Option<String>,
    /// Field 5 (ModContact field 38), a country code such as `US`.
    pub country: Option<String>,
    /// Field 6 (ModContact field 19), a province name as WeChat sends it.
    pub province: Option<String>,
    /// Field 7 (ModContact field 20), a city name as WeChat sends it.
    pub city: Option<String>,
    /// Field 8 (ModContact field 27), how the contact was added. 0 when unknown.
    pub source: u32,
    /// Field 35 (ModContact field 60), the address of the private image this
    /// account added to the contact's remark. `None` when there is none.
    /// Whoever has it can fetch the image, so don't return it to API clients.
    pub remark_image_url: Option<String>,
    /// Field 41 (ModContact field 87), when the contact was added, in Unix
    /// seconds. 0 when unknown.
    pub added_at: u32,
    /// Whether the row was rebuilt from a whole record (field 10 is present).
    /// Rows written by older builds of this daemon lack these details.
    pub rebuilt: bool,
}

/// Read the profile details saved in a contact row's `extra_buffer`. A row
/// without one reads as empty and not rebuilt, and so does a WeCom
/// (`@openim`, `@kefu.openim`) row, whose `extra_buffer` holds another
/// format. Text that isn't valid UTF-8 reads as `None`; repeated fields read
/// as the last one, as protobuf does.
pub fn contact_profile(contact: &Contact) -> Result<ContactProfile> {
    if contact.username.contains("@openim") || contact.username.contains("@kefu.openim") {
        return Ok(ContactProfile::default());
    }
    let extra = contact_extra(contact)?.unwrap_or_default();
    let mut profile = ContactProfile::default();
    let text = |value: &[u8]| {
        std::str::from_utf8(value)
            .ok()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    for chunk in proto_chunks(&extra)? {
        match (chunk.field, chunk.wire) {
            (2, 0) => profile.sex = varint(chunk.value)? as u32 as i32 as i64,
            (4, 2) => profile.signature = text(chunk.value),
            (5, 2) => profile.country = text(chunk.value),
            (6, 2) => profile.province = text(chunk.value),
            (7, 2) => profile.city = text(chunk.value),
            (8, 0) => profile.source = varint(chunk.value)? as u32,
            (35, 2) => profile.remark_image_url = text(chunk.value),
            (RAW_MASK_FIELD, _) => profile.rebuilt = true,
            (41, 0) => profile.added_at = varint(chunk.value)? as u32,
            _ => {}
        }
    }
    Ok(profile)
}

/// A contact row's `extra_buffer` bytes, `None` when it has none.
pub(crate) fn contact_extra(contact: &Contact) -> Result<Option<Vec<u8>>> {
    raw_extra(&contact.raw_fields)
}

/// The `extra_buffer` bytes of a raw contact row, `None` when it has none.
pub(crate) fn raw_extra(fields: &RawFields) -> Result<Option<Vec<u8>>> {
    match fields.get("extra_buffer") {
        None | Some(SqlValue::Null) => Ok(None),
        Some(SqlValue::Blob(value) | SqlValue::TextBytes(value)) => STANDARD
            .decode(value)
            .map(Some)
            .map_err(|_| ProfileError::InvalidMetadata),
        Some(SqlValue::Text(value)) => Ok(Some(value.as_bytes().to_vec())),
        Some(_) => Err(ProfileError::InvalidMetadata),
    }
}

#[cfg(test)]
#[path = "contact_record_tests.rs"]
mod tests;
