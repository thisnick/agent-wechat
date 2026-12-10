//! Conflict-copy creation, deduplication and cleanup when an edited note hits
//! a true `-435` version conflict (a change made elsewhere, not our own edit).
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
//! Each conflict copy is tracked in a temporary operational `runtime` note
//! ([`record::FavoriteNoteConflictRecord`]) keyed by
//! `favorite-note-conflict:{original_id}:{body_full_md5}` holding only
//! operational IDs and timestamps — never the note text. It is stored through
//! `Store::put_runtime`, `runtime`, `runtime_prefix` and `clear_runtime`, and
//! is never read to show or list a note; official `favorite.db` stays the only
//! place notes live:
//! - Because every edit refreshes the original note with CGI 402 first, a
//!   repeated edit after `-435` (retrying a lost, refused or unsent CGI 401,
//!   or after losing the HTTP response) would otherwise see the newer server
//!   version, send CGI 426, and overwrite the other device's edit while
//!   orphaning the pending copy row.
//! - Checking the runtime note after the refresh and before CGI 426 avoids
//!   that:
//!   - If the copy already has a server ID (and either its synced row or its
//!     pending `local_id` row still exists in `favorite.db`), return
//!     `conflict_copy` with that ID, send no CGI 426 or 401, and leave the
//!     original untouched for the 1-hour retry window.
//!   - If the copy row is still pending (`server_id == 0`), resend its CGI 401
//!     with its stored `ClientId`, re-uploading the body and rebuilding its XML
//!     first if its last refusal was `-399` (`ADD_MISSING_FILES`).
//!   - If neither the copy item nor its pending row exists in `favorite.db`,
//!     remove the runtime note immediately and edit the original note normally.
//! - Right after WeChat confirms the copy with a server ID (whether accepted or
//!   refused with a non-zero server ID), the note's expiry is tightened to 1
//!   hour after confirmation (never past 24 hours from creation). If WeChat
//!   permanently refuses the copy with no server ID (any refusal other than
//!   `-399`), the note is deleted immediately.
//! - Expired or invalid notes are swept at daemon start-up, at the start of
//!   every note edit, and at the end of each Favorites sync run, using
//!   `Core::now_unix()`.
use super::super::note_media::PreparedNoteMedia;
use super::*;
use chrono::Datelike;
use wechat_protocol::favorites::{
    favorite_note_conflict_title, favorite_note_device_id, favorite_note_source_id,
    parse_favorite_note, FavoriteAddRequest, FavoriteNoteConflictCopy, FavoriteNoteItem,
    FavoriteRichNoteConflictCopy, FavoriteRichNoteEdit, FavoriteSourceType, ADD_MISSING_FILES,
};

/// What a pending conflict copy is rebuilt from if WeChat refused it with `-399`.
#[derive(Clone, Copy)]
pub(super) enum ConflictRetrySource<'a> {
    PlainText(&'a str),
    Rich {
        edit: &'a FavoriteRichNoteEdit,
        media_bytes: &'a [Option<PreparedNoteMedia>],
    },
}

#[path = "favorites_note_conflict_record.rs"]
pub(super) mod record;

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

/// Whether a confirmed conflict copy still exists in `favorite.db`: either its
/// synced row (`server_id == copy_id`) or its pending row (`local_id` with
/// `server_id == 0`, which remains if `apply_favorite_upload_result` failed
/// after WeChat accepted the copy).
fn confirmed_copy_exists(
    reader: &wechat_profile::ProfileReader,
    copy_id: u32,
    source_id: &str,
    local_id: i64,
) -> Result<bool> {
    if reader.favorite_item(copy_id)?.is_some() {
        return Ok(true);
    }
    Ok(reader
        .favorite_source_rows(source_id)?
        .iter()
        .any(|row| row.id == 0 && row.local_id == local_id))
}

impl Core {
    /// Remove expired or invalid temporary conflict-copy dedup notes for
    /// `account` using this core's clock. Takes no write lock when nothing is
    /// removed.
    pub(crate) fn sweep_expired_favorite_note_conflicts(&self, account: &str) -> Result<usize> {
        Ok(record::sweep_expired(&self.store, account, self.now_unix())?.0)
    }

