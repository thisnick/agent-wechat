//! Favorites changes: deleting items (CGI 403), adding and removing item tags
//! (CGI 6983), renaming tags (CGI 6926), deleting tags (CGI 6919) and starring
//! an item (CGI 14387).
//!
//! Call them through [`crate::NativeClient::favorites_delete`],
//! [`crate::NativeClient::favorites_bind_tags`],
//! [`crate::NativeClient::favorites_rename_tags`],
//! [`crate::NativeClient::favorites_delete_tags`] and
//! [`crate::NativeClient::favorites_star`]. Each sends one request and
//! never repeats it: a reply that is lost or does not parse leaves the outcome
//! unknown, and the next sync shows what the server holds. After every change
//! the server announces it on the persistent connection, and the official
//! client then syncs, which is how the items' tag lists catch up.
use super::{int32, records, tag_change, FavoriteTagChange, MAX_TAG_NAME};
use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const DELETE_CGI: u16 = 403;
pub(crate) const DELETE_PATH: &str = "/cgi-bin/micromsg-bin/batchdelfavitem";
pub(crate) const BIND_TAGS_CGI: u16 = 6983;
pub(crate) const BIND_TAGS_PATH: &str = "/cgi-bin/micromsg-bin/batchbindtags";
pub(crate) const RENAME_TAGS_CGI: u16 = 6926;
pub(crate) const RENAME_TAGS_PATH: &str = "/cgi-bin/micromsg-bin/batchrenametags";
pub(crate) const DELETE_TAGS_CGI: u16 = 6919;
pub(crate) const DELETE_TAGS_PATH: &str = "/cgi-bin/micromsg-bin/batchdeltags";
pub(crate) const STAR_CGI: u16 = 14387;
pub(crate) const STAR_PATH: &str = "/cgi-bin/micromsg-bin/starfav";

/// Most items one delete request may name; the official client deletes in
/// batches of this size and stops at the first request that fails.
pub const DELETE_LIMIT: usize = 10;

/// Most characters a tag name may have. The official client checks this
/// before it sends a new or renamed tag.
pub const TAG_NAME_LIMIT: usize = 28;

/// Most entries one tag request may carry.
const MAX_TAG_ENTRIES: usize = 256;
/// Most results or tags read from one reply.
const MAX_REPLY_RECORDS: usize = 1024;

/// Whether a tag entry adds the tag to an item or removes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteTagOperation {
    /// Add the tag to the item.
    Bind,
    /// Remove the tag from the item. Removing a tag from its last item deletes
    /// the tag on the server; the deletion arrives on the tag stream.
    Unbind,
}

impl FavoriteTagOperation {
    fn wire(self) -> u64 {
        match self {
            Self::Bind => 1,
            Self::Unbind => 2,
        }
    }
}

/// One tag added to or removed from one item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteTagBinding {
    /// Item id.
    pub item: u32,
    /// Tag id, or 0 to create a new tag named [`Self::name`].
    pub tag: u32,
    /// Tag name: for a new tag, 1 to [`TAG_NAME_LIMIT`] characters; for an
    /// existing tag, its name as the server sent it.
    pub name: String,
    /// Add or remove.
    pub operation: FavoriteTagOperation,
}

/// A new name for one tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteTagRename {
    /// Tag id.
    pub id: u32,
    /// New name, 1 to [`TAG_NAME_LIMIT`] characters.
    pub name: String,
}

/// The server's answer for one id of a change request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteChangeResult {
    /// Item or tag id, as requested.
    pub id: u32,
    /// The server's result for this id: 0 when it made the change, another
    /// value when it refused it, `None` when the reply had no result for it.
    pub ret: Option<i32>,
}

impl FavoriteChangeResult {
    /// True when the server made the change for this id.
    pub fn applied(&self) -> bool {
        self.ret == Some(0)
    }
}

/// The reply to one Favorites change request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteChangeReply {
    /// One result per requested id, in request order. Empty for a tag binding
    /// request, whose reply carries no per-entry result; one zero result for a
    /// star request, whose reply only accepts or refuses the request.
    pub results: Vec<FavoriteChangeResult>,
    /// Tags the server returned: those a binding request created, or those a
    /// rename request changed. Store them as tag-stream changes, without
    /// moving the tag cursor.
    pub tags: Vec<FavoriteTagChange>,
    /// The complete reply.
    pub raw: Vec<u8>,
}

fn check_ids(ids: &[u32], limit: usize) -> Result<()> {
    ensure!(
        !ids.is_empty() && ids.len() <= limit,
        "Favorites change needs 1 to {limit} ids"
    );
    ensure!(
        !ids.contains(&0) && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "Favorites change ids must be distinct and non-zero"
    );
    Ok(())
}

fn check_tag_name(name: &str) -> Result<()> {
    let length = name.chars().count();
    ensure!(
        (1..=TAG_NAME_LIMIT).contains(&length),
        "Favorites tag name needs 1 to {TAG_NAME_LIMIT} characters"
    );
    Ok(())
}

