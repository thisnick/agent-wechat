//! Media attachments in Favorites notes (create and edit): input contracts,
//! validation, resolving staged uploads and chat messages outside the account
//! lock, thumbnail/duration preparation, and batched CGI 8756 + CDN upload.
use super::*;
use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeSet;
use ts_rs::TS;
use wechat_error::{codes, ErrorCode};
use wechat_protocol::favorites::{
    favorite_file_key, favorite_note_body_digest, favorite_note_html, next_favorite_note_html_id,
    FavoriteFastUploadCheck, FavoriteFastUploadResult, FavoriteFileDigest, FavoriteFileType,
    FavoriteNoteMediaItem, FavoriteNoteMediaKind, FavoriteNotePart, FavoriteRichNoteEdit,
    FavoriteRichNoteItem, FavoriteStoredNote, PreparedFavoriteSource, CHECK_LIMIT,
    NOTE_FILE_SIZE_LIMIT, NOTE_LINE_LIMIT, NOTE_MEDIA_LIMIT, NOTE_TEXT_LIMIT,
};

#[path = "favorites_note_media_prepare.rs"]
mod prepare;
#[path = "favorites_note_recording.rs"]
pub(super) mod recording;

/// One ordered block in a Favorites note's `blocks` list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum FavoriteNoteBlock {
    /// Bold paragraphs.
    Bold {
        /// Plain text, with a new paragraph at each line break.
        text: String,
    },
    /// Highlighted paragraphs.
    Highlight {
        /// Plain text, with a new paragraph at each line break.
        text: String,
    },
    /// A numbered or bulleted list with one item per line.
    List {
        /// Newline-separated items, without list markers.
        text: String,
        /// Use numbers when true and bullets when false.
        ordered: bool,
    },
    /// A single checkable task.
    Todo {
        /// Single-line task description.
        text: String,
        /// Initial completion state of the task.
        checked: bool,
    },
    /// A horizontal rule.
    Divider {},
    /// A map pin for a new note, in millionths of a degree.
    #[serde(rename_all = "camelCase")]
    Location {
        /// Latitude from -90,000,000 through 90,000,000.
        latitude_e6: i32,
        /// Longitude from -180,000,000 through 180,000,000.
        longitude_e6: i32,
        /// Address displayed with the pin.
        label: String,
    },
    /// A staged WAV or native Speex recording for a new note.
    #[serde(rename_all = "camelCase")]
    Recording {
        /// Upload ID for a .wav file or raw .speex with 60-byte wideband frames.
        source_id: String,
        /// Duration in milliseconds, within one 20 ms frame of the recording.
        duration_ms: u32,
    },
    /// Text paragraphs. Each line becomes a paragraph and empty lines are kept.
    Text {
        /// The text to insert. Across all text blocks in the note, at most
        /// 100,000 characters total and 10,000 characters per line.
        text: String,
    },
    /// A picture staged through `POST /v1/accounts/{account}/uploads`.
    #[serde(rename_all = "camelCase")]
    Image {
        /// Upload ID returned by `POST /v1/accounts/{account}/uploads`.
        source_id: String,
    },
    /// A video staged through `POST /v1/accounts/{account}/uploads`.
    #[serde(rename_all = "camelCase")]
    Video {
        /// Upload ID returned by `POST /v1/accounts/{account}/uploads`.
        source_id: String,
    },
    /// A file staged through `POST /v1/accounts/{account}/uploads`.
    #[serde(rename_all = "camelCase")]
    File {
        /// Upload ID returned by `POST /v1/accounts/{account}/uploads`.
        source_id: String,
    },
    /// A picture, video or file copied from an existing chat message.
    #[serde(rename_all = "camelCase")]
    Message {
        /// Message ID from the message list (picture, video or file message).
        message_id: String,
    },
    /// An existing picture, video or file kept from the note being edited.
    /// Valid only on `PUT /v1/accounts/{account}/favorites/{id}/note`.
    #[serde(rename_all = "camelCase")]
    Existing {
        /// Stored attachment `dataId`, from `GET /v1/accounts/{account}/favorites/{id}`.
        data_id: String,
    },
}