    /// End-of-sync maintenance for temporary conflict-copy dedup notes:
    /// sweeps expired or invalid notes in one prefix scan, confirms any
    /// pending note whose copy arrived in `favorite.db` during the sync
    /// (setting its 1-hour expiry), and immediately deletes any note whose
    /// copy row and pending row have both disappeared.
    pub(in crate::runtime::favorites) fn finish_favorite_conflict_sync(
        &self,
        account: &str,
    ) -> Result<()> {
        let now = self.now_unix();
        let (_, entries) = record::sweep_expired(&self.store, account, now)?;
        if entries.is_empty() {
            return Ok(());
        }
        let reader = self.profile_reader(account)?;
        for (entry_key, entry) in entries {
            if let Some(copy_id) = entry.copy_id {
                if !confirmed_copy_exists(&reader, copy_id, &entry.source_id, entry.local_id)? {
                    self.store.clear_runtime(account, &entry_key)?;
                }
                continue;
            }
            let rows = reader.favorite_source_rows(&entry.source_id)?;
            match find_copy_row(&rows, entry.local_id) {
                CopyRow::Synced(copy_id) => {
                    record::confirm_key(&self.store, account, &entry_key, copy_id, now)?;
                }
                CopyRow::Gone => {
                    self.store.clear_runtime(account, &entry_key)?;
                }
                CopyRow::Pending(_) => {}
            }
        }
        Ok(())
    }

