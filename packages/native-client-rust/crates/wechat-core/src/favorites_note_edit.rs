//! Editing a note's text in Favorites, as the official client's note editor
//! saves an edit.
//!
//! Before building an edit, the item's details are refreshed from WeChat
//! (CGI 402, plus the tag stream if the server copy names a tag not stored
//! yet) so tags and `<version>` are current and a row left pending by an item
//! sync page is completed first. Only a complete stored note of plain text can
//! be edited: a note favorite (type 18) whose stored XML has one body file, at
//! most one text data item, no picture, video or file, and nothing else an
//! edit of plain text would drop
//! (`wechat_protocol::favorites::FavoriteStoredNote::is_plain_text`). Any
//! other favorite is refused as `favorite_not_a_note`, an incomplete row as
//! `favorite_details_incomplete`, and any other note as
//! `unsupported_favorite_note`, before anything is uploaded or sent.
//!
//! The edit is built from the stored note: the same source ID, account,
//! creation time and tags, this device's ID, one more version, and a new body
//! file and text data item with new data IDs. The body file goes to the
//! Favorites CDN as a new note's does (CGI 8756 first, then the upload when
//! it is not found). Because the account lock is released during those
//! requests, the row is read again under the lock before sending CGI 426: if
//! its `update_seq` or `content` changed in the meantime, the XML is rebuilt
//! from the fresh row (keeping the uploaded body and taking the fresh tags and
//! version), or refused if the row is no longer a complete plain note. Then
//! the whole XML is sent once with CGI 426, within one step that holds the
//! account lock and the session fence. One edit runs at a time per account, so
//! a second edit is built from the first one's result.
//!
//! - Applied: the server's copy from the reply is stored on the row, with its
//!   sequence, time and sent version, and the search index is told to index
//!   again; the sync that follows stores the server's details.
//! - Refused with `-435` (the note changed elsewhere since it was read): when
//!   the server's copy was saved by this device with the version and body file
//!   this edit sent, it is this edit, sent before with its reply lost: the
//!   server's copy is stored on the row just like an applied reply, and it
//!   counts as applied, as the official client counts it. Otherwise the edit
//!   is refused with that service code and nothing is stored. The official
//!   client then saves the edit as a separate "conflicting edit" note; this
//!   daemon does not: the caller reads the note again and decides.
//! - Refused with another code, such as `-399` (CDN files not found): refused
//!   with that service code; nothing is stored. Every edit uploads a new body
//!   file, so editing again sends a fresh one.
//! - The reply is lost: one Favorites sync, then applied when the stored note
//!   now has this device's ID, the version and the body file this edit sent,
//!   otherwise unconfirmed. Nothing is sent again.
//!
//! Unlike the official client, nothing is written to the row before the
//! request: the official client keeps an edit pending locally so it can send
//! it again by itself, which this daemon never does, and a pending copy of
//! the edit would make the check after a lost reply find it.
use super::*;
use wechat_protocol::favorites::{
    favorite_data_id, favorite_note_device_id, parse_favorite_note, FavoriteStoredNote,
};

/// Durable intent of the profile writes an edit makes.
const EDIT_INTENT: &str = "favorites-note-edit";

/// The fields identifying one sent edit when matching a `-435` reply or a
/// synced note after a lost reply.
struct EditIdentity {
    device_id: String,
    version: u32,
    body_data_id: String,
    body_full_md5: String,
}

/// What one edit step decided.
enum EditStep {
    Done(FavoriteChange),
    /// The reply was lost: check the stored note after a sync for this edit.
    Unknown(EditIdentity),
}

/// The outcome of an edit with no service code or profile error.
fn edit_outcome(id: u32, outcome: FavoriteChangeOutcome) -> FavoriteChange {
    FavoriteChange {
        id,
        outcome,
        service_code: None,
        profile_error: None,
    }
}

/// A new data ID, as the official client makes one.
fn new_data_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64);
    favorite_data_id(now, uuid::Uuid::new_v4().as_u128() as u32)
}

impl Core {
    /// Replace the text of one stored note of plain text, as the official
    /// note editor saves an edit. The text is held to the editor's limits,
    /// as for a new note.
    pub async fn edit_favorite_note(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        text: &str,
    ) -> Result<FavoriteChange> {
        check_note_text(text)?;
        // Run as a task of its own, like an add: once the request may have
        // been sent, the caller giving up does not stop the step or the
        // check that follows.
        let core = self.clone();
        let (account, text) = (account.to_owned(), text.to_owned());
        tokio::spawn(async move { core.run_note_edit(&account, id, text).await })
            .await
            .map_err(|error| anyhow::anyhow!("Favorites note edit stopped: {error}"))?
    }

