//! Favorites: storage usage (CGI 438), the item and tag sync streams
//! (CGI 400) and item details (CGI 402), plus the changes this crate can make:
//! deleting items and adding, removing, renaming and deleting tags (see
//! [`FavoriteChangeReply`]), adding a chat message (see
//! [`FavoriteChatItem`] and [`FavoriteAddRequest`]), with the uploads a
//! picture or video needs first (see [`PreparedFavoriteUpload`]), and
//! editing a note's text (see [`FavoriteStoredNote`] and
//! [`FavoriteEditReply`]).
//!
//! Read through [`crate::NativeClient::favorites_info`],
//! [`crate::NativeClient::favorites_sync_page`] and
//! [`crate::NativeClient::favorites_batch_get`].
//!
//! Each [`FavoriteSyncSelector`] has its own cursor, separate from message and
//! contact sync. The official client pages a stream like this: it asks for the
//! next page while the continue flag is set, stops at a page with no commands
//! without storing that page's key, and stores every other page's key together
//! with that page's changes. [`FavoriteSyncPage::continues`] and
//! [`FavoriteSyncPage::stores_key`] say the same thing for one page.
//!
//! Commands this build does not apply, and command payloads that do not parse,
//! are skipped rather than failing the page, as the official client skips them.
//! They come back in [`FavoriteSyncPage::skipped`] with their raw bytes so the
//! caller can keep them.
use crate::errors::{Service, ServiceRejected};
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const INFO_CGI: u16 = 438;
pub(crate) const INFO_PATH: &str = "/cgi-bin/micromsg-bin/getfavinfo";
pub(crate) const SYNC_CGI: u16 = 400;
pub(crate) const SYNC_PATH: &str = "/cgi-bin/micromsg-bin/favsync";
pub(crate) const BATCH_GET_CGI: u16 = 402;
pub(crate) const BATCH_GET_PATH: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";

/// Command id of an item change on the item stream.
const ITEM_COMMAND: i32 = 200;
/// Command id of a tag change on the tag stream.
const TAG_COMMAND: i32 = 229;

/// Most ids one detail read may ask for; the official client reads in batches
/// of this size.
pub const BATCH_GET_LIMIT: usize = 50;

/// Service code of a detail read the server refused until the account passes a
/// security check on the phone. The official client stops reading details
/// when it gets this code and does not retry. It arrives as a
/// [`ServiceRejected`] with [`Service::Favorites`].
pub const BATCH_GET_SECURITY_CHECK: i32 = 3006;

const MAX_SYNC_KEY: usize = 65536;
const MAX_SYNC_COMMANDS: usize = 4096;
const MAX_BATCH_RECORDS: usize = 1024;
const MAX_ITEM_XML: usize = 4 * 1024 * 1024;
const MAX_TAG_NAME: usize = 4096;

#[path = "favorites_writes.rs"]
mod writes;
pub use writes::*;

#[path = "favorites_add.rs"]
mod add;
pub use add::*;

#[path = "favorites_media.rs"]
mod media_files;
pub use media_files::*;

#[path = "favorites_download_types.rs"]
mod download_types;
pub use download_types::*;

/// Which Favorites stream a sync page reads. Each stream has its own cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteSyncSelector {
    /// Favorite items: ids, types, flags and update sequence, without detail.
    Items,
    /// Favorite tags: ids, names and deletion.
    Tags,
}

impl FavoriteSyncSelector {
    pub(crate) fn wire(self) -> u64 {
        match self {
            Self::Items => 1,
            Self::Tags => 4,
        }
    }

    fn command(self) -> i32 {
        match self {
            Self::Items => ITEM_COMMAND,
            Self::Tags => TAG_COMMAND,
        }
    }
}

/// Why a sync page is read, as the official client reports it to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteSyncScene {
    /// The Favorites view was opened.
    Opened,
    /// The server announced a Favorites change on the persistent connection.
    Notified,
    /// Catching up after login.
    Login,
}

impl FavoriteSyncScene {
    fn wire(self) -> u64 {
        match self {
            Self::Opened => 1,
            Self::Notified => 4,
            Self::Login => 5,
        }
    }
}

/// The account's Favorites storage usage and configuration (CGI 438).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoritesInfo {
    /// Bytes of Favorites storage in use.
    pub used_bytes: u64,
    /// Bytes of Favorites storage available to the account in total.
    pub total_bytes: u64,
    /// Whether the account uploads notes through the newer note channel.
    pub new_note_upload: bool,
    /// The complete reply.
    pub raw: Vec<u8>,
}

