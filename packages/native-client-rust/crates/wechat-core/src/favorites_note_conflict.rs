//! Conflict-copy creation when an edited note hits a true `-435` version
//! conflict (a change made elsewhere, not our own edit).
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
//! To avoid creating a second copy on a retry or repeated request, existing
//! note rows (both server-assigned and pending `server_id == 0`) with the same
//! body `fullmd5`, original creation time, account and conflict title are
//! checked first:
//! - A server-assigned copy is returned immediately with no CGI 401 sent.
//! - A pending copy (`server_id == 0`) is resent with CGI 401 using its stored
//!   `ClientId` (`{local_id}{update_time}`), refreshing its XML first if a
//!   prior refusal was `-399` (`ADD_MISSING_FILES`).
//! - Otherwise the copy is stored with `apply_favorite_new_item` (`server_id =
//!   0`, `sync_status = 3`, `upload_status = 1`, matching the official pending
//!   stage once upload starts) and sent with CGI 401.
//! - A lost CGI 401 reply triggers one Favorites sync and looks the copy up by
//!   its `source_id`.
use super::*;
use chrono::Datelike;
use wechat_protocol::favorites::{
    favorite_note_conflict_title, favorite_note_source_id, is_favorite_note_conflict_title,
    parse_favorite_note, FavoriteAddRequest, FavoriteNoteEdit, FavoriteSourceType,
    FavoriteStoredNote, ADD_MISSING_FILES,
};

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

/// What a conflict-copy save sends (or returns immediately).
enum ConflictPlan {
    /// An earlier conflict copy is already on the server.
    Existing { copy_id: u32 },
    /// An earlier pending copy is blocked by an ongoing official media copy.
    Wait,
    /// Send CGI 401 for `local_id`.
    Send {
        local_id: i64,
        request: FavoriteAddRequest,
    },
}

impl Core {
    /// Find an existing conflict copy (synced first, else pending) of
    /// `original_id` whose body digest, account, creation time and conflict
    /// title match the edit we tried to save.
    fn find_existing_conflict_copy(
        &self,
        account: &str,
        original_id: u32,
        original_title: &str,
        edit: &FavoriteNoteEdit,
        body_full_md5: &str,
    ) -> Result<Option<(wechat_profile::FavoriteSourceRow, FavoriteStoredNote)>> {
        if body_full_md5.is_empty() {
            return Ok(None);
        }
        let rows = self
            .profile_reader(account)?
            .favorite_rows_matching(super::super::view::item_type::NOTE, body_full_md5)?;
        for row in rows {
            if row.id == original_id {
                continue;
            }
            let Ok(parsed) = parse_favorite_note(&row.content) else {
                continue;
            };
            if parsed.body_items == 1
                && parsed.body_full_md5 == body_full_md5
                && parsed.own_username == edit.item.own_username
                && parsed.created_at == edit.item.created_at
                && is_favorite_note_conflict_title(&parsed.title, original_title)
            {
                return Ok(Some((row, parsed)));
            }
        }
        Ok(None)
    }

    /// Decide whether to reuse an existing conflict copy, resend a pending one
    /// with its stored client ID, or store a new pending copy to send with
    /// CGI 401.
    #[allow(clippy::too_many_arguments)]
    fn plan_conflict_copy(
        &self,
        account: &str,
        original_id: u32,
        original_title: &str,
        edit: &FavoriteNoteEdit,
        body_full_md5: &str,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        options: &wechat_profile::WriteOptions,
    ) -> Result<ConflictPlan> {
        let note_type = super::super::view::item_type::NOTE;
        let source_type = FavoriteSourceType::Note.code();
        if let Some((row, parsed)) = self.find_existing_conflict_copy(
            account,
            original_id,
            original_title,
            edit,
            body_full_md5,
        )? {
            if row.id != 0 {
                return Ok(ConflictPlan::Existing { copy_id: row.id });
            }
            if row
                .trans_res_status
                .is_some_and(|status| status.blocks_add())
            {
                return Ok(ConflictPlan::Wait);
            }
            if !parsed.source_id.is_empty() {
                wechat_profile::apply_favorite_upload_started(
                    location,
                    keys,
                    row.local_id,
                    options,
                )?;
                let xml = if row.upload_error_code == i64::from(ADD_MISSING_FILES) {
                    let rebuilt = edit
                        .conflict_copy(&parsed.source_id, &parsed.title)?
                        .xml()?;
                    wechat_profile::apply_favorite_pending_content(
                        location,
                        keys,
                        row.local_id,
                        &rebuilt,
                        options,
                    )?;
                    rebuilt
                } else {
                    row.content
                };
                return Ok(ConflictPlan::Send {
                    local_id: row.local_id,
                    request: FavoriteAddRequest {
                        client_id: format!("{}{}", row.local_id, row.update_time),
                        item_type: u32::try_from(row.item_type).unwrap_or(note_type as u32),
                        source_type,
                        source_id: parsed.source_id,
                        xml,
                    },
                });
            }
        }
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
        let local_id = wechat_profile::apply_favorite_new_item(location, keys, &new, options)?;
        Ok(ConflictPlan::Send {
            local_id,
            request: FavoriteAddRequest {
                client_id: format!("{local_id}{update_time}"),
                item_type: note_type as u32,
                source_type,
                source_id,
                xml,
            },
        })
    }

    /// Save the edit as a conflict copy after a true `-435`, reusing the edit's
    /// uploaded body file and deduplicating against existing conflict copies.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_conflict_copy_step(
        &self,
        account: &str,
        call: &mut FavoritesCall,
        original_id: u32,
        original_title: &str,
        edit: &FavoriteNoteEdit,
        body_full_md5: &str,
        location: &wechat_profile::ProfileLocation,
        keys: &wechat_profile::KeyFile,
        options: &wechat_profile::WriteOptions,
    ) -> Result<EditStep> {
        let (local_id, request) = match self.plan_conflict_copy(
            account,
            original_id,
            original_title,
            edit,
            body_full_md5,
            location,
            keys,
            options,
        )? {
            ConflictPlan::Existing { copy_id } => {
                return Ok(EditStep::Done(conflict_copy_outcome(original_id, copy_id)));
            }
            ConflictPlan::Wait => {
                return Ok(EditStep::Done(note_outcome(
                    original_id,
                    FavoriteNoteChangeOutcome::Unconfirmed,
                )));
            }
            ConflictPlan::Send { local_id, request } => (local_id, request),
        };
        let source_id = request.source_id.clone();
        let reply = call
            .fetch(self, account, |state| {
                self.account_upstream(account)?
                    .favorites_add(state, &request)
            })
            .context(codes::FAVORITE_CHANGE_UNCERTAIN)?;
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if not_sent(&error) || authentication_required(&error) => return Err(error),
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
                location, keys, local_id, &result, options,
            )
            .map(|_| ())
            .map_err(anyhow::Error::from),
        );
        Ok(EditStep::Done(change))
    }

    /// After a conflict copy's CGI 401 reply was lost, run one Favorites sync
    /// and look up the copy by its `source_id`: `conflict_copy` when a row with
    /// a server ID arrived, otherwise `unconfirmed` leaving the pending row for
    /// retry with the same client ID.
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