    async fn run_note_edit(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        text: String,
    ) -> Result<FavoriteChange> {
        let _editing = self.lock_operation(account, "favorite_note_edit").await?;
        let sent = Arc::new(AtomicBool::new(false));
        let synced = Arc::new(AtomicBool::new(false));
        let (marker, sync_marker) = (sent.clone(), synced.clone());
        let result = self
            .session_request(account, "favorites", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                async move {
                    let step = core
                        .favorites_step(&account, &fence, move |core, account, call| {
                            core.note_edit_step(account, call, id, &text, &marker)
                        })
                        .await?;
                    match step {
                        EditStep::Done(change) => Ok(change),
                        EditStep::Unknown(identity) => {
                            sync_marker.store(true, Ordering::Release);
                            core.confirm_note_edit(&account, fence, id, identity).await
                        }
                    }
                }
            })
            .await;
        if sent.load(Ordering::Acquire) && !synced.load(Ordering::Acquire) {
            self.start_favorites_sync(account, FavoriteSyncScene::Notified);
        }
        result
    }

    /// Refresh favorite `id` from WeChat (CGI 402, plus the tag stream when
    /// the server copy names an unknown tag) so tags and `<version>` are
    /// current before building an edit.
    fn refresh_favorite_for_edit(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        options: &wechat_profile::WriteOptions,
    ) -> Result<()> {
        let batch = match call.fetch(self, account, |state| {
            self.account_upstream(account)?
                .favorites_batch_get(state, &[id])
        })? {
            Ok(batch) => {
                self.update_favorites_memory(account, |entry| entry.security_check = false);
                batch
            }
            Err(error) if not_sent(&error) || authentication_required(&error) => return Err(error),
            Err(error) => {
                let security_check =
                    wechat_protocol::ServiceRejected::find(&error).is_some_and(|rejected| {
                        rejected.service == wechat_protocol::Service::Favorites
                            && rejected.code == BATCH_GET_SECURITY_CHECK
                    });
                let code = if security_check {
                    self.update_favorites_memory(account, |entry| entry.security_check = true);
                    codes::FAVORITES_SECURITY_CHECK_REQUIRED
                } else {
                    codes::FAVORITE_DETAILS_FAILED
                };
                return Err(error.context(code));
            }
        };
        let object = batch
            .objects
            .into_iter()
            .find(|object| object.id == id)
            .context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
        ensure!(!object.deleted(), codes::FAVORITE_NOT_FOUND);
        ensure!(
            object.status == 0 && !object.xml.is_empty(),
            codes::FAVORITE_DETAILS_INCOMPLETE
        );
        let detail = wechat_profile::FavoriteDetail {
            id: object.id,
            flag: object.flag,
            update_time: object.update_time,
            update_seq: object.update_seq,
            edit_count: object.edit_count,
            xml: object.xml,
        };
        let applied = wechat_profile::apply_favorite_details(
            location,
            keys,
            std::slice::from_ref(&detail),
            options,
        )?;
        ensure!(applied.missing.is_empty(), codes::FAVORITE_NOT_FOUND);
        ensure!(
            applied.rejected.is_empty(),
            codes::FAVORITE_DETAILS_INCOMPLETE
        );
        let mut replaced = !applied.replaced.is_empty();
        if !applied.unknown_tags.is_empty() {
            match self.read_favorite_tag_stream(account, call) {
                Ok(()) => {}
                Err(error) if not_sent(&error) || authentication_required(&error) => {
                    return Err(error);
                }
                Err(error) => return Err(error.context(codes::FAVORITE_DETAILS_INCOMPLETE)),
            }
            let applied = wechat_profile::apply_favorite_details(
                location,
                keys,
                std::slice::from_ref(&detail),
                options,
            )?;
            ensure!(applied.missing.is_empty(), codes::FAVORITE_NOT_FOUND);
            ensure!(
                applied.rejected.is_empty(),
                codes::FAVORITE_DETAILS_INCOMPLETE
            );
            replaced |= !applied.replaced.is_empty();
        }
        if replaced {
            self.reindex_favorite_search(account)?;
        }
        Ok(())
    }

    /// The stored note `id` (`update_seq`, `content` and parsed fields),
    /// refused unless it is a complete note of plain text.
    fn stored_plain_note(
        &self,
        account: &str,
        id: u32,
    ) -> Result<(u32, String, FavoriteStoredNote)> {
        let item = self
            .profile_reader(account)?
            .favorite_item(id)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        ensure!(
            item.item_type == super::view::item_type::NOTE,
            codes::FAVORITE_NOT_A_NOTE
        );
        ensure!(
            item.sync_status == Some(wechat_profile::FavoriteSyncStatus::Complete),
            codes::FAVORITE_DETAILS_INCOMPLETE
        );
        match parse_favorite_note(&item.content) {
            Ok(note) if note.is_plain_text() => Ok((item.update_seq, item.content, note)),
            _ => bail!(codes::UNSUPPORTED_FAVORITE_NOTE),
        }
    }

    /// Build, upload and send one edit within a step, and store what the
    /// reply confirms.
    fn note_edit_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        text: &str,
        sent: &AtomicBool,
    ) -> Result<EditStep> {
        // Refuse an edit whose result could not be stored, or for a missing or
        // non-note favorite, before talking to WeChat.
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, EDIT_INTENT)?;
        let initial = self
            .profile_reader(account)?
            .favorite_item(id)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        ensure!(
            initial.item_type == super::view::item_type::NOTE,
            codes::FAVORITE_NOT_A_NOTE
        );
        self.refresh_favorite_for_edit(account, call, id, &location, &keys, &options)?;
        let (snapshot_seq, snapshot_content, note) = self.stored_plain_note(account, id)?;
        let device_id = favorite_note_device_id(&call.state.device.device_id)?;
        let mut edit = note.edit(text, &device_id, &new_data_id(), &new_data_id())?;
        self.attach_favorite_note_body(account, call, &mut edit.item)?;
        // Re-read under the lock after 8756 and the CDN upload: if the row
        // changed while the lock was released, rebuild from the fresh row
        // while keeping the uploaded body.
        let (fresh_seq, fresh_content, fresh_note) = self.stored_plain_note(account, id)?;
        if fresh_seq != snapshot_seq || fresh_content != snapshot_content {
            let body = edit.item.body.take();
            let mut rebuilt = fresh_note.edit(
                text,
                &device_id,
                &edit.item.body_data_id,
                &edit.item.text_data_id,
            )?;
            rebuilt.item.body = body;
            edit = rebuilt;
        }
        let xml = edit.xml()?;
        let identity = EditIdentity {
            device_id,
            version: edit.item.version,
            body_data_id: edit.item.body_data_id,
            body_full_md5: edit
                .item
                .body
                .as_ref()
                .map(|body| body.digest.full_md5.clone())
                .unwrap_or_default(),
        };
        sent.store(true, Ordering::Release);
        // A failed fence check after the request leaves its outcome unknown.
        let reply = call
            .fetch(self, account, |state| {
                self.account_upstream(account)?
                    .favorites_edit(state, id, &xml)
            })
            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if not_sent(&error) || authentication_required(&error) => {
                if not_sent(&error) {
                    sent.store(false, Ordering::Release);
                }
                return Err(error);
            }
            Err(_) => return Ok(EditStep::Unknown(identity)),
        };
        let own_edit = reply.is_own_edit(
            &identity.device_id,
            identity.version,
            &identity.body_data_id,
            &identity.body_full_md5,
        );
        if !reply.applied() && !own_edit {
            let mut change = edit_outcome(id, FavoriteChangeOutcome::Refused);
            change.service_code = Some(reply.ret);
            return Ok(EditStep::Done(change));
        }
        let mut change = edit_outcome(id, FavoriteChangeOutcome::Applied);
        let edited = wechat_profile::FavoriteEdited {
            id,
            // The server's copy, or the XML sent when the reply has none.
            xml: if reply.xml.is_empty() { xml } else { reply.xml },
            update_seq: reply.update_seq,
            update_time: reply.update_time,
            version: identity.version,
        };
        change.profile_error = profile_error(
            wechat_profile::apply_favorite_edited(&location, &keys, &edited, &options)
                .map_err(anyhow::Error::from)
                .and_then(|changed| {
                    if changed {
                        self.reindex_favorite_search(account)?;
                    }
                    Ok(())
                }),
        );
        Ok(EditStep::Done(change))
    }

    /// After an edit whose reply was lost, run one Favorites sync and read
    /// the note again: applied when its stored XML now names this device,
    /// version and body file, otherwise unconfirmed.
    async fn confirm_note_edit(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        id: u32,
        identity: EditIdentity,
    ) -> Result<FavoriteChange> {
        match self
            .sync_favorites(account, fence, FavoriteSyncScene::Notified)
            .await
        {
            Err(error) if authentication_required(&error) => return Err(error),
            _ => {}
        }
        let owned = account.to_owned();
        self.read(account, move |view| {
            let stored = view.profile_reader_owned(&owned)?.favorite_item(id)?;
            let applied = stored
                .and_then(|item| parse_favorite_note(&item.content).ok())
                .is_some_and(|note| {
                    note.matches_edit(
                        &identity.device_id,
                        identity.version,
                        &identity.body_data_id,
                        &identity.body_full_md5,
                    )
                });
            Ok(edit_outcome(
                id,
                if applied {
                    FavoriteChangeOutcome::Applied
                } else {
                    FavoriteChangeOutcome::Unconfirmed
                },
            ))
        })
        .await
    }
}

#[cfg(test)]
#[path = "favorites_note_edit_tests.rs"]
mod tests;