/// Content for creating a Favorites note (`POST /v1/accounts/{account}/favorites`)
/// or replacing one (`PUT /v1/accounts/{account}/favorites/{id}/note`).
/// Give either `text` or `blocks`, not both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct FavoriteNoteInput {
    /// Plain text for the note. When creating a note, produces a text-only note.
    /// When editing a note, replaces its text while keeping every stored media
    /// attachment after the text. Each line becomes a paragraph; empty lines
    /// are kept. At most 100,000 characters, and 10,000 in one line.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Ordered text and media blocks for the note (at most 30 media attachments).
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<FavoriteNoteBlock>>,
}

/// Validated note input: either plain text or an ordered block list.
pub(super) enum ValidatedNoteInput<'a> {
    Text(&'a str),
    Blocks(&'a [FavoriteNoteBlock]),
}

/// One newly added media attachment whose streaming file, digests, optional
/// thumbnail and metadata are prepared and ready to check with CGI 8756 and
/// upload on a miss.
#[derive(Clone)]
pub(super) struct PreparedNoteMedia {
    pub(super) kind: FavoriteNoteMediaKind,
    pub(super) format: String,
    pub(super) title: String,
    pub(super) duration: u32,
    pub(super) data: Arc<crate::media::plain::PlainFile>,
    pub(super) digest: FavoriteFileDigest,
    pub(super) thumb: Option<Vec<u8>>,
    /// The chat message this media came from (a `message` block), if any. A
    /// conflict-copy dedup key names the message instead of the bytes, so a
    /// retry still matches when a different cached copy of the same message
    /// (for example the original instead of the standard size) is picked.
    pub(super) source_message: Option<String>,
}

/// One ordered block after resolving every staged upload and chat message.
#[derive(Clone)]
pub(super) enum PreparedNoteBlock {
    Layout(FavoriteNotePart),
    Location {
        latitude_e6: i32,
        longitude_e6: i32,
        label: String,
    },
    Text(String),
    NewMedia(Box<PreparedNoteMedia>),
    Existing(String),
}

/// Resolved edit input passed into the edit step under the account lock.
#[derive(Clone)]
pub(super) enum PreparedNoteEdit {
    Text(String),
    Blocks(Vec<PreparedNoteBlock>),
}

/// Validate a [`FavoriteNoteInput`] before any I/O or lock acquisition.
pub(super) fn validate_note_input(
    input: &FavoriteNoteInput,
    allow_existing: bool,
) -> Result<ValidatedNoteInput<'_>> {
    match (&input.text, &input.blocks) {
        (Some(text), None) => {
            super::add::check_note_text(text)?;
            Ok(ValidatedNoteInput::Text(text))
        }
        (None, Some(blocks)) => {
            check_note_blocks(blocks, allow_existing)?;
            Ok(ValidatedNoteInput::Blocks(blocks))
        }
        _ => bail!(codes::INVALID_FAVORITE_NOTE),
    }
}

