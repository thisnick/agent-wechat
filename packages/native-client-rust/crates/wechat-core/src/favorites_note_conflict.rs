//! Conflict-copy creation and deduplication when an edited note hits a true
//! `-435` version conflict (a change made elsewhere, not our own edit).
//!
//! Follows the official Linux client's `GenerateAndAddConflictNote`:
//! - Keeps the edited text, uploaded body file (reusing its CDN file without
//!   re-checking CGI 8756 or re-uploading), data IDs, this device's ID, the
//!   original note's creation time and tags, and the rolled-back pre-edit
//!   `<version>` (at least 1).
//! - Assigns a fresh random `sourceid` and sets `<title>` to
//!   `Conflicting edit({year}-{month}-{day}){original_title}` in local time
//!   with unpadded month and day.
//! - Leaves the original note untouched; the background sync after the request
//!   brings the newer server copy of the original note.
//! - The official client guards creation with clicfg
//!   `xwechat_fav_note_conflict_add_limit` (default `-1`, unlimited). This
//!   daemon has no source for that clicfg value and treats it as unlimited,
//!   matching the client default.
//!
//! Each conflict copy is tracked in a bounded operational sidecar record in
//! `wechat-store` keyed by `(account, original_id, body_full_md5)` holding the
//! copy's `local_id` and `source_id`. That record is dedup and recovery state
//! for a request the caller may repeat, not settled Favorites state (which
//! stays in official `favorite.db`):
//! - Because every edit refreshes the original note with CGI 402 first, a
//!   repeated edit after `-435` (retrying a lost, refused or unsent CGI 401,
//!   or after losing the HTTP response) would otherwise see the newer server
//!   version, send CGI 426, and overwrite the other device's edit while
//!   orphaning the pending copy row.
//! - Checking the sidecar record after the refresh and before CGI 426 avoids
//!   that:
//!   - If the copy already has a server ID (found by its `source_id`), return
//!     `conflict_copy` with that ID, remove the sidecar record, send no CGI 426
//!     or 401, and leave the original untouched.
//!   - If the copy row is still pending (`server_id == 0`), resend its CGI 401
//!     with its stored `ClientId` (`{local_id}{update_time}`), re-uploading the
//!     body and rebuilding its XML first if its last refusal was `-399`
//!     (`ADD_MISSING_FILES`).
//!   - If the copy row is gone (the owner deleted the copy), drop the sidecar
//!     record and edit the original note normally.
//! - A lost CGI 401 reply (or an accepted reply without an ID) triggers one
//!   Favorites sync and looks the copy up by its `source_id`.
use super::*;
use chrono::Datelike;
use wechat_protocol::favorites::{
    favorite_note_conflict_title, favorite_note_device_id, favorite_note_source_id,
    parse_favorite_note, FavoriteAddRequest, FavoriteNoteConflictCopy, FavoriteNoteEdit,
    FavoriteNoteItem, FavoriteSourceType, ADD_MISSING_FILES,
};

/// Profile write handles threaded through conflict-copy helpers.
#[derive(Clone, Copy)]
pub(super) struct ProfileWrite<'a> {
    pub(super) location: &'a wechat_profile::ProfileLocation,
    pub(super) keys: &'a wechat_profile::KeyFile,
    pub(super) options: &'a wechat_profile::WriteOptions,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}

fn random() -> u32 {
    uuid::Uuid::new_v4().as_u128() as u32
}

/// Build the official conflict-copy title using the host's local calendar date.
fn local_conflict_title(original_title: &str) -> Result<String> {
    let today = chrono::Local::now().date_naive();
    favorite_note_conflict_title(original_title, today.year(), today.month(), today.day())
}

/// Current state of a recorded conflict copy in official `favorite.db`.
enum CopyRow<'a> {
    /// Synced to WeChat with a server ID.
    Synced(u32),
    /// Still pending (`server_id == 0`) at its recorded `local_id`.
    Pending(&'a wechat_profile::FavoriteSourceRow),
    /// Neither a synced copy nor the pending row exists any more.
    Gone,
}

fn find_copy_row(rows: &[wechat_profile::FavoriteSourceRow], local_id: i64) -> CopyRow<'_> {
    if let Some(synced) = rows.iter().find(|row| row.id != 0) {
        return CopyRow::Synced(synced.id);
    }
    if let Some(pending) = rows
        .iter()
        .find(|row| row.id == 0 && row.local_id == local_id)
    {
        return CopyRow::Pending(pending);
    }
    CopyRow::Gone
}