    /// Check the temporary conflict-copy dedup note after the pre-edit
    /// refresh and before CGI 426:
    /// - confirmed copy (synced row or pending row still present in
    ///   `favorite.db`) -> return `conflict_copy` (keeping the note through
    ///   its 1-hour retry window, without sending CGI 426 or 401);
    /// - pending copy -> resend CGI 401 with its stored `ClientId` (re-uploading
    ///   the body first if its last refusal was `-399`);
    /// - missing copy -> delete the note immediately and return `None` to edit
    ///   normally.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resume_conflict_copy_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        source: ConflictRetrySource<'_>,
        body_full_md5: &str,
        write: ProfileWrite<'_>,
        sent: &AtomicBool,
    ) -> Result<Option<EditStep>> {
        let now = self.now_unix();
        let Some(entry) = record::get(&self.store, account, original_id, body_full_md5, now)?
        else {
            return Ok(None);
        };
        if let Some(copy_id) = entry.copy_id {
            let reader = self.profile_reader(account)?;
            if confirmed_copy_exists(&reader, copy_id, &entry.source_id, entry.local_id)? {
                return Ok(Some(EditStep::Done(conflict_copy_outcome(
                    original_id,
                    copy_id,
                ))));
            }
            record::clear(&self.store, account, original_id, body_full_md5)?;
            return Ok(None);
        }
        let rows = self
            .profile_reader(account)?
            .favorite_source_rows(&entry.source_id)?;
        let pending = match find_copy_row(&rows, entry.local_id) {
            CopyRow::Synced(copy_id) => {
                record::confirm(
                    &self.store,
                    account,
                    original_id,
                    body_full_md5,
                    copy_id,
                    now,
                )?;
                return Ok(Some(EditStep::Done(conflict_copy_outcome(
                    original_id,
                    copy_id,
                ))));
            }
            CopyRow::Gone => {
                record::clear(&self.store, account, original_id, body_full_md5)?;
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
        self.resend_pending_conflict_copy(
            account,
            call,
            original_id,
            source,
            body_full_md5,
            entry,
            pending,
            write,
            sent,
        )
    }

    /// Resend CGI 401 for a pending conflict copy row, re-uploading its body
    /// and rebuilding its XML first when its last refusal was `-399`.
    #[allow(clippy::too_many_arguments)]
    fn resend_pending_conflict_copy(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        source: ConflictRetrySource<'_>,
        body_full_md5: &str,
        entry: record::FavoriteNoteConflictRecord,
        pending: wechat_profile::FavoriteSourceRow,
        write: ProfileWrite<'_>,
        sent: &AtomicBool,
    ) -> Result<Option<EditStep>> {
        let (pending, rebuilt_xml) = if pending.upload_error_code == i64::from(ADD_MISSING_FILES) {
            let rebuilt = self.rebuild_missing_conflict_copy(
                account,
                call,
                &entry.source_id,
                source,
                &pending,
            )?;
            // `attach_favorite_note_body` released the account lock; re-check
            // the copy row before mutating or resending it.
            let fresh_rows = self
                .profile_reader(account)?
                .favorite_source_rows(&entry.source_id)?;
            match find_copy_row(&fresh_rows, entry.local_id) {
                CopyRow::Synced(copy_id) => {
                    record::confirm(
                        &self.store,
                        account,
                        original_id,
                        body_full_md5,
                        copy_id,
                        self.now_unix(),
                    )?;
                    return Ok(Some(EditStep::Done(conflict_copy_outcome(
                        original_id,
                        copy_id,
                    ))));
                }
                CopyRow::Gone => {
                    record::clear(&self.store, account, original_id, body_full_md5)?;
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
            client_id: entry.client_id,
            item_type: u32::try_from(pending.item_type).unwrap_or(note_type as u32),
            source_type: FavoriteSourceType::Note.code(),
            source_id: entry.source_id,
            xml,
        };
        self.send_conflict_copy_add(
            account,
            call,
            original_id,
            body_full_md5,
            pending.local_id,
            request,
            write,
            sent,
            false,
        )
        .map(Some)
    }

    /// Re-upload the body (and any newly added media files) and rebuild a
    /// pending conflict copy's XML after a `-399` (`ADD_MISSING_FILES`) refusal,
    /// keeping the pending copy's own title, source ID, creation time, version
    /// and tags.
    fn rebuild_missing_conflict_copy(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        source_id: &str,
        source: ConflictRetrySource<'_>,
        pending: &wechat_profile::FavoriteSourceRow,
    ) -> Result<String> {
        let parsed = parse_favorite_note(&pending.content)?;
        let device_id = favorite_note_device_id(&call.state.device.device_id)?;
        match source {
            ConflictRetrySource::PlainText(text) => {
                let mut item = FavoriteNoteItem {
                    text: text.to_owned(),
                    own_username: parsed.own_username,
                    device_id,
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
            ConflictRetrySource::Rich { edit, media_bytes } => {
                let mut item = edit.item.clone();
                item.own_username = parsed.own_username;
                item.device_id = device_id;
                item.source_id = source_id.to_owned();
                item.created_at = parsed.created_at;
                item.version = parsed.version.max(1);
                item.body_data_id = new_data_id();
                item.body = None;
                item.text_data_id = new_data_id();
                for media in item.media_items_mut() {
                    if !media.carried_over {
                        media.data = None;
                        media.thumb = None;
                    }
                }
                self.attach_favorite_rich_note_files(account, call, &mut item, media_bytes)?;
                FavoriteRichNoteConflictCopy {
                    item,
                    title: parsed.title,
                    tags: parsed.tags,
                    tag_ids: parsed.tag_ids,
                }
                .xml()
            }
        }
    }

    /// Create and send a new conflict copy after CGI 426 returned a true `-435`,
    /// reusing the edit's uploaded body and media files and recording the
    /// temporary operational dedup entry before sending CGI 401.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn create_conflict_copy_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        original_title: &str,
        edit: &FavoriteRichNoteEdit,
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
        let client_id = format!("{local_id}{update_time}");
        // Persist the temporary operational dedup note before sending CGI 401
        // so a repeat after a lost, refused or unsent 401 (or a lost HTTP
        // response) recovers the copy instead of overwriting the original note.
        let now = self.now_unix();
        let entry =
            record::FavoriteNoteConflictRecord::pending(local_id, &client_id, &source_id, now);
        if let Err(error) = record::put(
            &self.store,
            account,
            original_id,
            body_full_md5,
            &entry,
            now,
        ) {
            let _ = wechat_profile::apply_favorite_unsent_removed(
                write.location,
                write.keys,
                local_id,
                write.options,
            );
            return Err(error);
        }
        let request = FavoriteAddRequest {
            client_id,
            item_type: note_type as u32,
            source_type,
            source_id,
            xml,
        };
        self.send_conflict_copy_add(
            account,
            call,
            original_id,
            body_full_md5,
            local_id,
            request,
            write,
            sent,
            true,
        )
    }

    /// Send CGI 401 for one conflict-copy row, apply its outcome to the
    /// profile, and update the temporary dedup record accordingly:
    /// - applied, or refused with a non-zero server ID (the copy already
    ///   exists on the server) -> set `copy_id`, tighten expiry to 1 hour
    ///   after confirmation, and report `conflict_copy`;
    /// - final refusal with no server ID (not `-399`) -> delete the dedup
    ///   record immediately;
    /// - `-399`, lost, idless or not-sent -> keep pending until 24-hour cap.
    #[allow(clippy::too_many_arguments)]
    fn send_conflict_copy_add(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        body_full_md5: &str,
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
            Err(_) => {
                return Ok(EditStep::UnknownConflictCopy {
                    body_full_md5: body_full_md5.to_owned(),
                    source_id,
                })
            }
        };
        let (result, mut change, confirmed_id, refused_permanently) = if reply.applied() {
            (
                wechat_profile::FavoriteUploadResult::Added {
                    id: reply.id,
                    update_seq: reply.update_seq,
                    version: reply.version,
                    update_time: wechat_protocol::wire::unix_time()?,
                },
                conflict_copy_outcome(original_id, reply.id),
                Some(reply.id),
                false,
            )
        } else if reply.ret == 0 {
            return Ok(EditStep::UnknownConflictCopy {
                body_full_md5: body_full_md5.to_owned(),
                source_id,
            });
        } else if reply.id != 0 {
            // A non-zero ret with a non-zero server ID (e.g. duplicate ClientId
            // returning the existing copy) means the copy exists on WeChat.
            (
                wechat_profile::FavoriteUploadResult::Refused {
                    code: reply.ret,
                    id: Some(reply.id),
                },
                conflict_copy_outcome(original_id, reply.id),
                Some(reply.id),
                false,
            )
        } else {
            let mut change = note_outcome(original_id, FavoriteNoteChangeOutcome::Refused);
            change.service_code = Some(reply.ret);
            (
                wechat_profile::FavoriteUploadResult::Refused {
                    code: reply.ret,
                    id: None,
                },
                change,
                None,
                reply.ret != ADD_MISSING_FILES,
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
        if let Some(copy_id) = confirmed_id {
            record::confirm(
                &self.store,
                account,
                original_id,
                body_full_md5,
                copy_id,
                self.now_unix(),
            )?;
        } else if refused_permanently {
            record::clear(&self.store, account, original_id, body_full_md5)?;
        }
        Ok(EditStep::Done(change))
    }

    /// After a conflict copy's CGI 401 reply was lost (or accepted without an
    /// ID), run one Favorites sync and look up the copy by its `source_id`:
    /// `conflict_copy` when a row with a server ID arrived (setting its 1-hour
    /// expiry), otherwise `unconfirmed` leaving the pending row and dedup note
    /// until retry or the 24-hour cap.
    pub(super) async fn confirm_conflict_copy(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        original_id: u32,
        body_full_md5: String,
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
        let copy_id = self
            .read(account, move |view| {
                let rows = view
                    .profile_reader_owned(&owned)?
                    .favorite_source_rows(&source_id)?;
                Ok(rows.iter().find(|row| row.id != 0).map(|row| row.id))
            })
            .await?;
        match copy_id {
            Some(copy_id) => {
                let core = self.clone();
                let owned = account.to_owned();
                blocking(move || {
                    record::confirm(
                        &core.store,
                        &owned,
                        original_id,
                        &body_full_md5,
                        copy_id,
                        core.now_unix(),
                    )?;
                    Ok(())
                })
                .await?;
                Ok(conflict_copy_outcome(original_id, copy_id))
            }
            None => Ok(note_outcome(
                original_id,
                FavoriteNoteChangeOutcome::Unconfirmed,
            )),
        }
    }
}
