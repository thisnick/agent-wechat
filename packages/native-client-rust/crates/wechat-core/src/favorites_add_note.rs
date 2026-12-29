//! A note of plain text made in Favorites, as the official client's note
//! editor creates one.
//!
//! The note gets a random source ID, a body file made from its text and a
//! text data item that repeats the text, all from
//! `wechat_protocol::favorites`. Within the add's step, the body file is
//! first looked up on the Favorites CDN (CGI 8756, data ID `{dataid}0`, the
//! note's source type and source ID) and uploaded only when it is not found
//! there, encrypted with its own random key and with the file type of a
//! picture (10001), as the official client uploads it. Then the row is
//! stored and the add (CGI 401) sent like any other add.
//!
//! Because the source ID is random, a note is never found again by it:
//! adding the same text again makes another note, as writing it again in the
//! official editor does. When the reply to the add is lost, the sync that
//! follows looks for the note by its source ID, which the server's copy
//! keeps; when it has not arrived the result is unconfirmed and the row stays
//! pending. The official client sends a pending note again by itself; this
//! daemon does not (yet). When the add surely did not reach WeChat (it was
//! never handed to transport, or the session was refused), the note's row
//! is removed: no later add finds it by its random source ID, so it would
//! only wait to be sent as a second copy of a note the caller adds again.
use super::super::note_media::{
    new_note_media_item, validate_note_input, PreparedNoteBlock, PreparedNoteMedia,
    ValidatedNoteInput,
};
use super::*;
use std::collections::BTreeSet;
use wechat_protocol::favorites::{
    favorite_file_key, favorite_note_body_digest, favorite_note_device_id, favorite_note_source_id,
    next_favorite_note_html_id, FavoriteFastUploadCheck, FavoriteFileType, FavoriteNoteItem,
    FavoriteNotePart, FavoriteRichNoteItem, PreparedFavoriteSource, NOTE_LINE_LIMIT,
    NOTE_TEXT_LIMIT,
};

/// A random number for an ID.
fn random() -> u32 {
    uuid::Uuid::new_v4().as_u128() as u32
}

/// Generate a data item ID distinct from every ID in `used`.
pub(in crate::runtime::favorites) fn unique_data_id(
    now: u64,
    used: &mut BTreeSet<String>,
) -> String {
    loop {
        let id = favorite_data_id(now, random());
        if used.insert(id.clone()) {
            return id;
        }
    }
}

/// Refuse a note's text the official editor would not hold: no line with
/// text (empty, or only line breaks), a NUL character, over
/// [`NOTE_TEXT_LIMIT`] characters, or a line over [`NOTE_LINE_LIMIT`]
/// characters.
pub(crate) fn check_note_text(text: &str) -> Result<()> {
    let line_fits = |line: &str| line.chars().count() <= NOTE_LINE_LIMIT;
    ensure!(
        text.split(['\r', '\n']).any(|line| !line.is_empty())
            && !text.contains('\0')
            && text.chars().count() <= NOTE_TEXT_LIMIT
            && text.split(['\r', '\n']).all(line_fits),
        codes::INVALID_FAVORITE_TEXT
    );
    Ok(())
}

/// Remove a note's row after its add surely did not reach WeChat. No later
/// add finds the row by its random source ID, so it would only wait to be
/// sent as a second copy. Removing it never loses a note: one that did
/// arrive comes back by sync with its own row. The send error is what the
/// caller needs, so a failed removal is not reported in its place.
pub(super) fn forget_unsent(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    local_id: i64,
    options: &wechat_profile::WriteOptions,
) {
    let _ = wechat_profile::apply_favorite_unsent_removed(location, keys, local_id, options);
}

/// The draft of a new note: its IDs, device and time, without its body file.
pub(super) fn note_draft(text: &str, state: &AccountState) -> Result<AddDraft> {
    let now = now_ms();
    let source_id = favorite_note_source_id(now, random());
    let item = FavoriteNoteItem {
        text: text.to_owned(),
        own_username: state.own_username.clone(),
        device_id: favorite_note_device_id(&state.device.device_id)?,
        source_id: source_id.clone(),
        created_at: wechat_protocol::wire::unix_time()?,
        version: 1,
        body_data_id: favorite_data_id(now, random()),
        body: None,
        text_data_id: favorite_data_id(now, random()),
    };
    Ok(AddDraft {
        item: AddItem::Note(Box::new(item)),
        source_id,
    })
}

