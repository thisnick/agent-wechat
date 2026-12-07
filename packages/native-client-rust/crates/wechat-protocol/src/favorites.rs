//! Read-only favorite synchronization and detail decoding. The caller owns
//! the inventory and must commit each cursor only with all of its changes.
use crate::{protobuf as p, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SYNC_CGI: u16 = 400;
pub(crate) const SYNC_PATH: &str = "/cgi-bin/micromsg-bin/favsync";
pub(crate) const GET_CGI: u16 = 402;
pub(crate) const GET_PATH: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";
const MAX_KEY: usize = 8192;
/// Maximum identifiers per read-only detail request.
pub const BATCH_LIMIT: usize = 20;
const MAX_CHANGES: usize = 1024;

#[path = "favorites_mutation.rs"]
mod mutation;
pub(crate) use mutation::{add_reply, additive_tags, exact_batch_tags, valid_batch_tag_additions};
pub use mutation::{
    favorite_web_address, FavoriteTagBatchStatus, Write, BATCH_DELETE_LIMIT, BATCH_TAG_LIMIT,
};

#[path = "favorites_note.rs"]
mod note;
pub(crate) use note::favorite_pdf_bytes;
pub use note::{
    valid_favorite_pdf_name, FavoriteDirectChatMediaSource, FavoriteNoteLocation, MixedNoteBlock,
    MixedNoteDocument, MixedNoteIdentity, MixedNoteMediaFormat, MixedNoteMediaKind,
    MixedNoteMediaRef, MixedNoteOriginalUpload, MixedNoteThumbnailUpload, NoteDocumentUpload,
    NoteRegistration, TextNoteDocument, UploadedFavoriteChatMedia, UploadedMixedNote,
    UploadedMixedNoteAttachment, UploadedTextNote,
};

#[path = "favorites_note_revision.rs"]
pub(crate) mod note_revision;
pub use note_revision::{FavoriteNoteLayoutAsset, FavoriteNoteReplacement, FavoriteNoteRevision};

#[path = "favorite_upload_profile.rs"]
pub(crate) mod upload_profile;
pub use upload_profile::FavoriteUploadProfile;

#[path = "favorite_rsa_key.rs"]
pub(crate) mod rsa_key;

#[path = "favorite_storage_packet.rs"]
mod storage_packet;
pub use storage_packet::{
    prepare_favorite_storage_media, prepare_favorite_storage_pdf, FavoriteStorageDocumentPacket,
    FavoriteStorageOriginalUpload, FavoriteStorageThumbnailUpload,
};

#[path = "favorite_safe_route.rs"]
pub(crate) mod safe_route;
pub use safe_route::{FavoriteHtmlRouteCheck, FavoriteReadRoute, FavoriteSafeRoute};

#[path = "favorite_stream_integrity.rs"]
mod stream_integrity;
pub use stream_integrity::FavoriteStreamIntegrity;

/// Server-announced favorite metadata, including explicit tombstones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Favorite item identifier.
    pub id: u32,
    /// Protocol favorite item kind.
    pub kind: i32,
    /// Server-assigned item sequence number.
    pub sequence: u32,
    /// Last-updated Unix timestamp in seconds.
    pub updated: u32,
    /// Whether this record is an explicit tombstone.
    pub deleted: bool,
}

/// One selector-1 response. The key is opaque; never mix it with message or tag sync.
#[derive(PartialEq, Eq)]
pub struct Page {
    /// Opaque sync key for the next page.
    pub next_key: Vec<u8>,
    /// Whether more pages remain on the server.
    pub more: bool,
    /// Decoded favorite changes in this page.
    pub changes: Vec<Change>,
}

/// One requested payload, including its version for reconciliation.
pub struct Detail {
    /// Favorite item identifier.
    pub id: u32,
    /// Server-assigned item sequence number.
    pub sequence: u32,
    /// Last-updated Unix timestamp in seconds.
    pub updated: u32,
    /// Whether the item is deleted.
    pub deleted: bool,
    /// Raw UTF-8 `<favitem>` XML payload bytes.
    pub content: Vec<u8>,
}

pub(crate) fn sync_request(key: &[u8]) -> Result<Vec<u8>> {
    ensure!(key.len() <= MAX_KEY, "Favorite cursor too large");
    // Selector 1 reads items. Use the observed on-demand scene. This client
    // does not report star capability or submit pending re-upload acknowledgements.
    p::message(&[
        p::uint(1, 1),
        p::bytes(3, &p::buffer(key)),
        p::uint(4, 4),
        p::uint(5, 0),
        p::bytes(6, &p::uint(1, 0)),
        p::uint(7, 0),
    ])
}

