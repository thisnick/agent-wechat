//! Contact label edits, as contact mutations: create a label (CGI 635), rename
//! one (637), delete one (636) and replace a contact's labels (638).
//!
//! Each edit is checked against the label list saved in the profile before it
//! is sent and again just before sending. Label edits take no idempotency key
//! from the caller, so a create first fetches the list from WeChat (CGI 639)
//! and, when a label already has the name, finishes with that label instead of
//! creating a second one: a retry after a lost reply gets the label the first
//! request made. After an accepted create, rename or delete the label list is
//! fetched again and the profile's `contact_label` table rewritten from it, as
//! the official client does after create and rename; it doesn't after delete,
//! but we do so the saved list stays right. If that fetch fails, it is queued
//! on the account's tick.
//!
//! Setting a contact's labels writes nothing locally, like the official
//! client: WeChat sends the contact back through contact sync (ModContact
//! field 61), which `save_contact_label_list` saves.
use super::*;
use wechat_protocol::contact_labels::{self as labels, ContactLabel, ContactLabelAssignment};

/// Whether this mutation creates, renames or deletes a label, after which the
/// label list is fetched again.
fn edits_label_list(action: &ContactMutation) -> bool {
    matches!(
        action,
        ContactMutation::CreateLabel { .. }
            | ContactMutation::RenameLabel { .. }
            | ContactMutation::DeleteLabel { .. }
    )
}

/// Whether this mutation is a label edit.
pub(super) fn label_edit(action: &ContactMutation) -> bool {
    edits_label_list(action) || matches!(action, ContactMutation::SetLabels { .. })
}

impl Core {
    /// Check a label edit against the saved label list, and for a contact's
    /// labels against the contact's version, before it is admitted and again
    /// before it is sent. Other mutations pass.
    pub(super) fn check_label_mutation(
        &self,
        account: &str,
        action: &ContactMutation,
    ) -> Result<()> {
        if !label_edit(action) {
            return Ok(());
        }
        let saved = self.profile_reader_owned(account)?.contact_labels()?;
        let known = |id: u32| saved.iter().any(|label| label.id == id);
        match action {
            // A saved label with this name is returned instead, after the
            // list is fetched before sending.
            ContactMutation::CreateLabel { name } => labels::validate_label_name(name)?,
            ContactMutation::RenameLabel { label_id, name } => {
                ensure!(known(*label_id), codes::CONTACT_LABEL_NOT_FOUND);
                labels::validate_label_name(name)?;
                ensure!(
                    !saved
                        .iter()
                        .any(|label| label.id != *label_id && label.name == *name),
                    codes::CONTACT_LABEL_NAME_TAKEN
                );
            }
            ContactMutation::DeleteLabel { label_id } => {
                ensure!(known(*label_id), codes::CONTACT_LABEL_NOT_FOUND);
            }
            ContactMutation::SetLabels {
                username,
                label_ids,
                expected_version,
            } => {
                self.current_contact_privacy(account, username, Some(expected_version))?;
                // Refuses ID 0 and repeated IDs.
                labels::join_label_ids(label_ids)?;
                ensure!(
                    label_ids.iter().all(|id| known(*id)),
                    codes::CONTACT_LABEL_NOT_FOUND
                );
            }
            _ => {}
        }
        Ok(())
    }

    /// The request a checked label edit sends; `None` when renaming a label to
    /// the name it already has.
    pub(super) fn label_mutation_rpc(
        &self,
        account: &str,
        action: &ContactMutation,
        state: &AccountState,
    ) -> Result<Option<ContactRpc>> {
        self.check_label_mutation(account, action)?;
        Ok(match action {
            ContactMutation::CreateLabel { name } => {
                Some(labels::add_labels_request(state, &[name.as_str()])?)
            }
            ContactMutation::RenameLabel { label_id, name } => {
                let unchanged = self
                    .profile_reader_owned(account)?
                    .contact_labels()?
                    .iter()
                    .any(|label| label.id == *label_id && label.name == *name);
                if unchanged {
                    None
                } else {
                    Some(labels::rename_label_request(
                        state,
                        &ContactLabel {
                            id: *label_id,
                            name: name.clone(),
                        },
                    )?)
                }
            }
            ContactMutation::DeleteLabel { label_id } => {
                Some(labels::delete_labels_request(state, &[*label_id])?)
            }
            ContactMutation::SetLabels {
                username,
                label_ids,
                ..
            } => Some(labels::modify_contact_labels_request(
                state,
                &[ContactLabelAssignment {
                    username: username.clone(),
                    label_ids: label_ids.clone(),
                }],
            )?),
            _ => bail!(codes::INVALID_CONTACT_OPERATION),
        })
    }

    /// Whether a contact's labels, as a contact read shows them (saved IDs
    /// that are in the saved label list), are already the requested set, in
    /// any order; false for other mutations.
    pub(super) fn label_set_unchanged(
        &self,
        account: &str,
        action: &ContactMutation,
    ) -> Result<bool> {
        let ContactMutation::SetLabels {
            username,
            label_ids,
            ..
        } = action
        else {
            return Ok(false);
        };
        let reader = self.profile_reader_owned(account)?;
        let names = crate::runtime::contact_labels::saved_label_names(&reader);
        let shown: std::collections::BTreeSet<u32> =
            crate::runtime::contact_labels::saved_label_ids(&reader.contact(username)?)
                .into_iter()
                .filter(|id| names.contains_key(id))
                .collect();
        Ok(shown == label_ids.iter().copied().collect())
    }