/// One item change from the item stream. It carries no detail: read that with
/// [`crate::NativeClient::favorites_batch_get`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteItemChange {
    /// Item id. The sync stream sends it as a signed 32-bit number and every
    /// other message as unsigned; this is the same 32 bits read as unsigned.
    pub id: u32,
    /// Item type.
    pub kind: i32,
    /// Item flags; bit 1 marks a change that removes the item.
    pub flag: u32,
    /// Last update, Unix seconds.
    pub update_time: u32,
    /// The item's update sequence number.
    pub update_seq: u32,
}

/// One tag change from the tag stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteTagChange {
    /// Tag id.
    pub id: u32,
    /// Tag name; may be empty on a deletion.
    pub name: String,
    /// True when the change removes the tag.
    pub deleted: bool,
    /// The tag's sequence number.
    pub seq: u32,
}

/// Why a sync command or detail record was skipped instead of applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteSkipReason {
    /// The command id is not one this build applies on the stream read.
    UnsupportedCommand,
    /// The payload or record did not parse, or broke a bound.
    Malformed,
    /// A detail record for an id that was not asked for.
    Unrequested,
    /// A second detail record for an id already returned in the same reply.
    Duplicate,
}

/// A sync command that was not applied. The page and its key still apply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteSkippedCommand {
    /// Command id as the server sent it.
    pub id: i32,
    /// The command payload, unwrapped from its length-prefixed buffer.
    pub payload: Vec<u8>,
    /// Why it was skipped.
    pub reason: FavoriteSkipReason,
}

/// One sync page (CGI 400).
#[derive(Clone, Serialize, Deserialize)]
pub struct FavoriteSyncPage {
    /// Item changes in server order; empty on the tag stream.
    pub items: Vec<FavoriteItemChange>,
    /// Tag changes in server order; empty on the item stream.
    pub tags: Vec<FavoriteTagChange>,
    /// Commands skipped instead of applied, in server order.
    pub skipped: Vec<FavoriteSkippedCommand>,
    /// The stream's next key. Store it only when [`Self::stores_key`] is true.
    pub next_key: Vec<u8>,
    /// The server's continue flag.
    pub more: bool,
    /// The complete reply.
    pub raw: Vec<u8>,
}

impl FavoriteSyncPage {
    /// True when the page carried no commands at all, applied or skipped.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.tags.is_empty() && self.skipped.is_empty()
    }

    /// True when the caller should read another page from [`Self::next_key`]:
    /// the continue flag is set and the page carried commands.
    pub fn continues(&self) -> bool {
        self.more && !self.is_empty()
    }

    /// True when [`Self::next_key`] should be stored together with this page's
    /// changes. A page with no commands ends paging and its key is not stored.
    pub fn stores_key(&self) -> bool {
        !self.is_empty()
    }
}

/// One item detail returned by CGI 402.
#[derive(Clone, Serialize, Deserialize)]
pub struct FavoriteObject {
    /// Item id.
    pub id: u32,
    /// Per-item result; non-zero means the server returned no usable detail
    /// for this item, which is not a failure of the whole read.
    pub status: i32,
    /// The item's `<favitem>` XML; empty when the server sent none.
    pub xml: String,
    /// Item flags; see [`Self::deleted`].
    pub flag: u32,
    /// Last update, Unix seconds.
    pub update_time: u32,
    /// The item's update sequence number.
    pub update_seq: u32,
    /// How many times the item has been changed: 1 when it is created, one
    /// more for each later change on the server.
    pub edit_count: u32,
}

impl FavoriteObject {
    /// True when the item's flags mark it removed.
    pub fn deleted(&self) -> bool {
        self.flag & 1 != 0
    }
}

/// A detail record that was not used.
#[derive(Clone, Serialize, Deserialize)]
pub struct FavoriteSkippedObject {
    /// Item id, when the record carried a readable one.
    pub id: Option<u32>,
    /// The record's bytes.
    pub record: Vec<u8>,
    /// Why it was skipped.
    pub reason: FavoriteSkipReason,
}

/// The reply to one detail read (CGI 402). Items may come back in any order.
#[derive(Clone, Serialize, Deserialize)]
pub struct FavoriteBatch {
    /// Details for requested ids, in server order. Only those with a zero
    /// [`FavoriteObject::status`] carry usable detail.
    pub objects: Vec<FavoriteObject>,
    /// Records that were not used.
    pub skipped: Vec<FavoriteSkippedObject>,
    /// Requested ids with no entry in [`Self::objects`], in request order.
    /// They stay pending.
    pub missing: Vec<u32>,
    /// The complete reply.
    pub raw: Vec<u8>,
}

/// Read an optional varint field; absent reads as zero.
fn varint(fields: &[p::Field], number: u32) -> Result<u64> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(value)) => Ok(*value),
        None => Ok(0),
        _ => bail!("Invalid Favorites field {number}"),
    }
}

