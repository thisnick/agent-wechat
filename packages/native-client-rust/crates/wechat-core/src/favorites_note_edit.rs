//! Editing a Favorites note (plain `text` or ordered `blocks` with pictures,
//! videos and files), as the official client's note editor saves an edit.
//!
//! When the edit passes `blocks`, staged uploads and chat message media are
//! resolved and prepared outside the account lock first. Before building an
//! edit, the item's details are refreshed from WeChat (CGI 402, plus the tag
//! stream and a fresh CGI 402 if the server copy names a tag not stored yet)
//! so tags and `<version>` are current and a row left pending by an item sync
//! page is completed first.
//!
//! Right after that refresh — and before checking whether the refreshed note
//! is still editable or resolving `existing` item IDs — the temporary
//! operational conflict-copy dedup record keyed by
//! `(account, original_id, request dedup key)` is checked (see
//! `favorites_note_conflict.rs`). Because the dedup key depends only on the
//! caller's request (`PreparedNoteEdit`) and not on the refreshed note,
//! repeating a conflicting edit returns or resumes its conflict copy even if
//! another device changed the original note's media or added unsupported items
//! in the meantime.
//!
//! Only a complete untitled stored note this build can rebuild verbatim can be
//! edited: a note favorite (type 18) whose stored XML has one `.htm` body
//! file, at most one text abstract item, zero or more rebuildable picture,
//! video or file attachments, no `<title>`, and no unmodeled fields or items
//! (`wechat_protocol::favorites::FavoriteStoredNote::is_editable`). Any other
//! favorite is refused as `favorite_not_a_note`, an incomplete row as
//! `favorite_details_incomplete`, any other note as
//! `unsupported_favorite_note`, and an `existing` block naming an unknown
//! `dataId` as `favorite_note_item_not_found`, before anything is uploaded or
//! sent.
//!
//! The edit is built from the stored note: the same source ID, account,
//! creation time and tags, this device's ID, one more version, a new body file
//! and optional text abstract item with fresh data IDs, carried-over media
//! items keeping their stored IDs and CDN fields with `<dataitemsource/>`, and
//! any newly added media items. A plain `text` edit keeps every stored
//! attachment after the text; a `blocks` edit places text, `existing` items
//! and new media in order. The body file and any new media/thumbnails go to
//! the Favorites CDN in batched CGI 8756 checks + uploads on misses. Because
//! the account lock is released during those requests, the row is read again
//! under the lock before sending CGI 426: if its `update_seq` or `content`
//! changed in the meantime, the XML is rebuilt from the fresh row (reusing
//! already-uploaded media and, when stored media did not change, the uploaded
//! body), or refused if the row is no longer editable. Then the whole XML is
//! sent once with CGI 426, within one step that holds the account lock and the
//! session fence. One edit runs at a time per account, so a second edit is
//! built from the first one's result.
//!
//! - Applied: the server's copy from the reply is stored on the row when its
//!   XML `<version>` is newer, raising its sequence and time when higher
//!   without changing its `version` column or `sync_status`, the search index
//!   is told to index again, and earlier conflict-copy dedup records for this
//!   note are cleared (best effort); the sync that follows stores the server's
//!   details.
//! - Refused with `-435` (the note changed elsewhere since it was read): when
//!   the server's copy was saved by this device with the version and body file
//!   this edit sent, it is this edit, sent before with its reply lost: the
//!   server's copy is stored on the row just like an applied reply, and it
//!   counts as applied, as the official client counts it. Otherwise (a true
//!   conflict), the edit is saved as a separate conflict-copy note via CGI 401
//!   titled `Conflicting edit({year}-{month}-{day})` in local time with a fresh
//!   random source ID, reusing the uploaded body and media files and keeping
//!   the original note's creation time and tags, and the original note is left
//!   untouched. If the conflict copy cannot be saved at all before its pending
//!   row and dedup record exist, the edit fails with
//!   `favorite_note_conflict_unsaved`.
//! - Refused with another code, such as `-399` (CDN files not found): refused
//!   with that service code; nothing is stored. Every edit uploads fresh body
//!   and new media files, so editing again sends fresh ones.
//! - The reply is lost: one Favorites sync, then applied when the stored note
//!   now has this device's ID, the version and the body file this edit sent
//!   (clearing earlier conflict records for this note, best effort), otherwise
//!   unconfirmed. Nothing is sent again.
//!
//! Unlike the official client, nothing is written to the original row before
//! CGI 426: the official client keeps an edit pending locally so it can send
//! it again by itself, which this daemon never does, and a pending copy of
//! the edit on the original row would make the check after a lost reply find
//! it.
use super::note_media::{
    build_rich_edit, edit_dedup_key, validate_note_input, PreparedNoteEdit, ValidatedNoteInput,
};
use super::*;
use ts_rs::TS;
use wechat_protocol::favorites::{
    favorite_note_body_digest, favorite_note_device_id, parse_favorite_note, FavoriteRichNoteEdit,
    FavoriteStoredNote, EDIT_VERSION_CONFLICT,
};

