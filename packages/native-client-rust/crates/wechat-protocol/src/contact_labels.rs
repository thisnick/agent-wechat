//! Contact labels ("tags") as the official Linux 4.1.13.26 client manages them.
//!
//! Five authenticated short-link requests: CGI 639 lists the account's labels,
//! 635 creates, 637 renames, 636 deletes and 638 replaces the label set of one
//! or more contacts. A contact's own label IDs arrive in ModContact field 61 as
//! a comma-separated decimal string. There is no paging and no push for
//! label-list changes; callers refresh the list with CGI 639.
//!
//! The request builders return a [`ContactRpc`]; submit it with
//! [`NativeClient::contact_rpc_raw`](crate::NativeClient::contact_rpc_raw) and
//! decode the reply with the matching `decode_*` function.
use crate::{
    protobuf as p, wire, AccountState, ContactRecord, ContactRpc, Service, ServiceRejected,
    MAX_MESSAGE_BYTES,
};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// CGI and path of the label list request.
pub const LIST_CGI: (u16, &str) = (639, "/cgi-bin/micromsg-bin/getcontactlabellist");
/// CGI and path of the label create request.
pub const ADD_CGI: (u16, &str) = (635, "/cgi-bin/micromsg-bin/addcontactlabel");
/// CGI and path of the label rename request.
pub const UPDATE_CGI: (u16, &str) = (637, "/cgi-bin/micromsg-bin/updatecontactlabel");
/// CGI and path of the label delete request.
pub const DELETE_CGI: (u16, &str) = (636, "/cgi-bin/micromsg-bin/delcontactlabel");
/// CGI and path of the request that replaces contacts' label sets.
pub const MODIFY_CGI: (u16, &str) = (638, "/cgi-bin/micromsg-bin/modifycontactlabellist");

/// Longest label name the official Contacts Manager accepts, in UTF-16 units.
pub const MAX_LABEL_NAME_UTF16: usize = 36;
/// Characters the official Contacts Manager refuses in a label name; the
/// ASCII comma also separates IDs on the wire.
pub const FORBIDDEN_LABEL_CHARS: [char; 5] = ['、', '，', '；', ',', ';'];
/// Label ID the official client sends for a label it asks the server to create.
const NEW_LABEL_ID: u32 = u32::MAX;
const MAX_ENTRIES: usize = 4096;
const MAX_NAME_BYTES: usize = 1024;
const MAX_ID_LIST_BYTES: usize = 64 * 1024;

/// One contact label of this account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactLabel {
    /// Server-assigned label ID; never 0.
    pub id: u32,
    /// Label name as the server returned it.
    pub name: String,
}

/// The label set to give one contact in a CGI 638 request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactLabelAssignment {
    /// Contact username.
    pub username: String,
    /// Complete replacement set of label IDs; empty clears all labels.
    pub label_ids: Vec<u32>,
}

/// Check a label name against the official Contacts Manager rules: not blank,
/// at most [`MAX_LABEL_NAME_UTF16`] UTF-16 units, no control characters and
/// none of [`FORBIDDEN_LABEL_CHARS`]. Duplicate names need the current list
/// and are the caller's check.
pub fn validate_label_name(name: &str) -> Result<()> {
    ensure!(!name.trim().is_empty(), "contact_label_name_empty");
    ensure!(
        name.encode_utf16().count() <= MAX_LABEL_NAME_UTF16,
        "contact_label_name_too_long"
    );
    ensure!(
        !name
            .chars()
            .any(|c| c.is_control() || FORBIDDEN_LABEL_CHARS.contains(&c)),
        "contact_label_name_invalid_character"
    );
    Ok(())
}

/// Join label IDs as the official client does: decimal, comma-separated, no
/// trailing comma; an empty set is the empty string.
pub fn join_label_ids(ids: &[u32]) -> Result<String> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(*id != 0 && *id != NEW_LABEL_ID, "contact_label_id_invalid");
        ensure!(seen.insert(*id), "contact_label_id_repeated");
    }
    Ok(ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","))
}