fn uint32(fields: &[p::Field], number: u32) -> Result<u32> {
    u32::try_from(varint(fields, number)?).context("Favorites field exceeds 32 bits")
}

/// The 32 bits of a protobuf `int32`, which arrives either sign-extended to 64
/// bits (negative values) or as a plain 32-bit varint.
fn int32_bits(value: u64) -> Result<u32> {
    ensure!(
        value <= u64::from(u32::MAX) || value >> 31 == u64::MAX >> 31,
        "Favorites field is not a 32-bit integer"
    );
    Ok(value as u32)
}

fn int32(fields: &[p::Field], number: u32) -> Result<i32> {
    Ok(int32_bits(varint(fields, number)?)? as i32)
}

fn records(fields: &[p::Field], number: u32) -> impl Iterator<Item = Result<&[u8]>> {
    fields
        .iter()
        .filter(move |field| field.number == number)
        .map(|field| match &field.value {
            p::Value::Bytes(bytes) => Ok(bytes.as_slice()),
            _ => bail!("Invalid Favorites record"),
        })
}

pub(crate) fn info_request(state: &AccountState) -> Result<Vec<u8>> {
    info_body(wire::base_request(&state.device, state.uin, 0)?)
}

fn info_body(base: Vec<u8>) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, &base)])
}

pub(crate) fn decode_info(raw: &[u8]) -> Result<FavoritesInfo> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    // Fields 4 to 10 exist; the official client does not read them.
    let new_note_upload = match p::optional_data(&fields, 11)? {
        Some(config) => int32(&p::decode(config)?, 2)? != 0,
        None => false,
    };
    Ok(FavoritesInfo {
        used_bytes: varint(&fields, 2)?,
        total_bytes: varint(&fields, 3)?,
        new_note_upload,
        raw: raw.to_vec(),
    })
}

/// The sync request carries no BaseRequest: selector, key buffer and scene only.
pub(crate) fn sync_request(
    selector: FavoriteSyncSelector,
    key: &[u8],
    scene: FavoriteSyncScene,
) -> Result<Vec<u8>> {
    ensure!(
        key.len() <= MAX_SYNC_KEY,
        "Favorites sync key exceeds limit"
    );
    p::message(&[
        p::uint(1, selector.wire()),
        p::bytes(3, &p::buffer(key)),
        p::uint(4, scene.wire()),
    ])
}

fn item_change(payload: &[u8]) -> Result<FavoriteItemChange> {
    let fields = p::decode(payload)?;
    let id = match p::optional(&fields, 1)? {
        Some(p::Value::Varint(value)) => int32_bits(*value)?,
        _ => bail!("Favorites item change has no id"),
    };
    ensure!(id != 0, "Favorites item change has no id");
    Ok(FavoriteItemChange {
        id,
        kind: int32(&fields, 2)?,
        flag: uint32(&fields, 3)?,
        update_time: uint32(&fields, 4)?,
        update_seq: uint32(&fields, 5)?,
    })
}

fn tag_change(payload: &[u8]) -> Result<FavoriteTagChange> {
    let fields = p::decode(payload)?;
    let id = uint32(&fields, 1)?;
    ensure!(id != 0, "Favorites tag change has no id");
    let name = p::optional_data(&fields, 2)?.unwrap_or_default();
    ensure!(
        name.len() <= MAX_TAG_NAME,
        "Favorites tag name exceeds limit"
    );
    Ok(FavoriteTagChange {
        id,
        name: std::str::from_utf8(name)?.to_owned(),
        deleted: uint32(&fields, 3)? != 0,
        seq: uint32(&fields, 4)?,
    })
}

impl FavoriteSyncPage {
    fn push(&mut self, selector: FavoriteSyncSelector, id: i32, payload: Vec<u8>) {
        let skip = |reason| FavoriteSkippedCommand {
            id,
            payload: payload.clone(),
            reason,
        };
        if id != selector.command() {
            self.skipped
                .push(skip(FavoriteSkipReason::UnsupportedCommand));
            return;
        }
        match selector {
            FavoriteSyncSelector::Items => match item_change(&payload) {
                Ok(item) => self.items.push(item),
                Err(_) => self.skipped.push(skip(FavoriteSkipReason::Malformed)),
            },
            FavoriteSyncSelector::Tags => match tag_change(&payload) {
                Ok(tag) => self.tags.push(tag),
                Err(_) => self.skipped.push(skip(FavoriteSkipReason::Malformed)),
            },
        }
    }
}