#[path = "favorites_note_conflict.rs"]
mod conflict;

/// Durable intent of the profile writes an edit makes.
const EDIT_INTENT: &str = "favorites-note-edit";

/// What happened to a favorite note edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteNoteChangeOutcome {
    /// WeChat replaced the note's text.
    Applied,
    /// The note changed elsewhere (service code -435): the edit was saved as a
    /// new conflict-copy note (`conflictCopyId`) and the original note was left
    /// untouched.
    ConflictCopy,
    /// WeChat refused the edit or the conflict copy; `serviceCode` gives its
    /// result.
    Refused,
    /// WeChat's answer was lost and the sync that followed did not show the
    /// change or conflict copy. Repeating the edit after a pending conflict
    /// copy resends the copy with the same client ID instead of creating a
    /// second one.
    Unconfirmed,
}

/// The outcome of editing a favorite note's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteNoteChange {
    /// ID of the edited note.
    pub id: u32,
    /// What happened.
    pub outcome: FavoriteNoteChangeOutcome,
    /// Server ID of the conflict-copy note when `outcome` is `conflict_copy`;
    /// null otherwise.
    pub conflict_copy_id: Option<u32>,
    /// WeChat's result code when it refused the edit or the conflict copy;
    /// null otherwise.
    pub service_code: Option<i32>,
    /// Why the profile could not be updated after WeChat answered; null when
    /// it was, or when nothing needed storing. The next sync updates it.
    pub profile_error: Option<String>,
}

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
    Done(FavoriteNoteChange),
    /// The CGI 426 reply was lost: check the stored note after a sync for this
    /// edit.
    UnknownEdit(EditIdentity),
    /// The conflict copy's CGI 401 reply was lost: run one sync and look the
    /// copy up by its `source_id`.
    UnknownConflictCopy {
        dedup_key: String,
        source_id: String,
    },
}

/// Validated edit input owned by the spawned edit task.
enum EditInput {
    Text(String),
    Blocks(Vec<FavoriteNoteBlock>),
}

/// The outcome of an edit with no conflict copy, service code or profile error.
fn note_outcome(id: u32, outcome: FavoriteNoteChangeOutcome) -> FavoriteNoteChange {
    FavoriteNoteChange {
        id,
        outcome,
        conflict_copy_id: None,
        service_code: None,
        profile_error: None,
    }
}

/// The outcome of an edit saved as a conflict copy with server ID `copy_id`.
fn conflict_copy_outcome(id: u32, copy_id: u32) -> FavoriteNoteChange {
    FavoriteNoteChange {
        id,
        outcome: FavoriteNoteChangeOutcome::ConflictCopy,
        conflict_copy_id: Some(copy_id),
        service_code: None,
        profile_error: None,
    }
}