impl Core {
    /// Check the operational conflict-copy dedup record after the pre-edit
    /// refresh and before CGI 426:
    /// - synced copy -> clear the record and return `conflict_copy`;
    /// - pending copy -> resend CGI 401 with its stored `ClientId` (re-uploading
    ///   the body first if its last refusal was `-399`);
    /// - missing copy -> clear the record and return `None` to edit normally.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resume_conflict_copy_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        text: &str,
        body_full_md5: &str,
        write: ProfileWrite<'_>,
        sent: &AtomicBool,
    ) -> Result<Option<EditStep>> {
        let Some(record) =
            self.store
                .favorite_note_conflict(account, original_id, body_full_md5)?
        else {
            return Ok(None);
        };
        let rows = self
            .profile_reader(account)?
            .favorite_source_rows(&record.source_id)?;
        let pending = match find_copy_row(&rows, record.local_id) {
            CopyRow::Synced(copy_id) => {
                self.store
                    .clear_favorite_note_conflict(account, original_id, body_full_md5)?;
                return Ok(Some(EditStep::Done(conflict_copy_outcome(
                    original_id,
                    copy_id,
                ))));
            }
            CopyRow::Gone => {
                self.store
                    .clear_favorite_note_conflict(account, original_id, body_full_md5)?;
                return Ok(None);
            }
            CopyRow::Pending(row) => row.clone(),
        };
        if pending
            .trans_res_status
            .is_some_and(|status| status.blocks_add())
        {
            return Ok(Some(EditStep::Done(note_outcome(
                original_id,
                FavoriteNoteChangeOutcome::Unconfirmed,
            ))));
        }
        let (pending, rebuilt_xml) = if pending.upload_error_code == i64::from(ADD_MISSING_FILES) {
            let rebuilt = self.rebuild_missing_conflict_copy(
                account,
                call,
                &record.source_id,
                text,
                &pending,
            )?;
            // `attach_favorite_note_body` released the account lock; re-check
            // the copy row before mutating or resending it.
            let fresh_rows = self
                .profile_reader(account)?
                .favorite_source_rows(&record.source_id)?;
            match find_copy_row(&fresh_rows, record.local_id) {
                CopyRow::Synced(copy_id) => {
                    self.store
                        .clear_favorite_note_conflict(account, original_id, body_full_md5)?;
                    return Ok(Some(EditStep::Done(conflict_copy_outcome(
                        original_id,
                        copy_id,
                    ))));
                }
                CopyRow::Gone => {
                    self.store
                        .clear_favorite_note_conflict(account, original_id, body_full_md5)?;
                    return Ok(None);
                }
                CopyRow::Pending(fresh) => {
                    if fresh
                        .trans_res_status
                        .is_some_and(|status| status.blocks_add())
                    {
                        return Ok(Some(EditStep::Done(note_outcome(
                            original_id,
                            FavoriteNoteChangeOutcome::Unconfirmed,
                        ))));
                    }
                    (fresh.clone(), Some(rebuilt))
                }
            }
        } else {
            (pending, None)
        };
        wechat_profile::apply_favorite_upload_started(
            write.location,
            write.keys,
            pending.local_id,
            write.options,
        )?;
        let xml = match rebuilt_xml {
            Some(rebuilt) => {
                wechat_profile::apply_favorite_pending_content(
                    write.location,
                    write.keys,
                    pending.local_id,
                    &rebuilt,
                    write.options,
                )?;
                rebuilt
            }
            None => pending.content,
        };
        let note_type = super::super::view::item_type::NOTE;
        let request = FavoriteAddRequest {
            client_id: format!("{}{}", pending.local_id, pending.update_time),
            item_type: u32::try_from(pending.item_type).unwrap_or(note_type as u32),
            source_type: FavoriteSourceType::Note.code(),
            source_id: record.source_id,
            xml,
        };
        self.send_conflict_copy_add(
            account,
            call,
            original_id,
            pending.local_id,
            request,
            write,
            sent,
            false,
        )
        .map(Some)
    }

    /// Re-upload the body file and rebuild a pending conflict copy's XML after
    /// a `-399` (`ADD_MISSING_FILES`) refusal, keeping the pending copy's own
    /// title, source ID, creation time, version and tags.
    fn rebuild_missing_conflict_copy(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        source_id: &str,
        text: &str,
        pending: &wechat_profile::FavoriteSourceRow,
    ) -> Result<String> {
        let parsed = parse_favorite_note(&pending.content)?;
        let mut item = FavoriteNoteItem {
            text: text.to_owned(),
            own_username: parsed.own_username,
            device_id: favorite_note_device_id(&call.state.device.device_id)?,
            source_id: source_id.to_owned(),
            created_at: parsed.created_at,
            version: parsed.version.max(1),
            body_data_id: new_data_id(),
            body: None,
            text_data_id: new_data_id(),
        };
        self.attach_favorite_note_body(account, call, &mut item)?;
        FavoriteNoteConflictCopy {
            item,
            title: parsed.title,
            tags: parsed.tags,
            tag_ids: parsed.tag_ids,
        }
        .xml()
    }

    /// Create and send a new conflict copy after CGI 426 returned a true `-435`,
    /// reusing the edit's uploaded body file and recording the operational
    /// dedup entry before sending CGI 401.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn create_conflict_copy_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        original_title: &str,
        edit: &FavoriteNoteEdit,
        body_full_md5: &str,
        write: ProfileWrite<'_>,
        sent: &AtomicBool,
    ) -> Result<EditStep> {
        let note_type = super::super::view::item_type::NOTE;
        let source_type = FavoriteSourceType::Note.code();
        let source_id = favorite_note_source_id(now_ms(), random());
        let title = local_conflict_title(original_title)?;
        let copy = edit.conflict_copy(&source_id, &title)?;
        let xml = copy.xml()?;
        let update_time = wechat_protocol::wire::unix_time()?;
        let new = wechat_profile::FavoriteNewItem {
            item_type: note_type,
            source_id: source_id.clone(),
            from_user: copy.item.own_username.clone(),
            real_chat_name: String::new(),
            xml: xml.clone(),
            update_time,
        };
        let local_id = wechat_profile::apply_favorite_new_item(
            write.location,
            write.keys,
            &new,
            write.options,
        )?;
        // Persist the operational dedup record before sending CGI 401 so a
        // repeat after a lost, refused or unsent 401 (or a lost HTTP response)
        // recovers the copy instead of overwriting the original note.
        let record = wechat_store::FavoriteNoteConflictRecord {
            local_id,
            source_id: source_id.clone(),
        };
        if let Err(error) =
            self.store
                .put_favorite_note_conflict(account, original_id, body_full_md5, &record)
        {
            let _ = wechat_profile::apply_favorite_unsent_removed(
                write.location,
                write.keys,
                local_id,
                write.options,
            );
            return Err(error);
        }
        let request = FavoriteAddRequest {
            client_id: format!("{local_id}{update_time}"),
            item_type: note_type as u32,
            source_type,
            source_id,
            xml,
        };
        self.send_conflict_copy_add(
            account,
            call,
            original_id,
            local_id,
            request,
            write,
            sent,
            true,
        )
    }

    /// Send CGI 401 for one conflict-copy row and apply its outcome to the
    /// profile. `already_sent` is true when CGI 426 was already sent earlier in
    /// the same step so a not-sent 401 does not suppress the background sync
    /// for the original note.
    #[allow(clippy::too_many_arguments)]
    fn send_conflict_copy_add(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        local_id: i64,
        request: FavoriteAddRequest,
        write: ProfileWrite<'_>,
        sent: &AtomicBool,
        already_sent: bool,
    ) -> Result<EditStep> {
        let source_id = request.source_id.clone();
        sent.store(true, Ordering::Release);
        let reply = call
            .fetch(self, account, |state| {
                self.account_upstream(account)?
                    .favorites_add(state, &request)
            })
            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if not_sent(&error) || authentication_required(&error) => {
                if not_sent(&error) && !already_sent {
                    sent.store(false, Ordering::Release);
                }
                return Err(error);
            }
            Err(_) => return Ok(EditStep::UnknownConflictCopy { source_id }),
        };
        let (result, mut change) = if reply.applied() {
            (
                wechat_profile::FavoriteUploadResult::Added {
                    id: reply.id,
                    update_seq: reply.update_seq,
                    version: reply.version,
                    update_time: wechat_protocol::wire::unix_time()?,
                },
                conflict_copy_outcome(original_id, reply.id),
            )
        } else if reply.ret == 0 {
            return Ok(EditStep::UnknownConflictCopy { source_id });
        } else {
            let copy_id = Some(reply.id).filter(|id| *id != 0);
            let mut change = note_outcome(original_id, FavoriteNoteChangeOutcome::Refused);
            change.conflict_copy_id = copy_id;
            change.service_code = Some(reply.ret);
            (
                wechat_profile::FavoriteUploadResult::Refused {
                    code: reply.ret,
                    id: copy_id,
                },
                change,
            )
        };
        change.profile_error = profile_error(
            wechat_profile::apply_favorite_upload_result(
                write.location,
                write.keys,
                local_id,
                &result,
                write.options,
            )
            .map(|_| ())
            .map_err(anyhow::Error::from),
        );
        Ok(EditStep::Done(change))
    }

    /// After a conflict copy's CGI 401 reply was lost (or accepted without an
    /// ID), run one Favorites sync and look up the copy by its `source_id`:
    /// `conflict_copy` when a row with a server ID arrived, otherwise
    /// `unconfirmed` leaving the pending row and sidecar dedup record for retry
    /// with the same client ID.
    pub(super) async fn confirm_conflict_copy(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        original_id: u32,
        source_id: String,
    ) -> Result<FavoriteNoteChange> {
        match self
            .sync_favorites(account, fence, FavoriteSyncScene::Notified)
            .await
        {
            Err(error) if authentication_required(&error) => return Err(error),
            _ => {}
        }
        let owned = account.to_owned();
        self.read(account, move |view| {
            let rows = view
                .profile_reader_owned(&owned)?
                .favorite_source_rows(&source_id)?;
            Ok(match rows.iter().find(|row| row.id != 0) {
                Some(row) => conflict_copy_outcome(original_id, row.id),
                None => note_outcome(original_id, FavoriteNoteChangeOutcome::Unconfirmed),
            })
        })
        .await
    }
}
