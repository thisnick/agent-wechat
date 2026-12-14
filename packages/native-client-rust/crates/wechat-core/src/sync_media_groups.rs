//! Photos and videos received as one group. Each member is stored with the
//! group's time and the sort sequence after the previous member's, and its
//! `packed_info_data` marks it as a member, the way the official client stores
//! them, so that the members stay together in the chat.
use super::*;
use crate::downloads::{MSG_TYPE_IMAGE, MSG_TYPE_VIDEO};
use wechat_profile::{GroupPlacement, MediaGroup};

/// The group an incoming photo or video belongs to, and where it is stored.
pub(super) struct GroupMember {
    pub(super) group: MediaGroup,
    pub(super) placement: GroupPlacement,
}

impl Core {
    /// Place an incoming photo or video that names a group in its XML, and give
    /// `message` the group's time. Returns `None` for any other message, and
    /// for a message the profile already holds under another receipt when the
    /// stored row is not an exact match for this grouped message (such as an
    /// own-sent row with different XML, a recalled row, or a pre-group row):
    /// those keep their wire time and fall through to `plan_message_sort` and
    /// `check_existing_row`. A benign redelivery of an already-stored grouped
    /// member under a new receipt reuses its stored placement so it passes
    /// `check_existing_row` cleanly without recording a
    /// `message_already_in_profile` skip.
    pub(super) fn place_group_member(
        &self,
        step: SyncStep<'_>,
        target: ProfileTarget<'_>,
        message: &mut AddMessage,
        sender: &str,
        state: &AccountState,
    ) -> Result<Option<GroupMember>> {
        if ![MSG_TYPE_IMAGE, MSG_TYPE_VIDEO].contains(&i64::from(message.message_type)) {
            return Ok(None);
        }
        let Some(sid) = message.server_message_id.as_deref() else {
            return Ok(None);
        };
        let Some(group) = std::str::from_utf8(&message.content)
            .ok()
            .and_then(MediaGroup::parse)
        else {
            return Ok(None);
        };
        let started = format!("{}:message-started", step.receipt);
        let own_insert = self.store.runtime(step.account, &started)?.is_some();
        if !own_insert {
            if let Some(existing) = wechat_profile::find_projected_message(
                target.location,
                target.keys,
                &message.peer,
                sid,
                target.options,
            )? {
                let stored = self
                    .profile_reader(step.account)?
                    .message(&existing, Some(&state.own_username))?;
                let same_grouped_row = stored
                    .media_group()
                    .as_ref()
                    .is_some_and(|g| g.id == group.id)
                    && stored.local_type == message.message_type.to_string()
                    && stored.sender.as_deref().is_none_or(|s| s == sender)
                    && std::str::from_utf8(&message.content)
                        .ok()
                        .is_some_and(|expected| stored.content.text.as_deref() == Some(expected));
                if !same_grouped_row {
                    return Ok(None);
                }
            }
        }
        let placement = wechat_profile::apply_media_group_placement(
            target.location,
            target.keys,
            &message.peer,
            sid,
            &group,
            i64::from(message.created_at),
            chrono::Utc::now().timestamp(),
            target.options,
        )?;
        message.created_at = u32::try_from(placement.create_time)?;
        Ok(Some(GroupMember { group, placement }))
    }
}

/// `packed_info_data` fields after the from and to IDs for a received row:
/// field 11, and field 13 for a group member. A member someone else sent is
/// marked "not opened yet", as the official client stores one it receives; one
/// of the account's own, sent from another device, is not.
pub(super) fn received_packed_fields(group: Option<&MediaGroup>, outgoing: bool) -> Vec<u8> {
    let mut fields = vec![88, 0];
    if group.is_some() {
        fields.extend_from_slice(MediaGroup::packed_field(!outgoing));
    }
    fields
}