/// Validate a note's ordered block list against the official editor limits.
pub(super) fn check_note_blocks(blocks: &[FavoriteNoteBlock], allow_existing: bool) -> Result<()> {
    let mut total_chars = 0usize;
    let mut has_text = false;
    let mut media_count = 0usize;
    let mut seen_existing = BTreeSet::new();
    for block in blocks {
        match block {
            FavoriteNoteBlock::Location {
                latitude_e6,
                longitude_e6,
                label,
            } => {
                ensure!(
                    !allow_existing
                        && latitude_e6.unsigned_abs() <= 90_000_000
                        && longitude_e6.unsigned_abs() <= 180_000_000
                        && label.chars().count() <= NOTE_LINE_LIMIT
                        && !label.contains('\0'),
                    codes::INVALID_FAVORITE_NOTE
                );
                media_count += 1;
            }
            FavoriteNoteBlock::Recording {
                source_id,
                duration_ms,
            } => {
                ensure!(
                    !allow_existing && *duration_ms > 0 && !source_id.trim().is_empty(),
                    codes::INVALID_FAVORITE_NOTE
                );
                media_count += 1;
            }
            FavoriteNoteBlock::Divider {} => {}
            FavoriteNoteBlock::Bold { text }
            | FavoriteNoteBlock::Highlight { text }
            | FavoriteNoteBlock::Todo { text, .. }
            | FavoriteNoteBlock::List { text, .. }
            | FavoriteNoteBlock::Text { text } => {
                if matches!(block, FavoriteNoteBlock::Todo { .. }) {
                    ensure!(!text.contains(['\r', '\n']), codes::INVALID_FAVORITE_TEXT);
                }
                ensure!(!text.contains('\0'), codes::INVALID_FAVORITE_TEXT);
                total_chars = total_chars.saturating_add(text.chars().count());
                ensure!(total_chars <= NOTE_TEXT_LIMIT, codes::INVALID_FAVORITE_TEXT);
                for line in text.split(['\r', '\n']) {
                    ensure!(
                        line.chars().count() <= NOTE_LINE_LIMIT,
                        codes::INVALID_FAVORITE_TEXT
                    );
                    if !line.is_empty() {
                        has_text = true;
                    }
                }
            }
            FavoriteNoteBlock::Image { source_id }
            | FavoriteNoteBlock::Video { source_id }
            | FavoriteNoteBlock::File { source_id } => {
                ensure!(!source_id.trim().is_empty(), codes::INVALID_FAVORITE_NOTE);
                media_count += 1;
            }
            FavoriteNoteBlock::Message { message_id } => {
                ensure!(!message_id.trim().is_empty(), codes::INVALID_FAVORITE_NOTE);
                media_count += 1;
            }
            FavoriteNoteBlock::Existing { data_id } => {
                ensure!(
                    allow_existing
                        && !data_id.trim().is_empty()
                        && seen_existing.insert(data_id.as_str()),
                    codes::INVALID_FAVORITE_NOTE
                );
                media_count += 1;
            }
        }
        ensure!(
            media_count <= NOTE_MEDIA_LIMIT,
            codes::FAVORITE_NOTE_MEDIA_LIMIT
        );
    }
    ensure!(has_text || media_count > 0, codes::INVALID_FAVORITE_NOTE);
    Ok(())
}

/// Enforce the official 0-byte and 200 MiB Favorites per-file limits.
pub(super) fn check_note_file_size(byte_length: u64, empty_code: ErrorCode) -> Result<()> {
    ensure!(byte_length > 0, empty_code);
    ensure!(
        byte_length <= NOTE_FILE_SIZE_LIMIT,
        codes::FAVORITE_MEDIA_TOO_LARGE
    );
    Ok(())
}

impl Core {
    /// Check all unplaced files (body `.htm`, new media data and new thumbnails)
    /// against the Favorites CDN in batches of [`CHECK_LIMIT`] (CGI 8756) and
    /// upload only the misses. Carried-over items that already have CDN files
    /// are left untouched.
    pub(super) fn attach_favorite_rich_note_files(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        item: &mut FavoriteRichNoteItem,
        media_bytes: &[Option<PreparedNoteMedia>],
    ) -> Result<()> {
        let html = item.html()?;
        let source_type = item.source_type().code();
        let source_id = item.source_id.clone();
        let pending = collect_pending_uploads(item, &html, media_bytes)?;
        if pending.is_empty() {
            return Ok(());
        }
        let checks: Vec<_> = pending
            .iter()
            .map(|entry| FavoriteFastUploadCheck {
                data_id: format!(
                    "{}{}",
                    entry.data_id,
                    if entry.thumbnail { "1" } else { "0" }
                ),
                digest: entry.digest.clone(),
                source_type,
                source_id: source_id.clone(),
            })
            .collect();
        let found = self.batch_check_fast_upload(account, call, &checks)?;
        for (entry, check) in pending.into_iter().zip(&checks) {
            let mut file = match super::add::found_file(&found, check) {
                Some(file) => file,
                None => {
                    let key =
                        favorite_file_key(&entry.data_id, &entry.digest.full_md5, entry.thumbnail);
                    let prepared = prepare_pending_upload(&entry, &html, media_bytes, &key)?;
                    call.fetch(self, account, |state| {
                        self.account_upstream(account)?
                            .favorites_upload(state, &prepared)
                    })?
                    .context(codes::FAVORITE_MEDIA_UPLOAD_FAILED)?
                }
            };
            // Keep the body's unpadded head256md5 regardless of upload or fast-hit.
            file.digest = entry.digest;
            assign_uploaded_file(item, entry.target, file);
        }
        Ok(())
    }