/// Most post-upload rebuild-and-reupload passes when the stored note's media
/// keeps changing while the account lock is released for CDN uploads.
const MAX_POST_UPLOAD_REFRESHES: usize = 3;

impl Core {
    /// Replace a stored note's content from either plain `text` (keeping every
    /// stored picture, video and file after the text) or an ordered `blocks`
    /// list (text, existing attachments by `dataId`, staged uploads and chat
    /// messages), as the official note editor saves an edit.
    pub async fn edit_favorite_note_input(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        input: &FavoriteNoteInput,
    ) -> Result<FavoriteNoteChange> {
        let owned_input = match validate_note_input(input, true)? {
            ValidatedNoteInput::Text(text) => EditInput::Text(text.to_owned()),
            ValidatedNoteInput::Blocks(blocks) => EditInput::Blocks(blocks.to_vec()),
        };
        // Run as a task of its own, like an add: once the request may have
        // been sent, the caller giving up does not stop the step or the
        // check that follows.
        let core = self.clone();
        let account = account.to_owned();
        tokio::spawn(async move { core.run_note_edit(&account, id, owned_input).await })
            .await
            .map_err(|error| anyhow::anyhow!("Favorites note edit stopped: {error}"))?
    }

    /// Replace the text of one stored note, keeping any rebuildable media
    /// attachments after the text, as the official note editor saves an edit.
    pub async fn edit_favorite_note(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        text: &str,
    ) -> Result<FavoriteNoteChange> {
        self.edit_favorite_note_input(
            account,
            id,
            &FavoriteNoteInput {
                text: Some(text.to_owned()),
                blocks: None,
            },
        )
        .await
    }