fn packed(ids: &[u32]) -> Vec<u8> {
    ids.iter()
        .flat_map(|id| p::varint(u64::from(*id)))
        .collect()
}

/// Request body of a list of ids: BaseRequest, count, packed ids.
fn id_list_body(base: Vec<u8>, ids: &[u32], limit: usize) -> Result<Vec<u8>> {
    check_ids(ids, limit)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, ids.len() as u64),
        p::bytes(3, &packed(ids)),
    ])
}

/// Request body of a list of nested records: BaseRequest, count, records.
fn record_list_body(base: Vec<u8>, entries: Vec<Vec<u8>>) -> Result<Vec<u8>> {
    let mut parts = vec![p::bytes(1, &base), p::uint(2, entries.len() as u64)];
    parts.extend(entries.iter().map(|entry| p::bytes(3, entry)));
    p::message(&parts)
}

fn base(state: &AccountState) -> Result<Vec<u8>> {
    wire::base_request(&state.device, state.uin, 0)
}

pub(crate) fn delete_request(state: &AccountState, ids: &[u32]) -> Result<Vec<u8>> {
    check_ids(ids, DELETE_LIMIT)?;
    delete_body(base(state)?, ids)
}

fn delete_body(base: Vec<u8>, ids: &[u32]) -> Result<Vec<u8>> {
    id_list_body(base, ids, DELETE_LIMIT)
}

pub(crate) fn bind_tags_request(
    state: &AccountState,
    bindings: &[FavoriteTagBinding],
) -> Result<Vec<u8>> {
    check_bindings(bindings)?;
    bind_tags_body(base(state)?, bindings)
}

fn check_bindings(bindings: &[FavoriteTagBinding]) -> Result<()> {
    ensure!(
        !bindings.is_empty() && bindings.len() <= MAX_TAG_ENTRIES,
        "Favorites tag request needs 1 to {MAX_TAG_ENTRIES} entries"
    );
    for binding in bindings {
        ensure!(binding.item != 0, "Favorites tag entry has no item id");
        if binding.tag == 0 {
            check_tag_name(&binding.name)?;
        } else {
            // An existing tag's name comes from the server and is sent back as is.
            ensure!(
                !binding.name.is_empty() && binding.name.len() <= MAX_TAG_NAME,
                "Favorites tag name is empty or exceeds limit"
            );
        }
    }
    Ok(())
}

fn bind_tags_body(base: Vec<u8>, bindings: &[FavoriteTagBinding]) -> Result<Vec<u8>> {
    check_bindings(bindings)?;
    let entries = bindings
        .iter()
        .map(|binding| {
            p::message(&[
                p::uint(1, u64::from(binding.item)),
                p::uint(2, u64::from(binding.tag)),
                p::bytes(3, binding.name.as_bytes()),
                p::uint(4, binding.operation.wire()),
            ])
        })
        .collect::<Result<_>>()?;
    record_list_body(base, entries)
}

pub(crate) fn rename_tags_request(
    state: &AccountState,
    renames: &[FavoriteTagRename],
) -> Result<Vec<u8>> {
    check_renames(renames)?;
    rename_tags_body(base(state)?, renames)
}

fn check_renames(renames: &[FavoriteTagRename]) -> Result<()> {
    let ids: Vec<u32> = renames.iter().map(|rename| rename.id).collect();
    check_ids(&ids, MAX_TAG_ENTRIES)?;
    renames
        .iter()
        .try_for_each(|rename| check_tag_name(&rename.name))
}

fn rename_tags_body(base: Vec<u8>, renames: &[FavoriteTagRename]) -> Result<Vec<u8>> {
    check_renames(renames)?;
    let entries = renames
        .iter()
        .map(|rename| {
            p::message(&[
                p::uint(1, u64::from(rename.id)),
                p::bytes(2, rename.name.as_bytes()),
            ])
        })
        .collect::<Result<_>>()?;
    record_list_body(base, entries)
}

pub(crate) fn delete_tags_request(state: &AccountState, ids: &[u32]) -> Result<Vec<u8>> {
    check_ids(ids, MAX_TAG_ENTRIES)?;
    delete_tags_body(base(state)?, ids)
}

fn delete_tags_body(base: Vec<u8>, ids: &[u32]) -> Result<Vec<u8>> {
    id_list_body(base, ids, MAX_TAG_ENTRIES)
}

pub(crate) fn star_request(state: &AccountState, id: u32, starred: bool) -> Result<Vec<u8>> {
    star_body(base(state)?, id, starred)
}

/// Request body of a star change: BaseRequest, item id, and 1 to star the item
/// or 2 to take its star away.
fn star_body(base: Vec<u8>, id: u32, starred: bool) -> Result<Vec<u8>> {
    check_ids(&[id], 1)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(id)),
        p::uint(3, if starred { 1 } else { 2 }),
    ])
}