/// Parse a comma-separated label ID string (ModContact field 61, or the
/// profile's copy of it). Empty tokens are skipped; repeated IDs keep their
/// first position; anything else that is not a non-zero `u32` is an error.
pub fn parse_label_ids(list: &str) -> Result<Vec<u32>> {
    ensure!(
        list.len() <= MAX_ID_LIST_BYTES,
        "contact_label_list_too_long"
    );
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for token in list.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        ensure!(
            token.bytes().all(|b| b.is_ascii_digit()),
            "contact_label_id_invalid"
        );
        let id: u32 = token.parse()?;
        ensure!(id != 0, "contact_label_id_invalid");
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// The label ID string a ModContact carries in field 61, verbatim. `None`
/// when the command does not carry the field, which is not the same as an
/// empty string (no labels).
pub fn contact_label_list(record: &ContactRecord) -> Result<Option<String>> {
    let fields = p::decode(&record.raw)?;
    let Some(raw) = p::optional_data(&fields, 61)? else {
        return Ok(None);
    };
    ensure!(
        raw.len() <= MAX_ID_LIST_BYTES,
        "contact_label_list_too_long"
    );
    Ok(Some(std::str::from_utf8(raw)?.to_owned()))
}

fn rpc((cgi, path): (u16, &str), body: Vec<u8>) -> ContactRpc {
    ContactRpc {
        cgi,
        path: path.into(),
        body,
    }
}

fn base(state: &AccountState) -> Result<Vec<u8>> {
    wire::base_request(&state.device, state.uin, 0)
}

fn label_pair(id: u32, name: &str) -> Result<Vec<u8>> {
    ensure!(name.len() <= MAX_NAME_BYTES, "contact_label_name_too_long");
    p::message(&[p::bytes(1, name.as_bytes()), p::uint(2, u64::from(id))])
}

/// CGI 639 request: `{1: BaseRequest}`. Submit it with
/// [`NativeClient::contact_rpc_raw`](crate::NativeClient::contact_rpc_raw).
pub fn label_list_request(state: &AccountState) -> Result<ContactRpc> {
    Ok(rpc(LIST_CGI, p::message(&[p::bytes(1, &base(state)?)])?))
}

/// CGI 635 request: `{1: BaseRequest, 2: count, 3: repeated {1: name, 2: 0xffffffff}}`.
pub fn add_labels_request(state: &AccountState, names: &[&str]) -> Result<ContactRpc> {
    ensure!(
        !names.is_empty() && names.len() <= MAX_ENTRIES,
        "contact_label_count_invalid"
    );
    let mut parts = vec![p::bytes(1, &base(state)?), p::uint(2, names.len() as u64)];
    for name in names {
        validate_label_name(name)?;
        parts.push(p::bytes(3, &label_pair(NEW_LABEL_ID, name)?));
    }
    Ok(rpc(ADD_CGI, p::message(&parts)?))
}

/// CGI 637 request: `{1: BaseRequest, 2: {1: name, 2: id}}`.
pub fn rename_label_request(state: &AccountState, label: &ContactLabel) -> Result<ContactRpc> {
    validate_label_name(&label.name)?;
    ensure!(
        label.id != 0 && label.id != NEW_LABEL_ID,
        "contact_label_id_invalid"
    );
    Ok(rpc(
        UPDATE_CGI,
        p::message(&[
            p::bytes(1, &base(state)?),
            p::bytes(2, &label_pair(label.id, &label.name)?),
        ])?,
    ))
}

/// CGI 636 request: `{1: BaseRequest, 2: "id,id,..."}`.
pub fn delete_labels_request(state: &AccountState, ids: &[u32]) -> Result<ContactRpc> {
    ensure!(!ids.is_empty(), "contact_label_count_invalid");
    Ok(rpc(
        DELETE_CGI,
        p::message(&[
            p::bytes(1, &base(state)?),
            p::bytes(2, join_label_ids(ids)?.as_bytes()),
        ])?,
    ))
}

/// CGI 638 request: `{1: BaseRequest, 2: count, 3: repeated {1: username, 2: "id,id,..."}}`.
/// Field 2 of each entry is always written, as the empty string to clear.
pub fn modify_contact_labels_request(
    state: &AccountState,
    assignments: &[ContactLabelAssignment],
) -> Result<ContactRpc> {
    ensure!(
        !assignments.is_empty() && assignments.len() <= MAX_ENTRIES,
        "contact_label_count_invalid"
    );
    let mut users = HashSet::new();
    let mut parts = vec![
        p::bytes(1, &base(state)?),
        p::uint(2, assignments.len() as u64),
    ];
    for entry in assignments {
        crate::ordinary_identity(&entry.username)?;
        ensure!(
            users.insert(entry.username.as_str()),
            "contact_label_user_repeated"
        );
        parts.push(p::bytes(
            3,
            &p::message(&[
                p::bytes(1, entry.username.as_bytes()),
                p::bytes(2, join_label_ids(&entry.label_ids)?.as_bytes()),
            ])?,
        ));
    }
    Ok(rpc(MODIFY_CGI, p::message(&parts)?))
}

fn checked_reply(input: &[u8]) -> Result<Vec<p::Field>> {
    ensure!(
        input.len() <= MAX_MESSAGE_BYTES,
        "Contact label response exceeds bound"
    );
    let fields = p::decode(input)?;
    ServiceRejected::check(Service::Contact, p::base_code(&fields)?)?;
    Ok(fields)
}

/// Decode the label list of a CGI 639 or 635 reply:
/// `{1: BaseResponse, 2: count, 3: repeated {1: name, 2: id}}`. Labels keep
/// the server's order, which the official client stores as `sort_order_`.
fn decode_labels(fields: &[p::Field]) -> Result<Vec<ContactLabel>> {
    let declared = usize::try_from(p::scalar(fields, 2)?)?;
    let mut labels = Vec::new();
    let mut seen = HashSet::new();
    for field in fields.iter().filter(|field| field.number == 3) {
        ensure!(labels.len() < MAX_ENTRIES, "Too many contact labels");
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid contact label entry");
        };
        let pair = p::decode(raw)?;
        let name = p::optional_data(&pair, 1)?.unwrap_or_default();
        ensure!(name.len() <= MAX_NAME_BYTES, "Invalid contact label name");
        let id = u32::try_from(p::scalar(&pair, 2)?)?;
        ensure!(
            id != 0 && id != NEW_LABEL_ID,
            "Invalid contact label identity"
        );
        ensure!(seen.insert(id), "Repeated contact label identity");
        labels.push(ContactLabel {
            id,
            name: std::str::from_utf8(name)?.to_owned(),
        });
    }
    ensure!(declared == labels.len(), "Contact label count mismatch");
    Ok(labels)
}

/// Decode a CGI 639 reply into the account's labels in server order.
pub fn decode_label_list(input: &[u8]) -> Result<Vec<ContactLabel>> {
    decode_labels(&checked_reply(input)?)
}

/// Decode a CGI 635 reply into the created labels with their new IDs.
pub fn decode_added_labels(input: &[u8]) -> Result<Vec<ContactLabel>> {
    decode_labels(&checked_reply(input)?)
}

/// Decode a reply that carries only `{1: BaseResponse}` (CGIs 636, 637, 638).
pub fn decode_label_ack(input: &[u8]) -> Result<()> {
    checked_reply(input).map(|_| ())
}

#[cfg(test)]
#[path = "contact_labels_tests.rs"]
mod tests;
