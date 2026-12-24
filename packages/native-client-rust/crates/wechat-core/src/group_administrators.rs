//! Keeps a group's saved administrator list correct when WeChat sends no list.
//! WeChat sends the list only when it has entries to replace. When the last
//! administrator is removed, the change shows only in that member's flags.
use anyhow::Result;
use wechat_profile::ProfileReader;
use wechat_protocol::wire::RoomRoster;

/// The bit in a member's flags that marks an administrator.
const ADMINISTRATOR: u32 = 0x800;

/// The administrator list to save for this reply, or `None` to keep the saved
/// one. A list in the reply decides. Without one, a saved administrator goes
/// when the reply has their row without the flag, or a full member list
/// without them. A reply that doesn't mention them keeps them.
pub(crate) fn to_save(
    reply: &RoomRoster,
    reader: impl FnOnce() -> Result<ProfileReader>,
) -> Result<Option<Vec<String>>> {
    if reply.administrator_ids.is_some() {
        return Ok(reply.administrator_ids.clone());
    }
    if reply.members.is_empty() && reply.full_member_ids.is_none() {
        return Ok(None);
    }
    let saved = match reader()?.group_mention_permissions(&reply.room_id, None) {
        Ok(saved) => saved.administrator_ids.unwrap_or_default(),
        Err(wechat_profile::ProfileError::NotCached) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let remaining: Vec<_> = saved
        .iter()
        .filter(|id| !lost_role(reply, id))
        .cloned()
        .collect();
    Ok((remaining.len() < saved.len()).then_some(remaining))
}

/// The administrators in a reply that has every member's row, as one asked
/// for from version 0 does.
pub(crate) fn listed(reply: &RoomRoster) -> Vec<String> {
    if let Some(ids) = &reply.administrator_ids {
        return ids.clone();
    }
    let flagged = reply
        .members
        .iter()
        .filter(|member| member.flags & ADMINISTRATOR != 0);
    flagged.map(|member| member.username.clone()).collect()
}

/// Whether a member is an administrator in such a reply, or `None` when the
/// reply doesn't have the member.
pub(crate) fn is_administrator(reply: &RoomRoster, id: &str) -> Option<bool> {
    let current = match &reply.full_member_ids {
        Some(ids) => ids.iter().any(|member| member == id),
        None => reply.members.iter().any(|member| member.username == id),
    };
    current.then(|| listed(reply).iter().any(|listed| listed == id))
}

fn lost_role(reply: &RoomRoster, id: &str) -> bool {
    let left = reply
        .full_member_ids
        .as_ref()
        .is_some_and(|ids| !ids.iter().any(|member| member == id));
    left || reply
        .members
        .iter()
        .any(|member| member.username == id && member.flags & ADMINISTRATOR == 0)
}
