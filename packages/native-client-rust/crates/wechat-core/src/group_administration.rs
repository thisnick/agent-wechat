//! What a group's owner manages: its administrators, and whether new members
//! need approval.
//!
//! WeChat can accept a change without making it, so each one reads the group
//! first and sends nothing when it already is as asked, sends its request
//! once, and then reads the group again: only that shows whether the change
//! happened. Repeating a change is therefore safe, also after a lost reply.
//! What was read is saved in the profile, as a refresh of the group does.
use super::live::LiveGroup;
use super::*;
use crate::{group_administrators, GroupAdministrators, GroupJoinApproval};
use wechat_protocol::{GroupRpc, RoomRoster};

impl Core {
    /// Make a member of a joined group an administrator, or take the role
    /// away, and return the group's administrators.
    pub(crate) async fn set_group_administrator(
        self: &Arc<Self>,
        account: &str,
        group: &str,
        member: &str,
        administrator: bool,
    ) -> Result<GroupAdministrators> {
        // Shared with other group changes, whose results depend on the saved
        // group staying as they found it.
        let changing = self.lock_operation(account, "group_recall").await?;
        let member = member.to_owned();
        self.live_group(account, group, "group_administrators", move |live| {
            let _changing = changing;
            let roster = live.roster()?;
            let current = group_administrators::is_administrator(&roster, &member)
                .context(codes::GROUP_MEMBER_NOT_FOUND)?;
            if current == administrator {
                return Ok(administrators(&roster));
            }
            let lost = live.administer(&wechat_protocol::group_administrator_request(
                &live.core.account_state(&live.account)?,
                &live.group,
                &member,
                administrator,
            )?)?;
            let roster = live
                .roster()
                .map_err(|error| error.context(codes::GROUP_CHANGE_UNCERTAIN))?;
            confirm(
                group_administrators::is_administrator(&roster, &member) == Some(administrator),
                lost,
            )?;
            Ok(administrators(&roster))
        })
        .await
    }

    /// Set whether new members of a joined group need approval, and return
    /// the setting WeChat then has.
    pub(crate) async fn set_group_join_approval(
        self: &Arc<Self>,
        account: &str,
        group: &str,
        required: bool,
    ) -> Result<GroupJoinApproval> {
        let changing = self.lock_operation(account, "group_recall").await?;
        self.live_group(account, group, "group_join_approval", move |live| {
            let _changing = changing;
            if live.join_approval()? == Some(required) {
                return Ok(GroupJoinApproval { required });
            }
            let request = wechat_protocol::group_join_approval_request(&live.group, required)?;
            let lost = live.administer(&request)?;
            let current = live
                .join_approval()
                .map_err(|error| error.context(codes::GROUP_CHANGE_UNCERTAIN))?;
            confirm(current == Some(required), lost)?;
            Ok(GroupJoinApproval { required })
        })
        .await
    }
}

/// Only a group that now is as asked is a success, whatever the reply said.
fn confirm(applied: bool, lost: Option<anyhow::Error>) -> Result<()> {
    match (applied, lost) {
        (true, _) => Ok(()),
        (false, Some(error)) => Err(error.context(codes::GROUP_CHANGE_UNCERTAIN)),
        (false, None) => bail!(codes::GROUP_CHANGE_UNCERTAIN),
    }
}

fn administrators(roster: &RoomRoster) -> GroupAdministrators {
    GroupAdministrators {
        administrator_ids: group_administrators::listed(roster),
    }
}

impl LiveGroup {
    /// Read the group's whole member list and save it in the profile.
    fn roster(&mut self) -> Result<RoomRoster> {
        let revision = self.core.group_revision(&self.account, &self.group)?;
        let raw = self.request(|upstream, state, group| {
            Ok(upstream.lookup_room_receipt(state, group, 0)?.raw)
        })?;
        let value = wechat_protocol::wire::decode_room(&raw, &self.group)?;
        let saved = self
            .core
            .save_live_roster(&self.account, raw, value.clone(), revision);
        self.log_unsaved(saved);
        Ok(value)
    }

    /// Read from the group's record whether new members need approval, and
    /// save the record in the profile. Another change to the group may be saved
    /// while the request is on the network; the record is then left out, since
    /// it can be older than what is saved.
    fn join_approval(&mut self) -> Result<Option<bool>> {
        let revision = self.core.group_revision(&self.account, &self.group)?;
        let requested = vec![self.group.clone()];
        let raw =
            self.request(|upstream, state, _| upstream.lookup_contacts_raw(state, &requested))?;
        let value = wechat_protocol::wire::decode_contacts(&raw, &requested)?;
        ensure!(
            value.results.iter().all(|result| *result == 0),
            codes::GROUP_CONTACT_UNAVAILABLE
        );
        let record = value
            .contacts
            .iter()
            .find(|contact| contact.username == self.group)
            .context(codes::GROUP_CONTACT_UNAVAILABLE)?;
        let approval = wechat_protocol::decode_group_join_approval(&record.raw)?;
        if self.core.group_revision(&self.account, &self.group)? == revision {
            let saved = self
                .core
                .save_live_contacts(&self.account, requested, raw, value);
            self.log_unsaved(saved);
        }
        Ok(approval)
    }

    /// What was read is known either way, so a failure to save it is only
    /// logged and the next read saves it.
    fn log_unsaved(&self, saved: Result<()>) {
        if let Err(error) = saved {
            eprintln!("[wechat-groups] a group read from WeChat was not saved: {error:#}");
        }
    }

    /// Send one change. Returns why its result is unknown, if it is.
    fn administer(&mut self, request: &GroupRpc) -> Result<Option<anyhow::Error>> {
        self.send_once(
            codes::GROUP_CHANGE_REJECTED,
            |upstream, state, _| upstream.group_mutation_raw(state, request),
            |raw| wechat_protocol::decode_group_administration(request, raw),
        )
    }
}

#[cfg(test)]
#[path = "group_administration_tests.rs"]
mod tests;