/// The packed `int32` results of field `number`, also accepted unpacked.
fn packed_results(fields: &[p::Field], number: u32) -> Result<Vec<i32>> {
    let mut values = vec![];
    for field in fields.iter().filter(|field| field.number == number) {
        match &field.value {
            p::Value::Bytes(bytes) => {
                let mut at = 0;
                while at < bytes.len() {
                    values.push(super::int32_bits(p::read_varint(bytes, &mut at)?)? as i32);
                    ensure!(
                        values.len() <= MAX_REPLY_RECORDS,
                        "Favorites result count exceeds limit"
                    );
                }
            }
            p::Value::Varint(value) => values.push(super::int32_bits(*value)? as i32),
            _ => bail!("Invalid Favorites result"),
        }
        ensure!(
            values.len() <= MAX_REPLY_RECORDS,
            "Favorites result count exceeds limit"
        );
    }
    Ok(values)
}

/// The tags in the records of field `number`. A tag that does not parse is
/// left out; the tag stream delivers it.
fn reply_tags(fields: &[p::Field], number: u32) -> Result<Vec<FavoriteTagChange>> {
    let mut tags = vec![];
    for (index, record) in records(fields, number).enumerate() {
        ensure!(
            index < MAX_REPLY_RECORDS,
            "Favorites tag count exceeds limit"
        );
        if let Ok(tag) = tag_change(record?) {
            tags.push(tag);
        }
    }
    Ok(tags)
}

/// Results matched to `ids` by position: the server answers in request order.
fn positional(ids: &[u32], rets: &[i32]) -> Vec<FavoriteChangeResult> {
    ids.iter()
        .enumerate()
        .map(|(index, id)| FavoriteChangeResult {
            id: *id,
            ret: rets.get(index).copied(),
        })
        .collect()
}

/// Decode a delete reply for `ids`. Results are matched by id; a record for
/// an id not asked for, a second record for an id, or a record that does not
/// parse is ignored, which leaves that id without a result.
pub(crate) fn decode_delete(raw: &[u8], ids: &[u32]) -> Result<FavoriteChangeReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    let requested: BTreeSet<u32> = ids.iter().copied().collect();
    let mut rets = BTreeMap::new();
    for (index, record) in records(&fields, 3).enumerate() {
        ensure!(
            index < MAX_REPLY_RECORDS,
            "Favorites result count exceeds limit"
        );
        let Ok(result) = p::decode(record?) else {
            continue;
        };
        // The item id is read like the sync stream's: either the plain 32-bit
        // value or a sign-extended negative int32 is the same id.
        let (Ok(ret), Ok(id)) = (int32(&result, 1), int32(&result, 2).map(|id| id as u32)) else {
            continue;
        };
        if requested.contains(&id) {
            rets.entry(id).or_insert(ret);
        }
    }
    Ok(FavoriteChangeReply {
        results: ids
            .iter()
            .map(|id| FavoriteChangeResult {
                id: *id,
                ret: rets.get(id).copied(),
            })
            .collect(),
        tags: vec![],
        raw: raw.to_vec(),
    })
}

/// Decode a tag binding reply: the tags it created. In these records field 3
/// is 1 for a tag the request created, not the tag stream's deletion flag, so
/// none of them is a deletion.
pub(crate) fn decode_bind_tags(raw: &[u8]) -> Result<FavoriteChangeReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    let mut tags = reply_tags(&fields, 3)?;
    for tag in &mut tags {
        tag.deleted = false;
    }
    Ok(FavoriteChangeReply {
        results: vec![],
        tags,
        raw: raw.to_vec(),
    })
}

/// Decode a rename reply for `ids`, in request order: per-tag results, then
/// the renamed tags.
pub(crate) fn decode_rename_tags(raw: &[u8], ids: &[u32]) -> Result<FavoriteChangeReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    Ok(FavoriteChangeReply {
        results: positional(ids, &packed_results(&fields, 3)?),
        tags: reply_tags(&fields, 4)?,
        raw: raw.to_vec(),
    })
}

/// Decode a tag delete reply for `ids`, in request order.
pub(crate) fn decode_delete_tags(raw: &[u8], ids: &[u32]) -> Result<FavoriteChangeReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    Ok(FavoriteChangeReply {
        results: positional(ids, &packed_results(&fields, 3)?),
        tags: vec![],
        raw: raw.to_vec(),
    })
}

/// Decode a star reply for item `id`. Its `BaseResponse` accepts or refuses
/// the change. Field 2, the item's new XML, is left in
/// [`FavoriteChangeReply::raw`]: the item stream announces the change, and the
/// item's details carry the same XML with the rest of the item.
pub(crate) fn decode_star(raw: &[u8], id: u32) -> Result<FavoriteChangeReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    Ok(FavoriteChangeReply {
        results: positional(&[id], &[0]),
        tags: vec![],
        raw: raw.to_vec(),
    })
}

#[cfg(test)]
#[path = "favorites_writes_tests.rs"]
mod tests;