/// The draft of a new rich note (ordered text and media blocks): its IDs,
/// device, time and unplaced media shells, paired with the prepared media bytes
/// in body order.
pub(super) fn rich_note_draft(
    prepared: &[PreparedNoteBlock],
    state: &AccountState,
) -> Result<(AddDraft, Vec<Option<PreparedNoteMedia>>)> {
    let now = now_ms();
    let source_id = favorite_note_source_id(now, random());
    let mut used_data_ids = BTreeSet::new();
    let body_data_id = unique_data_id(now, &mut used_data_ids);
    let text_data_id = unique_data_id(now, &mut used_data_ids);
    let mut used_html_ids = BTreeSet::new();
    let mut parts = Vec::with_capacity(prepared.len());
    let mut media_bytes = Vec::new();
    for block in prepared {
        match block {
            PreparedNoteBlock::Layout(part) => parts.push(part.clone()),
            PreparedNoteBlock::Location {
                latitude_e6,
                longitude_e6,
                label,
            } => {
                let html_id = next_favorite_note_html_id(used_html_ids.iter().map(String::as_str));
                used_html_ids.insert(html_id.clone());
                parts.push(FavoriteNotePart::Location {
                    data_id: unique_data_id(now, &mut used_data_ids),
                    html_id,
                    latitude_e6: *latitude_e6,
                    longitude_e6: *longitude_e6,
                    label: label.clone(),
                });
            }
            PreparedNoteBlock::Text(text) => parts.push(FavoriteNotePart::Text(text.clone())),
            PreparedNoteBlock::NewMedia(media) => {
                let data_id = unique_data_id(now, &mut used_data_ids);
                let html_id = next_favorite_note_html_id(used_html_ids.iter().map(String::as_str));
                used_html_ids.insert(html_id.clone());
                let item = new_note_media_item(media, data_id, html_id);
                parts.push(FavoriteNotePart::Media(Box::new(item)));
                media_bytes.push(Some(media.as_ref().clone()));
            }
            PreparedNoteBlock::Existing(_) => bail!(codes::INVALID_FAVORITE_NOTE),
        }
    }
    let item = FavoriteRichNoteItem {
        parts,
        own_username: state.own_username.clone(),
        device_id: favorite_note_device_id(&state.device.device_id)?,
        source_id: source_id.clone(),
        created_at: wechat_protocol::wire::unix_time()?,
        version: 1,
        body_data_id,
        body: None,
        text_data_id,
    };
    Ok((
        AddDraft {
            item: AddItem::RichNote(Box::new(item)),
            source_id,
        },
        media_bytes,
    ))
}

impl Core {
    /// Make a note in Favorites from either plain `text` or an ordered `blocks`
    /// list (text, pictures, videos and files), as the official client's note
    /// editor does. Each call makes a new note.
    pub async fn add_favorite_note_input(
        self: &Arc<Self>,
        account: &str,
        input: &FavoriteNoteInput,
    ) -> Result<FavoriteAdd> {
        match validate_note_input(input, false)? {
            ValidatedNoteInput::Text(text) => {
                self.add_favorite_from(account, AddSource::Note(text.to_owned()))
                    .await
            }
            ValidatedNoteInput::Blocks(blocks) => {
                self.add_favorite_from(account, AddSource::RichNote(blocks.to_vec()))
                    .await
            }
        }
    }

    /// Put a note's body file on the Favorites CDN and name it in the note,
    /// within the add's step: look it up first, then upload it when it is not
    /// found.
    pub(in crate::runtime::favorites) fn attach_favorite_note_body(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        item: &mut FavoriteNoteItem,
    ) -> Result<()> {
        if item.body.is_some() {
            return Ok(());
        }
        let html = item.html();
        let digest = favorite_note_body_digest(html.as_bytes())?;
        let check = FavoriteFastUploadCheck {
            data_id: format!("{}0", item.body_data_id),
            digest: digest.clone(),
            source_type: item.source_type().code(),
            source_id: item.source_id.clone(),
        };
        // A failed check only means the body is uploaded.
        let found = match call.fetch(self, account, |state| {
            self.account_upstream(account)?
                .favorites_check_fast_upload(state, std::slice::from_ref(&check))
        })? {
            Ok(found) => found,
            Err(error) if authentication_required(&error) => return Err(error),
            Err(_) => vec![],
        };
        let mut file = match media::found_file(&found, &check) {
            Some(file) => file,
            None => {
                let key = favorite_file_key(&item.body_data_id, &digest.full_md5, false);
                let prepared = PreparedFavoriteSource::from_bytes(
                    html.as_bytes(),
                    FavoriteFileType::Image,
                    &key,
                )?;
                call.fetch(self, account, |state| {
                    self.account_upstream(account)?
                        .favorites_upload(state, &prepared)
                })?
                .context(codes::FAVORITE_MEDIA_UPLOAD_FAILED)?
            }
        };
        // The item names the body's own digests, whichever way it got there.
        file.digest = digest;
        item.body = Some(file);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_text_is_held_to_the_editor_limits() {
        assert!(check_note_text("a\nb").is_ok());
        assert!(check_note_text(&"\u{4e2d}".repeat(NOTE_LINE_LIMIT)).is_ok());
        for text in [
            String::new(),
            "\n".to_owned(),
            "\r\n\n".to_owned(),
            "a\0b".to_owned(),
            "x".repeat(NOTE_LINE_LIMIT + 1),
            format!("a\r{}", "x".repeat(NOTE_LINE_LIMIT + 1)),
            format!("{}\n", "x".repeat(NOTE_LINE_LIMIT)).repeat(10) + "y",
        ] {
            let error = check_note_text(&text).unwrap_err();
            assert!(codes::INVALID_FAVORITE_TEXT.is(&error));
        }
    }
}