fn opt_u32(fields: &[p::Field], number: u32) -> Result<Option<u32>> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(n)) => Ok(Some(u32::try_from(*n)?)),
        None => Ok(None),
        _ => bail!("Invalid favorite scalar"),
    }
}

fn i32_field(fields: &[p::Field], number: u32) -> Result<i32> {
    let n = p::scalar(fields, number)?;
    let v = n as i32;
    ensure!(n == v as i64 as u64, "Invalid signed favorite field");
    Ok(v)
}

fn records(fields: &[p::Field], number: u32) -> impl Iterator<Item = Result<&[u8]>> {
    fields
        .iter()
        .filter(move |f| f.number == number)
        .map(|f| match &f.value {
            p::Value::Bytes(v) => Ok(v.as_slice()),
            _ => bail!("Invalid favorite record"),
        })
}

pub(crate) fn sync_response(raw: &[u8], key: &[u8]) -> Result<Page> {
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::Favorites, i32_field(&f, 1)?)?;
    let more = opt_u32(&f, 4)?.unwrap_or_default() != 0;
    let command_list = p::optional_data(&f, 2)?;
    let mut changes = BTreeMap::<u32, Change>::new();
    if let Some(raw_commands) = command_list {
        let commands = p::decode(raw_commands)?;
        let count = opt_u32(&commands, 1)?.unwrap_or_default() as usize;
        ensure!(count <= MAX_CHANGES, "Too many favorite commands");
        let mut actual = 0;
        for cmd in records(&commands, 2) {
            actual += 1;
            ensure!(actual <= count, "Favorite command count mismatch");
            let cmd = p::decode(cmd?)?;
            ensure!(i32_field(&cmd, 1)? == 200, "Unsupported favorite command");
            let item = p::decode(&p::unbuffer(p::data(&cmd, 2)?)?)?;
            let id = u32::try_from(i32_field(&item, 1)?)?;
            let kind = i32_field(&item, 2)?;
            let flags = u32::try_from(p::scalar(&item, 3)?)?;
            let updated = u32::try_from(p::scalar(&item, 4)?)?;
            let sequence = u32::try_from(p::scalar(&item, 5)?)?;
            ensure!(
                id != 0 && (flags & 1 != 0 || kind > 0),
                "Invalid favorite change"
            );
            let change = Change {
                id,
                kind,
                sequence,
                updated,
                deleted: flags & 1 != 0,
            };
            match changes.get(&id) {
                Some(old) if old.sequence > sequence => {}
                Some(old) if old.sequence == sequence => {
                    ensure!(old == &change, "Conflicting favorite revisions");
                }
                _ => {
                    changes.insert(id, change);
                }
            }
        }
        ensure!(actual == count, "Favorite command count mismatch");
    }
    let cursor = p::optional_data(&f, 3)?.map(p::unbuffer).transpose()?;
    ensure!(
        !more && changes.is_empty() || cursor.as_ref().is_some_and(|v| !v.is_empty() && v != key),
        "Favorite sync cursor did not advance"
    );
    let next_key = cursor.unwrap_or_else(|| key.to_vec());
    ensure!(
        next_key.len() <= MAX_KEY && (key.is_empty() || !next_key.is_empty()),
        "Invalid favorite cursor"
    );
    Ok(Page {
        next_key,
        more,
        changes: changes.into_values().collect(),
    })
}

pub(crate) fn batch_request(base: &[u8], ids: &[u32]) -> Result<Vec<u8>> {
    batch_request_bytes(p::bytes(1, base), ids)
}

fn batch_request_bytes(base: Vec<u8>, ids: &[u32]) -> Result<Vec<u8>> {
    ensure!(
        !ids.is_empty() && ids.len() <= BATCH_LIMIT,
        "Invalid favorite batch size"
    );
    ensure!(
        ids.iter().all(|id| *id != 0) && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "Invalid favorite identifiers"
    );
    let packed_ids: Vec<u8> = ids
        .iter()
        .flat_map(|id| p::varint(u64::from(*id)))
        .collect();
    p::message(&[base, p::uint(2, ids.len() as u64), p::bytes(3, &packed_ids)])
}

