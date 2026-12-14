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

/// Place an incoming photo or video that names a group in its XML, and give
/// `message` the group's time. Returns `None` for any other message, and for
/// one the profile already holds unless this receipt stored it
/// (`own_insert`, asked only for a group member): such a replay is checked
/// against its row the way it was before groups were placed.
pub(super) fn place_group_member(
    target: ProfileTarget<'_>,
    message: &mut AddMessage,
    own_insert: impl FnOnce() -> Result<bool>,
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
    if !own_insert()?
        && wechat_profile::find_projected_message(
            target.location,
            target.keys,
            &message.peer,
            sid,
            target.options,
        )?
        .is_some()
    {
        return Ok(None);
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