    fn batch_check_fast_upload(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        checks: &[FavoriteFastUploadCheck],
    ) -> Result<Vec<FavoriteFastUploadResult>> {
        let mut found = Vec::new();
        for chunk in checks.chunks(CHECK_LIMIT) {
            match call.fetch(self, account, |state| {
                self.account_upstream(account)?
                    .favorites_check_fast_upload(state, chunk)
            })? {
                Ok(results) => found.extend(results),
                Err(error) if authentication_required(&error) => return Err(error),
                // A failed check only means every file in this batch is uploaded.
                Err(_) => {}
            }
        }
        Ok(found)
    }
}

enum UploadTarget {
    Body,
    MediaData(usize),
    MediaThumb(usize),
}

struct PendingNoteUpload {
    target: UploadTarget,
    data_id: String,
    thumbnail: bool,
    file_type: FavoriteFileType,
    digest: FavoriteFileDigest,
}

fn collect_pending_uploads(
    item: &FavoriteRichNoteItem,
    html: &str,
    media_bytes: &[Option<PreparedNoteMedia>],
) -> Result<Vec<PendingNoteUpload>> {
    let mut pending = Vec::new();
    if item.body.is_none() {
        pending.push(PendingNoteUpload {
            target: UploadTarget::Body,
            data_id: item.body_data_id.clone(),
            thumbnail: false,
            file_type: FavoriteFileType::Image,
            digest: favorite_note_body_digest(html.as_bytes())?,
        });
    }
    for (idx, media) in item.media_items().enumerate() {
        let prepared = media_bytes.get(idx).and_then(|slot| slot.as_ref());
        if media.data.is_none() {
            let digest = prepared
                .map(|p| p.digest.clone())
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            pending.push(PendingNoteUpload {
                target: UploadTarget::MediaData(idx),
                data_id: media.data_id.clone(),
                thumbnail: false,
                file_type: media.kind.file_type(),
                digest,
            });
        }
        if media.thumb.is_none() && media.kind != FavoriteNoteMediaKind::File {
            if let Some(thumb) = prepared.and_then(|p| p.thumb.as_deref()) {
                if let Ok(digest) = FavoriteFileDigest::of(thumb) {
                    pending.push(PendingNoteUpload {
                        target: UploadTarget::MediaThumb(idx),
                        data_id: media.data_id.clone(),
                        thumbnail: true,
                        file_type: media.kind.file_type(),
                        digest,
                    });
                }
            }
        }
    }
    Ok(pending)
}

fn prepare_pending_upload(
    entry: &PendingNoteUpload,
    html: &str,
    media_bytes: &[Option<PreparedNoteMedia>],
    key: &str,
) -> Result<PreparedFavoriteSource> {
    match &entry.target {
        UploadTarget::Body => {
            PreparedFavoriteSource::from_bytes(html.as_bytes(), entry.file_type, key)
        }
        UploadTarget::MediaData(idx) => {
            let prepared = media_bytes
                .get(*idx)
                .and_then(|slot| slot.as_ref())
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            let file = prepared
                .data
                .open()
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            PreparedFavoriteSource::from_file(file, prepared.digest.clone(), entry.file_type, key)
        }
        UploadTarget::MediaThumb(idx) => {
            let thumb = media_bytes
                .get(*idx)
                .and_then(|slot| slot.as_ref())
                .and_then(|p| p.thumb.as_deref())
                .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            PreparedFavoriteSource::from_bytes(thumb, entry.file_type, key)
        }
    }
}

fn assign_uploaded_file(
    item: &mut FavoriteRichNoteItem,
    target: UploadTarget,
    file: wechat_protocol::favorites::FavoriteCdnFile,
) {
    match target {
        UploadTarget::Body => item.body = Some(file),
        UploadTarget::MediaData(idx) => {
            if let Some(media) = item.media_items_mut().nth(idx) {
                media.data = Some(file);
            }
        }
        UploadTarget::MediaThumb(idx) => {
            if let Some(media) = item.media_items_mut().nth(idx) {
                media.thumb = Some(file);
            }
        }
    }
}

