//! An explicit refresh of one group: its record, its details and its members.
use super::*;

impl Core {
    /// Read the group's record, details and member list. Only the member list
    /// says who the administrators are. When only it can't be read, the rest
    /// stays saved and the result says that the members weren't refreshed.
    pub(super) fn refresh_group(&self, account: &str, group_id: String) -> Result<Value> {
        let outcome = self.metadata_contact_lookup(account, std::slice::from_ref(&group_id))?;
        self.refresh_group_detail(account, group_id.clone())?;
        let members = self.refresh_group_roster(account, group_id, 0);
        if let Err(error) = &members {
            if session_auth::authentication_required(error) {
                return members;
            }
            eprintln!("[wechat-groups] a group's members were not refreshed: {error:#}");
        }
        Ok(json!({
            "recordCount": outcome.applied + 1,
            "membersRefreshed": members.is_ok(),
            "failedItems": outcome.failed + usize::from(members.is_err()),
            "profileProjection": "partial",
            "coverage": "group_metadata",
        }))
    }

    fn refresh_group_detail(&self, account: &str, group_id: String) -> Result<()> {
        let profile_revision = self.group_revision(account, &group_id)?;
        let epoch = self.store.runtime(account, "logout-epoch")?;
        let upstream = self.account_upstream(account)?;
        let read = || {
            self.group_read(account, epoch.as_deref(), |state| {
                upstream.group_detail_raw(state, &group_id)
            })
        };
        let raw = match read() {
            // Renewed between two reads: a read refuses to save its session
            // when the saved one changed since it started.
            Err(error) if auth_rejected(&error) => {
                let state = self.account_state(account)?;
                let state = upstream.renew_session(&state, &self.computer_name())?;
                self.save_state(account, &state)?;
                read()
            }
            reply => reply,
        }?;
        let id = self.stage_metadata_body(
            account,
            ReceiptBody::GroupDetail {
                group_id,
                raw,
                profile_revision,
            },
        )?;
        self.apply_metadata_receipt(account, &id, false)?;
        Ok(())
    }

    pub(super) fn refresh_group_members(
        &self,
        account: &str,
        group_id: String,
        version: u32,
    ) -> Result<Value> {
        self.metadata_contact_lookup(account, std::slice::from_ref(&group_id))?;
        self.refresh_group_roster(account, group_id, version)
    }

    fn refresh_group_roster(&self, account: &str, group_id: String, version: u32) -> Result<Value> {
        let mut state = self.account_state(account)?;
        let profile_revision = self.group_revision(account, &group_id)?;
        let upstream = self.account_upstream(account)?;
        let reply = match upstream.lookup_room_receipt(&mut state, &group_id, version) {
            Err(error) if auth_rejected(&error) => {
                state = upstream.renew_session(&state, &self.computer_name())?;
                upstream.lookup_room_receipt(&mut state, &group_id, version)
            }
            reply => reply,
        }?;
        self.save_state(account, &state)?;
        let complete = reply.value.full_member_ids.is_some();
        let id = self.stage_metadata_body(
            account,
            ReceiptBody::Roster {
                reply,
                complete,
                profile_revision,
            },
        )?;
        let count = self.apply_metadata_receipt(account, &id, false)?.count;
        Ok(json!({
            "memberCount": count,
            "profileProjection": "complete",
            "completeRoster": complete,
        }))
    }
}