    /// After a create, rename or delete whose reply was lost or refused,
    /// queue a label list fetch, so a retry is checked against what WeChat
    /// has rather than a saved list that may be behind.
    pub(super) fn queue_label_refresh_after_edit(&self, account: &str, action: &ContactMutation) {
        if edits_label_list(action) {
            self.queue_contact_label_refresh(account);
        }
    }

    /// Before a create is sent, fetch the label list from WeChat and save it,
    /// as `refetch_contact_labels` does, and return the label that already has
    /// `name`, if any. Then nothing is sent: a retry, or a second request for
    /// the same name, gets the existing label. A failed fetch fails the
    /// create before anything is sent.
    pub(super) fn existing_label_before_create(
        &self,
        account: &str,
        name: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<Option<ContactLabel>> {
        Ok(self
            .refetch_contact_labels(account, permit)?
            .into_iter()
            .find(|label| label.name == name))
    }

    /// After WeChat accepts a create, rename or delete, fetch the label list
    /// again while the network permit is held, so the next edit sees it. A
    /// failed fetch, or a refused edit, queues a fetch for the account's tick;
    /// losing the account lock while the fetch ran stops the mutation.
    pub(super) fn refetch_labels_after_edit(
        &self,
        account: &str,
        attempt: &Attempt,
        receipts: &Receipts,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<()> {
        // Nothing was sent for a reused create or a rename to the same name.
        if !edits_label_list(&attempt.action)
            || attempt.rpc.is_none()
            || receipts.reused_label.is_some()
        {
            return Ok(());
        }
        let accepted = receipts
            .reply
            .as_deref()
            .and_then(|raw| wechat_protocol::protobuf::decode(raw).ok())
            .and_then(|fields| wechat_protocol::protobuf::base_code(&fields).ok())
            == Some(0);
        if !accepted {
            self.queue_contact_label_refresh(account);
            return Ok(());
        }
        if let Err(error) = self.refetch_contact_labels(account, permit) {
            if permit.guard.is_none() {
                return Err(error);
            }
            self.queue_contact_label_refresh(account);
        }
        Ok(())
    }

    /// Describe an accepted label edit in its operation's result, with its
    /// final `profileProjection`: a contact's labels are saved when WeChat's
    /// contact sync brings them (`via_contact_sync`); a create, rename or
    /// delete is `complete` once the saved list shows it, and otherwise
    /// `awaiting_label_refresh` with a list fetch queued (the label list's
    /// `refreshPending` tells when it ran).
    pub(super) fn project_label_mutation(
        &self,
        account: &str,
        attempt: &Attempt,
        receipts: &Receipts,
        op: &mut Operation,
    ) -> Result<()> {
        op.result["changed"] = json!(
            attempt.rpc.is_some()
                && receipts.reused_label.is_none()
                && !attempt.label_set_unchanged
        );
        let saved = self.profile_reader_owned(account)?.contact_labels()?;
        let shown = match &attempt.action {
            ContactMutation::CreateLabel { .. } => {
                let label = match &receipts.reused_label {
                    Some(label) => label.clone(),
                    None => {
                        let raw = receipts
                            .reply
                            .as_deref()
                            .context(codes::CONTACT_REPLY_MISSING)?;
                        let created = labels::decode_added_labels(raw)
                            .map_err(|_| anyhow::anyhow!(codes::CONTACT_REPLY_UNVERIFIED))?;
                        let [label] = <[ContactLabel; 1]>::try_from(created)
                            .map_err(|_| anyhow::anyhow!(codes::CONTACT_REPLY_UNVERIFIED))?;
                        label
                    }
                };
                op.result["label"] = json!({"id":label.id,"name":label.name});
                op.result["reused"] = json!(receipts.reused_label.is_some());
                saved
                    .iter()
                    .any(|row| row.id == label.id && row.name == label.name)
            }
            ContactMutation::RenameLabel { label_id, name } => {
                op.result["label"] = json!({"id":label_id,"name":name});
                saved
                    .iter()
                    .any(|row| row.id == *label_id && row.name == *name)
            }
            ContactMutation::DeleteLabel { label_id } => {
                op.result["labelId"] = json!(label_id);
                !saved.iter().any(|row| row.id == *label_id)
            }
            ContactMutation::SetLabels {
                username,
                label_ids,
                ..
            } => {
                op.result["peerId"] = json!(username);
                op.result["labelIds"] = json!(label_ids);
                op.result["profileProjection"] = json!("via_contact_sync");
                return Ok(());
            }
            _ => return Ok(()),
        };
        if !shown {
            self.queue_contact_label_refresh(account);
        }
        op.result["profileProjection"] = json!(if shown {
            "complete"
        } else {
            "awaiting_label_refresh"
        });
        Ok(())
    }
}

#[cfg(test)]
#[path = "contact_label_edits_tests.rs"]
mod tests;
