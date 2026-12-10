//! Incoming sync command 4 (`DelContact`) handling for `@chatroom` groups.
//!
//! When a `@chatroom` contact row exists and the account is still active in the
//! group, the official Linux client marks the group as left (`is_in_chat_room = 2`,
//! clears bit 0 of `flag`, sets `local_type = 2`) and removes the account from
//! `chat_room.ext_buffer` and `chatroom_member` when a `chat_room` row exists,
//! while leaving the group row, session, and message history intact. When the
//! group is already marked as left (or `is_in_chat_room` is neither 1 nor 2 and
//! the existing `chat_room` roster does not contain the account), the command
//! is a no-op.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use wechat_protocol::protobuf as p;

impl Core {
    /// Handle sync command 4 for a `@chatroom` username.
    ///
    /// Returns `Ok(false)` only when no `contact` row is cached, allowing the
    /// caller to confirm absence through the complete-snapshot guard.
    pub(super) fn apply_received_chatroom_removal(
        &self,
        step: SyncStep<'_>,
        username: &str,
    ) -> Result<bool> {
        let SyncStep {
            account,
            command,
            receipt,
            origin,
        } = step;
        let own = self.account_state(account)?.own_username.clone();
        // Persisted before the profile write so a crash after `is_in_chat_room = 2`
        // commits still finishes `mark_group_revision` and both update events on replay.
        let leave_phase = format!("{receipt}:chatroom-leave");
        let leaving = self.store.runtime(account, &leave_phase)?.is_some();
        let active = if leaving {
            true
        } else {
            let reader = self.profile_reader_owned(account)?;
            let row = match reader.contact(username) {
                Ok(row) => row,
                Err(wechat_profile::ProfileError::NotCached) => return Ok(false),
                Err(error) => return Err(error.into()),
            };
            chatroom_is_active(&reader, &row, username, &own)?
        };
        if !active {
            self.retain_control_raw(account, command, receipt)?;
            self.count_sync(crate::SyncWork::ControlObserved {
                projection: crate::ControlProjection::NoChange,
                classification: "delete_contact_chatroom_inactive",
            });
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(true);
        }
        if !leaving {
            self.store.put_runtime(account, &leave_phase, b"1")?;
        }
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_native_group_edit(
            &location,
            &keys,
            username,
            wechat_profile::NativeGroupEdit::Leave { own: &own },
            &self.write_options(account, receipt)?,
        )?;
        self.mark_group_revision(account, username, receipt)?;
        self.store.append_event_once(
            account,
            &format!("contact-delete:{receipt}"),
            &crate::ContactUpdatedEvent {
                origin: Some(origin.to_owned()),
                relationship: Some("removed".into()),
                ..crate::ContactUpdatedEvent::of(username)
            },
        )?;
        self.store.append_event_once(
            account,
            &format!("group-delete:{receipt}"),
            &crate::GroupUpdatedEvent {
                origin: Some(origin.to_owned()),
                ..crate::GroupUpdatedEvent::of(
                    username,
                    "remote_sync",
                    wechat_store::ProfileProjection::Complete,
                )
            },
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(true)
    }
}

fn chatroom_is_active(
    reader: &wechat_profile::ProfileReader,
    row: &wechat_profile::Contact,
    room: &str,
    own: &str,
) -> Result<bool> {
    match row.raw_fields.get("is_in_chat_room") {
        Some(wechat_profile::SqlValue::Integer(value)) if value == "1" => Ok(true),
        Some(wechat_profile::SqlValue::Integer(value)) if value == "2" => Ok(false),
        _ => chatroom_roster_contains_own(reader, room, own),
    }
}

/// Mirror `IsLoginUserInChatroom`: when `is_in_chat_room` is neither 1 nor 2,
/// a missing `chat_room` row counts as active, while an existing row counts as
/// active only if `own` appears in its roster (or the row is an unhydrated
/// catalog stub with `ext_buffer IS NULL` and no member rows yet).
fn chatroom_roster_contains_own(
    reader: &wechat_profile::ProfileReader,
    room: &str,
    own: &str,
) -> Result<bool> {
    let Some(group) = find_chatroom_row(reader, room)? else {
        return Ok(true);
    };
    let ext_is_null = matches!(
        group.raw_fields.get("ext_buffer"),
        None | Some(wechat_profile::SqlValue::Null)
    );
    if let Some(wechat_profile::SqlValue::Blob(encoded)) = group.raw_fields.get("ext_buffer") {
        if !encoded.is_empty() {
            let bytes = STANDARD.decode(encoded)?;
            if !bytes.is_empty() {
                if let Some(has_own) = ext_buffer_has_member(&bytes, own)? {
                    return Ok(has_own);
                }
            }
        }
    }
    chatroom_members_has_own(reader, room, own, ext_is_null)
}

fn find_chatroom_row(
    reader: &wechat_profile::ProfileReader,
    room: &str,
) -> Result<Option<wechat_profile::Group>> {
    let mut cursor = None;
    loop {
        let page = reader.groups(&wechat_profile::ListQuery {
            search: Some(room.to_owned()),
            limit: Some(200),
            cursor,
        })?;
        if let Some(group) = page.items.into_iter().find(|group| group.username == room) {
            return Ok(Some(group));
        }
        let Some(next) = page.next_cursor else {
            return Ok(None);
        };
        cursor = Some(next);
    }
}

/// Returns `Ok(Some(has_own))` when `ext_buffer` contains at least one field-1
/// member entry, or `Ok(None)` when it carries only non-member fields.
fn ext_buffer_has_member(raw: &[u8], own: &str) -> Result<Option<bool>> {
    let mut saw_member = false;
    for field in p::decode(raw)? {
        if field.number != 1 {
            continue;
        }
        let p::Value::Bytes(entry) = field.value else {
            return Err(wechat_profile::ProfileError::InvalidMetadata.into());
        };
        saw_member = true;
        for member_field in p::decode(&entry)? {
            if member_field.number == 1 {
                if let p::Value::Bytes(name) = member_field.value {
                    if name.as_slice() == own.as_bytes() {
                        return Ok(Some(true));
                    }
                }
            }
        }
    }
    Ok(saw_member.then_some(false))
}

fn chatroom_members_has_own(
    reader: &wechat_profile::ProfileReader,
    room: &str,
    own: &str,
    ext_is_null: bool,
) -> Result<bool> {
    if ext_is_null {
        let any = match reader.group_members(
            room,
            &wechat_profile::ListQuery {
                search: None,
                limit: Some(1),
                cursor: None,
            },
        ) {
            Ok(page) => !page.items.is_empty(),
            Err(wechat_profile::ProfileError::NotCached) => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        // A catalog placeholder inserted on ModContact before background refresh
        // has `ext_buffer IS NULL` and zero member rows; treat it like an absent
        // roster rather than proven non-membership.
        if !any {
            return Ok(true);
        }
    }
    let mut cursor = None;
    loop {
        let page = match reader.group_members(
            room,
            &wechat_profile::ListQuery {
                search: Some(own.to_owned()),
                limit: Some(200),
                cursor,
            },
        ) {
            Ok(page) => page,
            Err(wechat_profile::ProfileError::NotCached) => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        if page.items.iter().any(|member| member.username == own) {
            return Ok(true);
        }
        let Some(next) = page.next_cursor else {
            return Ok(false);
        };
        cursor = Some(next);
    }
}

#[cfg(test)]
#[path = "chatroom_deletion_tests.rs"]
mod tests;