/// Decode one sync page. A malformed reply or command envelope fails the page;
/// a command whose payload does not parse is skipped.
pub(crate) fn decode_sync_page(
    raw: &[u8],
    selector: FavoriteSyncSelector,
) -> Result<FavoriteSyncPage> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, int32(&fields, 1)?)?;
    let next_key = p::optional_data(&fields, 3)?
        .map(p::unbuffer)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        next_key.len() <= MAX_SYNC_KEY,
        "Favorites sync key exceeds limit"
    );
    // Field 5 is unused and field 6 lists re-upload tasks, which this build
    // does not act on.
    let mut page = FavoriteSyncPage {
        items: vec![],
        tags: vec![],
        skipped: vec![],
        next_key,
        more: uint32(&fields, 4)? != 0,
        raw: raw.to_vec(),
    };
    let Some(list) = p::optional_data(&fields, 2)? else {
        return Ok(page);
    };
    let list = p::decode(list)?;
    ensure!(
        usize::try_from(uint32(&list, 1)?)? <= MAX_SYNC_COMMANDS,
        "Favorites command count exceeds limit"
    );
    for (index, record) in records(&list, 2).enumerate() {
        ensure!(
            index < MAX_SYNC_COMMANDS,
            "Favorites command count exceeds limit"
        );
        let command = p::decode(record?)?;
        let id = int32(&command, 1)?;
        let payload = p::optional_data(&command, 2)?
            .map(p::unbuffer)
            .transpose()?
            .unwrap_or_default();
        page.push(selector, id, payload);
    }
    Ok(page)
}

fn check_batch_ids(ids: &[u32]) -> Result<()> {
    ensure!(
        !ids.is_empty() && ids.len() <= BATCH_GET_LIMIT,
        "Favorites detail read needs 1 to {BATCH_GET_LIMIT} ids"
    );
    ensure!(
        !ids.contains(&0) && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "Favorites detail ids must be distinct and non-zero"
    );
    Ok(())
}

pub(crate) fn batch_get_request(state: &AccountState, ids: &[u32]) -> Result<Vec<u8>> {
    check_batch_ids(ids)?;
    batch_get_body(wire::base_request(&state.device, state.uin, 0)?, ids)
}

fn batch_get_body(base: Vec<u8>, ids: &[u32]) -> Result<Vec<u8>> {
    check_batch_ids(ids)?;
    let packed: Vec<u8> = ids
        .iter()
        .flat_map(|id| p::varint(u64::from(*id)))
        .collect();
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, ids.len() as u64),
        p::bytes(3, &packed),
    ])
}

fn object(record: &[u8]) -> Result<FavoriteObject> {
    let fields = p::decode(record)?;
    let xml = p::optional_data(&fields, 3)?.unwrap_or_default();
    ensure!(
        xml.len() <= MAX_ITEM_XML,
        "Favorites item XML exceeds limit"
    );
    // Fields 8 to 10 are not read.
    Ok(FavoriteObject {
        id: uint32(&fields, 1)?,
        status: int32(&fields, 2)?,
        xml: std::str::from_utf8(xml)?.to_owned(),
        flag: uint32(&fields, 4)?,
        update_time: uint32(&fields, 5)?,
        update_seq: uint32(&fields, 6)?,
        edit_count: uint32(&fields, 7)?,
    })
}

/// Decode one detail reply for `ids`. A non-zero per-item status, an
/// unrequested id or a record that does not parse is reported per item.
pub(crate) fn decode_batch(raw: &[u8], ids: &[u32]) -> Result<FavoriteBatch> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, p::base_code(&fields)?)?;
    let requested: BTreeSet<u32> = ids.iter().copied().collect();
    let mut returned = BTreeSet::new();
    let (mut objects, mut skipped) = (vec![], vec![]);
    for (index, record) in records(&fields, 3).enumerate() {
        ensure!(
            index < MAX_BATCH_RECORDS,
            "Favorites detail count exceeds limit"
        );
        let record = record?;
        let skip = |id, reason| FavoriteSkippedObject {
            id,
            record: record.to_vec(),
            reason,
        };
        match object(record) {
            Err(_) => {
                let id = p::decode(record)
                    .ok()
                    .and_then(|fields| uint32(&fields, 1).ok());
                skipped.push(skip(id, FavoriteSkipReason::Malformed));
            }
            Ok(item) if !requested.contains(&item.id) => {
                skipped.push(skip(Some(item.id), FavoriteSkipReason::Unrequested));
            }
            Ok(item) if !returned.insert(item.id) => {
                skipped.push(skip(Some(item.id), FavoriteSkipReason::Duplicate));
            }
            Ok(item) => objects.push(item),
        }
    }
    Ok(FavoriteBatch {
        objects,
        skipped,
        missing: ids
            .iter()
            .copied()
            .filter(|id| !returned.contains(id))
            .collect(),
        raw: raw.to_vec(),
    })
}

#[cfg(test)]
#[path = "favorites_tests.rs"]
mod tests;