pub(crate) fn batch_response(raw: &[u8], ids: &[u32]) -> Result<Vec<Detail>> {
    let f = p::decode(raw)?;
    let base = p::decode(p::data(&f, 1)?)?;
    ServiceRejected::check(Service::Favorites, i32_field(&base, 1)?)?;
    let count = opt_u32(&f, 2)?.unwrap_or_default() as usize;
    ensure!(count == ids.len(), "Incomplete favorite detail page");
    let requested: BTreeSet<u32> = ids.iter().copied().collect();
    let mut seen = BTreeSet::new();
    let mut items = Vec::with_capacity(count);
    for raw in records(&f, 3) {
        let obj = p::decode(raw?)?;
        let id = u32::try_from(p::scalar(&obj, 1)?)?;
        ensure!(
            requested.contains(&id) && seen.insert(id),
            "Unexpected favorite detail"
        );
        ServiceRejected::check(Service::Favorites, i32_field(&obj, 2)?)?;
        let flags = opt_u32(&obj, 4)?.unwrap_or_default();
        let updated = opt_u32(&obj, 5)?.unwrap_or_default();
        let sequence = opt_u32(&obj, 6)?.unwrap_or_default();
        let content = p::optional_data(&obj, 3)?.unwrap_or_default();
        // Native RPC bounds the whole payload; no XML leaves the bridge.
        ensure!(
            content.len() <= 2 * 1024 * 1024,
            "Favorite detail too large"
        );
        items.push(Detail {
            id,
            sequence,
            updated,
            deleted: flags & 1 != 0,
            content: content.to_vec(),
        });
    }
    ensure!(seen == requested, "Incomplete favorite detail page");
    Ok(items)
}

/// For confirming a positive AddFav acknowledgement only. An explicitly
/// successful zero-count page is not a detail or a successful confirmation.
pub(crate) fn registration_readback_response(raw: &[u8], id: u32) -> Result<Option<Detail>> {
    let fields = p::decode(raw)?;
    if fields.len() == 2 && opt_u32(&fields, 2)? == Some(0) {
        let base = p::decode(p::data(&fields, 1)?)?;
        ServiceRejected::check(Service::Favorites, i32_field(&base, 1)?)?;
        if base.len() == 1 {
            return Ok(None);
        }
    }
    batch_response(raw, &[id])?
        .pop()
        .map(Some)
        .ok_or_else(|| anyhow::anyhow!("Missing acknowledged favorite detail"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Golden byte sequences follow the shipped ARM64 serializer/parsers:
    // selector/scene and SKBuiltinBuffer length, CmdList/200, packed uint32 IDs.
    #[test]
    fn favorites_request_first_and_continue() {
        assert_eq!(
            sync_request(&[]).unwrap(),
            [8, 1, 26, 4, 8, 0, 18, 0, 32, 4, 40, 0, 50, 2, 8, 0, 56, 0]
        );
        assert_eq!(
            sync_request(&[1, 255]).unwrap(),
            [8, 1, 26, 6, 8, 2, 18, 2, 1, 255, 32, 4, 40, 0, 50, 2, 8, 0, 56, 0]
        );
        assert_eq!(
            batch_request(&[16, 42], &[1, 300]).unwrap(),
            [10, 2, 16, 42, 16, 2, 26, 3, 1, 172, 2]
        );
        assert!(batch_request(&[], &[1, 1]).is_err());
    }

    #[test]
    fn favorites_cursor_commands_and_stale_pages() {
        let raw = [
            8, 0, 18, 23, 8, 1, 18, 19, 8, 200, 1, 18, 14, 8, 10, 18, 10, 8, 42, 16, 1, 24, 1, 32,
            50, 40, 3, 26, 5, 8, 1, 18, 1, 7, 32, 1,
        ];
        let page = sync_response(&raw, &[]).unwrap();
        assert_eq!(page.next_key, [7]);
        assert!(page.more);
        assert_eq!(
            page.changes,
            [Change {
                id: 42,
                kind: 1,
                sequence: 3,
                updated: 50,
                deleted: true
            }]
        );
        assert!(sync_response(&raw, &[7]).is_err());
        let final_page = [8, 0, 18, 2, 8, 0, 26, 5, 8, 1, 18, 1, 8, 32, 0];
        let final_page = sync_response(&final_page, &[7]).unwrap();
        assert_eq!(final_page.next_key, [8]);
        assert!(!final_page.more);
        assert!(final_page.changes.is_empty());
        let mut unknown = raw;
        unknown[9] = 201;
        assert!(sync_response(&unknown, &[]).is_err());
        assert!(sync_response(&[8, 0, 32, 1], &[7]).is_err());
    }

    #[test]
    fn favorites_detail_reply_reconciles_exact_ids() {
        let reply = [
            10, 2, 8, 0, 16, 1, 26, 13, 8, 42, 16, 0, 26, 3, b'x', b'm', b'l', 40, 50, 48, 3,
        ];
        let result = batch_response(&reply, &[42]).unwrap();
        assert_eq!(
            (result[0].id, result[0].sequence, result[0].updated),
            (42, 3, 50)
        );
        assert_eq!(result[0].content, b"xml");
        assert!(batch_response(&reply, &[43]).is_err());
        assert!(batch_response(&reply[..6], &[42]).is_err());
        assert!(batch_response(&[10, 2, 8, 1], &[42]).is_err());
    }
}