/// Build the initial [`FavoriteNoteMediaItem`] shell for a newly prepared
/// attachment, with fresh `data_id` and `html_id` and empty CDN slots.
/// `data_source_id` is left empty so the XML writer derives it from the note's
/// own `source_id` (including when converted into a conflict copy).
pub(super) fn new_note_media_item(
    prepared: &PreparedNoteMedia,
    data_id: String,
    html_id: String,
) -> FavoriteNoteMediaItem {
    FavoriteNoteMediaItem {
        kind: prepared.kind,
        data_id,
        html_id,
        data_source_id: String::new(),
        format: prepared.format.clone(),
        title: prepared.title.clone(),
        desc: wechat_protocol::favorites::favorite_note_size_desc(u64::from(prepared.digest.size)),
        duration: prepared.duration,
        data: None,
        thumb: None,
        carried_over: false,
    }
}

/// Build a [`FavoriteRichNoteEdit`] and parallel `media_bytes` list from a
/// stored editable note and a [`PreparedNoteEdit`]. When `reuse` is provided
/// (post-upload re-read after the row changed), already-uploaded new media CDN
/// files and—when `keep_body` is true—the already-uploaded body are reused.
pub(super) fn build_rich_edit(
    note: &FavoriteStoredNote,
    plan: &PreparedNoteEdit,
    device_id: &str,
    reuse: Option<(&FavoriteRichNoteEdit, bool)>,
) -> Result<(FavoriteRichNoteEdit, Vec<Option<PreparedNoteMedia>>)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64);
    let mut used_data_ids = BTreeSet::new();
    let mut used_html_ids = BTreeSet::new();
    for item in &note.media {
        used_data_ids.insert(item.data_id.clone());
        used_html_ids.insert(item.html_id.clone());
    }
    let body_data_id = match reuse {
        Some((prev, true)) => {
            used_data_ids.insert(prev.item.body_data_id.clone());
            prev.item.body_data_id.clone()
        }
        _ => super::add::unique_data_id(now, &mut used_data_ids),
    };
    let text_data_id = match reuse {
        Some((prev, _)) => {
            used_data_ids.insert(prev.item.text_data_id.clone());
            prev.item.text_data_id.clone()
        }
        None => super::add::unique_data_id(now, &mut used_data_ids),
    };
    match plan {
        PreparedNoteEdit::Text(text) => {
            ensure!(
                note.media.len() <= NOTE_MEDIA_LIMIT,
                codes::FAVORITE_NOTE_MEDIA_LIMIT
            );
            let mut edit =
                note.edit_text_keeping_media(text, device_id, &body_data_id, &text_data_id)?;
            if let Some((prev, true)) = reuse {
                edit.item.body = prev.item.body.clone();
            }
            let media_bytes = vec![None; note.media.len()];
            Ok((edit, media_bytes))
        }
        PreparedNoteEdit::Blocks(blocks) => {
            let prev_new: Vec<&FavoriteNoteMediaItem> = reuse
                .map(|(prev, _)| {
                    prev.item
                        .media_items()
                        .filter(|item| !item.carried_over)
                        .collect()
                })
                .unwrap_or_default();
            let mut prev_new_index = 0usize;
            let mut parts = Vec::with_capacity(blocks.len());
            let mut media_bytes = Vec::new();
            for block in blocks {
                match block {
                    PreparedNoteBlock::Layout(part) => parts.push(part.clone()),
                    PreparedNoteBlock::Location { .. } => bail!(codes::INVALID_FAVORITE_NOTE),
                    PreparedNoteBlock::Text(text) => {
                        parts.push(FavoriteNotePart::Text(text.clone()))
                    }
                    PreparedNoteBlock::Existing(data_id) => {
                        let stored = note
                            .media
                            .iter()
                            .find(|item| item.data_id == *data_id)
                            .context(codes::FAVORITE_NOTE_ITEM_NOT_FOUND)?;
                        let mut kept = stored.clone();
                        kept.carried_over = true;
                        parts.push(FavoriteNotePart::Media(Box::new(kept)));
                        media_bytes.push(None);
                    }
                    PreparedNoteBlock::NewMedia(prepared) => {
                        let reused = prev_new.get(prev_new_index).copied();
                        prev_new_index += 1;
                        let data_id = match reused {
                            Some(prev) if used_data_ids.insert(prev.data_id.clone()) => {
                                prev.data_id.clone()
                            }
                            _ => super::add::unique_data_id(now, &mut used_data_ids),
                        };
                        let html_id = match reused {
                            Some(prev) if used_html_ids.insert(prev.html_id.clone()) => {
                                prev.html_id.clone()
                            }
                            _ => {
                                let next = next_favorite_note_html_id(
                                    used_html_ids.iter().map(String::as_str),
                                );
                                used_html_ids.insert(next.clone());
                                next
                            }
                        };
                        let mut item = new_note_media_item(prepared, data_id, html_id);
                        if let Some(prev) = reused {
                            item.data = prev.data.clone();
                            item.thumb = prev.thumb.clone();
                        }
                        parts.push(FavoriteNotePart::Media(Box::new(item)));
                        media_bytes.push(Some(prepared.as_ref().clone()));
                    }
                }
            }
            let mut edit = note.edit_parts(parts, device_id, &body_data_id, &text_data_id)?;
            if let Some((prev, true)) = reuse {
                edit.item.body = prev.item.body.clone();
            }
            Ok((edit, media_bytes))
        }
    }
}

