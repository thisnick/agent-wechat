//! Checking a queued contact mutation again just before it is sent: the
//! versions it was admitted against may have changed while it waited.
use super::*;

impl Core {
    /// Refuse a queued mutation whose request, contact or labels changed
    /// since admission, or that would now overlap a privacy change.
    pub(super) fn recheck_contact_attempt(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
    ) -> Result<()> {
        if let ContactMutation::AcceptRequest {
            id: request,
            expected_version,
            ..
        }
        | ContactMutation::DeleteRequest {
            id: request,
            expected_version,
        } = &attempt.action
        {
            let gone = matches!(attempt.action, ContactMutation::DeleteRequest { .. })
                && self.request_history_gone(account, request)?;
            if !gone {
                let row = self
                    .profile_reader_owned(account)?
                    .contact_request(&request_username(request)?)?;
                ensure!(
                    &row.version == expected_version,
                    codes::STALE_CONTACT_REQUEST
                );
            }
        }
        if let ContactMutation::UpdatePrivacy {
            username,
            expected_version,
            ..
        }
        | ContactMutation::UpdateRemark {
            username,
            expected_version,
            ..
        } = &attempt.action
        {
            // Only a change that sends something is checked again: one that
            // was already in place sends nothing.
            if attempt.rpc.is_some() {
                if super::wecom::is_wecom(username) {
                    self.current_wecom_contact(account, username, expected_version)?;
                } else {
                    self.current_contact_privacy(account, username, Some(expected_version))?;
                }
                self.ensure_no_active_contact_privacy(account, username, Some(id))?;
            }
        }
        if let ContactMutation::UpdateDescription {
            username,
            expected_version,
            ..
        } = &attempt.action
        {
            // It names only the description, so unlike a remark it needn't
            // wait for a flag change that is being sent.
            self.current_contact_privacy(account, username, Some(expected_version))?;
        }
        self.recheck_ordinary_mark(account, id, attempt)?;
        self.check_label_mutation(account, &attempt.action)?;
        if matches!(
            &attempt.action,
            ContactMutation::SendRequest {
                privacy: Some(_),
                ..
            } | ContactMutation::AcceptRequest {
                privacy: Some(_),
                ..
            }
        ) {
            let username = &attempt
                .target
                .as_ref()
                .context(codes::CONTACT_TARGET_MISSING)?
                .username;
            self.ensure_no_pending_contact_privacy(account, username)?;
            self.ensure_no_active_contact_privacy(account, username, Some(id))?;
        }
        Ok(())
    }
}