    async fn run_note_edit(
        self: &Arc<Self>,
        account: &str,
        id: u32,
        input: EditInput,
    ) -> Result<FavoriteNoteChange> {
        let _editing = self.lock_operation(account, "favorite_note_edit").await?;
        let plan = match input {
            EditInput::Text(text) => PreparedNoteEdit::Text(text),
            EditInput::Blocks(blocks) => {
                // Fail fast before downloading chat media when the target is
                // missing or not a note.
                let owned = account.to_owned();
                self.read(account, move |view| {
                    let item = view
                        .profile_reader_owned(&owned)?
                        .favorite_item(id)?
                        .context(codes::FAVORITE_NOT_FOUND)?;
                    ensure!(
                        item.item_type == super::view::item_type::NOTE,
                        codes::FAVORITE_NOT_A_NOTE
                    );
                    Ok(())
                })
                .await?;
                PreparedNoteEdit::Blocks(self.prepare_note_blocks(account, &blocks).await?)
            }
        };
        let sent = Arc::new(AtomicBool::new(false));
        let synced = Arc::new(AtomicBool::new(false));
        let (marker, sync_marker) = (sent.clone(), synced.clone());
        let plan = Arc::new(plan);
        let result = self
            .session_request(account, "favorites", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                async move {
                    let step = core
                        .favorites_step(&account, &fence, move |core, account, call| {
                            core.note_edit_step(account, call, id, &plan, &marker)
                        })
                        .await?;
                    match step {
                        EditStep::Done(change) => Ok(change),
                        EditStep::UnknownEdit(identity) => {
                            sync_marker.store(true, Ordering::Release);
                            core.confirm_note_edit(&account, fence, id, identity).await
                        }
                        EditStep::UnknownConflictCopy {
                            dedup_key,
                            source_id,
                        } => {
                            sync_marker.store(true, Ordering::Release);
                            core.confirm_conflict_copy(&account, fence, id, dedup_key, source_id)
                                .await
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

    /// Fetch favorite `id` with CGI 402 and store its details, reindexing
    /// search immediately when stored content was replaced. Returns whether
    /// any tags listed by the item are still unknown (not stored yet).
    fn fetch_favorite_detail_for_edit(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        options: &wechat_profile::WriteOptions,
    ) -> Result<bool> {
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
        let applied = wechat_profile::apply_favorite_details(location, keys, &[detail], options)?;
        if !applied.replaced.is_empty() {
            self.reindex_favorite_search(account)?;
        }
        ensure!(applied.missing.is_empty(), codes::FAVORITE_NOT_FOUND);
        ensure!(
            applied.rejected.is_empty(),
            codes::FAVORITE_DETAILS_INCOMPLETE
        );
        Ok(!applied.unknown_tags.is_empty())
    }

    /// Refresh favorite `id` from WeChat (CGI 402, plus the tag stream and a
    /// fresh CGI 402 when the server copy names an unknown tag) so tags and
    /// `<version>` are current before building an edit.
    fn refresh_favorite_for_edit(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        options: &wechat_profile::WriteOptions,
    ) -> Result<()> {
        if self.fetch_favorite_detail_for_edit(account, call, id, location, keys, options)? {
            self.read_favorite_tag_stream(account, call)?;
            self.fetch_favorite_detail_for_edit(account, call, id, location, keys, options)?;
        }
        Ok(())
    }

    /// The stored note `id` (`update_seq`, `content` and parsed fields),
    /// refused unless it is a complete note this build can rebuild verbatim.
    fn stored_editable_note(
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
            Ok(note) if note.is_editable() => Ok((item.update_seq, item.content, note)),
            _ => bail!(codes::UNSUPPORTED_FAVORITE_NOTE),
        }
    }

    /// Re-read the note under the account lock after uploads: if the row
    /// changed while the lock was released, rebuild from the fresh row keeping
    /// already-uploaded files (and re-uploading only the body if carried-over
    /// media changed), looping until the row is verified under the current lock
    /// with at most [`MAX_POST_UPLOAD_REFRESHES`] body re-upload passes.
    /// Returns the final `(edit, original_title, body_full_md5)`.
    #[allow(clippy::too_many_arguments)]
    fn refresh_edit_after_upload(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        plan: &PreparedNoteEdit,
        device_id: &str,
        mut snapshot: (u32, String, FavoriteStoredNote),
        mut edit: FavoriteRichNoteEdit,
        mut body_full_md5: String,
    ) -> Result<(FavoriteRichNoteEdit, String, String)> {
        for pass in 0..=MAX_POST_UPLOAD_REFRESHES {
            let (fresh_seq, fresh_content, fresh_note) = self.stored_editable_note(account, id)?;
            if fresh_seq == snapshot.0 && fresh_content == snapshot.1 {
                return Ok((edit, fresh_note.title, body_full_md5));
            }
            let keep_body = fresh_note.media == snapshot.2.media;
            if !keep_body && pass == MAX_POST_UPLOAD_REFRESHES {
                bail!(codes::FAVORITE_NOTE_CHANGED);
            }
            let original_title = fresh_note.title.clone();
            let (rebuilt, rebuilt_bytes) =
                build_rich_edit(&fresh_note, plan, device_id, Some((&edit, keep_body)))?;
            edit = rebuilt;
            if keep_body {
                return Ok((edit, original_title, body_full_md5));
            }
            body_full_md5 = favorite_note_body_digest(edit.item.html()?.as_bytes())?.full_md5;
            self.attach_favorite_rich_note_files(account, call, &mut edit.item, &rebuilt_bytes)?;
            snapshot = (fresh_seq, fresh_content, fresh_note);
        }
        bail!(codes::FAVORITE_NOTE_CHANGED)
    }

    /// Build, upload and send one edit within a step, and store what the
    /// reply confirms.
    fn note_edit_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        id: u32,
        plan: &PreparedNoteEdit,
        sent: &AtomicBool,
    ) -> Result<EditStep> {
        self.sweep_expired_favorite_note_conflicts(account)?;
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
        let write = conflict::ProfileWrite {
            location: &location,
            keys: &keys,
            options: &options,
        };
        // Check the conflict-copy dedup record before inspecting the refreshed
        // original note or building an edit, so a repeated edit returns or
        // resumes its conflict copy even if another device added/removed media
        // or added unsupported items.
        let dedup_key = edit_dedup_key(plan)?;
        if let Some(step) =
            self.resume_conflict_copy_step(account, call, id, plan, &dedup_key, write, sent)?
        {
            return Ok(step);
        }
        let (snapshot_seq, snapshot_content, note) = self.stored_editable_note(account, id)?;
        let device_id = favorite_note_device_id(&call.state.device.device_id)?;
        let (mut edit, media_bytes) = build_rich_edit(&note, plan, &device_id, None)?;
        let body_full_md5 = favorite_note_body_digest(edit.item.html()?.as_bytes())?.full_md5;
        self.attach_favorite_rich_note_files(account, call, &mut edit.item, &media_bytes)?;
        let (edit, original_title, body_full_md5) = self.refresh_edit_after_upload(
            account,
            call,
            id,
            plan,
            &device_id,
            (snapshot_seq, snapshot_content, note),
            edit,
            body_full_md5,
        )?;
        let xml = edit.xml()?;
        let identity = EditIdentity {
            device_id,
            version: edit.item.version,
            body_data_id: edit.item.body_data_id.clone(),
            body_full_md5,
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
            Err(_) => return Ok(EditStep::UnknownEdit(identity)),
        };
        let own_edit = reply.is_own_edit(
            &identity.device_id,
            identity.version,
            &identity.body_data_id,
            &identity.body_full_md5,
        );
        if !reply.applied() && !own_edit {
            if reply.ret == EDIT_VERSION_CONFLICT {
                return self.create_conflict_copy_step(
                    account,
                    call,
                    id,
                    &original_title,
                    &edit,
                    &dedup_key,
                    write,
                    sent,
                );
            }
            let mut change = note_outcome(id, FavoriteNoteChangeOutcome::Refused);
            change.service_code = Some(reply.ret);
            return Ok(EditStep::Done(change));
        }
        let mut change = note_outcome(id, FavoriteNoteChangeOutcome::Applied);
        let edited = wechat_profile::FavoriteEdited {
            id,
            // The server's copy, or the XML sent when the reply has none.
            xml: if reply.xml.is_empty() { xml } else { reply.xml },
            update_seq: reply.update_seq,
            update_time: reply.update_time,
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
        // An applied edit ends every earlier conflict of this note: a later
        // edit back to a text that once conflicted must change the note, not
        // return that old copy. Cleanup only: WeChat already applied the edit,
        // and an expired record is swept anyway.
        let _ = conflict::record::clear_for_note(&self.store, account, id);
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
    ) -> Result<FavoriteNoteChange> {
        match self
            .sync_favorites(account, fence, FavoriteSyncScene::Notified)
            .await
        {
            Err(error) if authentication_required(&error) => return Err(error),
            _ => {}
        }
        let owned = account.to_owned();
        let change = self
            .read(account, move |view| {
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
                Ok(note_outcome(
                    id,
                    if applied {
                        FavoriteNoteChangeOutcome::Applied
                    } else {
                        FavoriteNoteChangeOutcome::Unconfirmed
                    },
                ))
            })
            .await?;
        // As for an answered edit: an applied edit ends the note's earlier
        // conflicts (cleanup only).
        if change.outcome == FavoriteNoteChangeOutcome::Applied {
            // Sidecar I/O: off the async worker, like other store calls here.
            let store = self.store.clone();
            let owned = account.to_owned();
            let _ = blocking(move || conflict::record::clear_for_note(&store, &owned, id)).await;
        }
        Ok(change)
    }
}

#[cfg(test)]
#[path = "favorites_note_edit_tests.rs"]
mod tests;