/// 32-character lowercase hex dedup key for a note edit conflict copy, derived
/// solely from the caller's request (`PreparedNoteEdit`) and independent of the
/// refreshed target note:
/// - for a `text` edit, the plain-text HTML body MD5 (matching PR 2);
/// - for a `blocks` edit, a hash of the ordered text blocks, kept `dataId`s
///   and new media content digests/metadata, with no `WeNote_N` and no
///   refreshed `note.media`.
pub(super) fn edit_dedup_key(plan: &PreparedNoteEdit) -> Result<String> {
    match plan {
        PreparedNoteEdit::Text(text) => {
            Ok(favorite_note_body_digest(favorite_note_html(text).as_bytes())?.full_md5)
        }
        PreparedNoteEdit::Blocks(blocks) => {
            let mut material = Vec::with_capacity(256);
            material.extend_from_slice(b"blocks-note-v1\0");
            let push = |out: &mut Vec<u8>, bytes: &[u8]| {
                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                out.extend_from_slice(bytes);
            };
            for block in blocks {
                match block {
                    PreparedNoteBlock::Layout(part) => {
                        material.push(b'L');
                        push(&mut material, &serde_json::to_vec(part)?);
                    }
                    PreparedNoteBlock::Location { .. } => bail!(codes::INVALID_FAVORITE_NOTE),
                    PreparedNoteBlock::Text(text) => {
                        material.push(b'T');
                        push(&mut material, text.as_bytes());
                    }
                    PreparedNoteBlock::Existing(data_id) => {
                        material.push(b'E');
                        push(&mut material, data_id.as_bytes());
                    }
                    PreparedNoteBlock::NewMedia(media) => push_new_media_key(
                        &mut material,
                        media.kind,
                        media.source_message.as_deref(),
                        &media.digest.full_md5,
                        &media.format,
                        &media.title,
                        media.duration,
                    )?,
                }
            }
            Ok(crate::media::hex_string(&wechat_protocol::crypto::md5(
                &material,
            )))
        }
    }
}

/// Dedup-key material for one new media block. Media from a chat message is
/// named by its message ID and kind; staged media by its content digest and
/// metadata.
pub(super) fn push_new_media_key(
    material: &mut Vec<u8>,
    kind: FavoriteNoteMediaKind,
    source_message: Option<&str>,
    full_md5: &str,
    format: &str,
    title: &str,
    duration: u32,
) -> Result<()> {
    let push = |out: &mut Vec<u8>, bytes: &[u8]| {
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(bytes);
    };
    if let Some(message_id) = source_message {
        material.push(b'G');
        material.extend_from_slice(&kind.data_type().to_le_bytes());
        push(material, message_id.as_bytes());
        return Ok(());
    }
    material.push(b'M');
    material.extend_from_slice(&kind.data_type().to_le_bytes());
    let raw_md5 = decode_md5_hex(full_md5).context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
    material.extend_from_slice(&raw_md5);
    push(material, format.as_bytes());
    push(material, title.as_bytes());
    material.extend_from_slice(&duration.to_le_bytes());
    Ok(())
}

fn decode_md5_hex(hex: &str) -> Result<[u8; 16]> {
    ensure!(hex.len() == 32 && hex.is_ascii(), "invalid MD5 hex length");
    let mut out = [0u8; 16];
    for (slot, chunk) in out.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        let pair = std::str::from_utf8(chunk)?;
        *slot = u8::from_str_radix(pair, 16)?;
    }
    Ok(out)
}
