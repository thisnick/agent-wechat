//! Folding a pinned WeCom (`@openim`) chat. Linux 4.1.13.26 sends CGI 806
//! type 17 (fold) and then type 1 (unpin) without waiting for the first
//! reply. This sends the unpin as a second step only once WeChat accepts the
//! fold, with the same journal as every contact mutation: the step is marked
//! begun before it is sent and its reply is sealed before it is read. A
//! refused fold sends no unpin; a stop or a lost reply at either step leaves
//! the operation for review, and repair never sends. Phases and states are
//! the store's strings, as everywhere in the contact mutation journal.
use super::*;

/// Whether a CGI 806 reply's BaseResponse accepted the change.
fn accepted(raw: &[u8]) -> Result<bool> {
    use wechat_protocol::protobuf as p;
    Ok(p::base_code(&p::decode(raw)?)? == 0)
}

impl Core {
    /// Send the unpin after the fold's reply is sealed. A fold WeChat didn't
    /// accept, or whose reply can't be read, finishes from that reply alone.
    pub(super) fn execute_wecom_unpin(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        mut receipts: Receipts,
        mut session: super::wecom::ContactSession,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<()> {
        let unpin = attempt
            .unpin
            .as_ref()
            .context(codes::CONTACT_TARGET_MISSING)?;
        let folded = receipts.reply.as_deref().map(accepted).transpose();
        if !matches!(folded, Ok(Some(true))) {
            return self.finish_contact(account, id, attempt, &mut receipts);
        }
        let mut op = self.store.contact_mutation(account, id)?.operation;
        op.updated_at = now();
        self.store.advance_contact_mutation(&op, "queued", 1)?;
        // The fold's reply can change the session's cookie: continue from the
        // session it saved, which must still be the fenced one.
        session.state = self.session_state(account, &session.fence)?;
        session.expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        ensure!(
            self.store.begin_contact_step(
                account,
                id,
                1,
                &session.expected,
                attempt.epoch.as_deref(),
                &attempt.owner
            )?,
            codes::CONTACT_STEP_CONFLICT
        );
        let reply = permit.transfer(self, account, || {
            self.account_upstream(account)?
                .contact_rpc_raw(&mut session.state, unpin)
        })?;
        receipts.unpin_reply = Some(reply);
        receipts.time = Some(wechat_store::unix_seconds());
        let sealed = self.vault.seal(
            account,
            &purpose(id, "receipts"),
            &serde_json::to_vec(&receipts)?,
        )?;
        self.store.receive_contact_step(account, id, 1, &sealed)?;
        self.save_network_state(
            account,
            &session.state,
            &session.expected,
            &session.fence,
            session.desired.as_deref(),
        )?;
        self.finish_contact(account, id, attempt, &mut receipts)
    }

    /// Read the unpin's reply into an operation whose fold WeChat accepted.
    /// Returns true when the operation can finish. Without a reply (a stop
    /// or a lost reply) it stays as it is, for review. A refused unpin fails
    /// the operation as partial: the fold still lands when sync shows it.
    pub(super) fn record_wecom_unpin_outcome(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &Receipts,
        op: &mut Operation,
    ) -> Result<bool> {
        if attempt.unpin.is_none() {
            return Ok(true);
        }
        let Some(raw) = receipts.unpin_reply.as_deref() else {
            return Ok(false);
        };
        let step = self.store.contact_mutation(account, id)?.step;
        if accepted(raw)? {
            op.result["unpinned"] = json!(true);
            return Ok(true);
        }
        op.result["unpinned"] = json!(false);
        op.result["remoteOutcome"] = json!("partial");
        // Partial failures stay listed for contact sync to settle.
        op.result["partial"] = json!(true);
        op.result["code"] = json!(codes::WECOM_UNPIN_REJECTED.to_string());
        op.result["profileProjection"] = json!(super::finish::AWAITING_CONTACT_SYNC);
        if let ContactMutation::SetContactFlag { username, .. } = &attempt.action {
            op.result["peerId"] = json!(username);
        }
        op.state = "failed".into();
        op.updated_at = now();
        self.store.advance_contact_mutation(op, "failed", step)?;
        if let ContactMutation::SetContactFlag { username, .. } = &attempt.action {
            // Sync may already have saved the fold.
            self.settle_saved_wecom_edits(account, username)?;
        }
        Ok(false)
    }
}

impl Core {
    /// An accepted unpin replaces any earlier pin edit of the chat still
    /// waiting for sync: sync now shows the chat unpinned.
    pub(super) fn supersede_unpinned(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
    ) -> Result<()> {
        match (&attempt.unpin, &attempt.action) {
            (Some(_), ContactMutation::SetContactFlag { username, .. }) => {
                self.supersede_wecom_pin_edits(account, id, username)
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "contact_wecom_fold_tests.rs"]
mod tests;
