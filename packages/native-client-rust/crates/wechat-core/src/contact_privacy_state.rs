//! Operational freshness guards for privacy derived from canonical contact rows.
use super::*;
use wechat_profile::SqlValue;
use wechat_protocol::wire::ContactRecord;

#[derive(Serialize, Deserialize)]
struct PrivacyInvalidation {
    previous_revision: Option<Vec<u8>>,
}

fn key(kind: &str, username: &str) -> String {
    format!("contact-privacy-{kind}:{username}")
}

/// Whether a record can change a contact's privacy: every record replaces
/// the flag column, which holds the privacy bits, for an ordinary username.
fn relevant(username: &str) -> bool {
    !username.contains('@')
}

impl Core {
    pub(super) fn mark_partial_contact_privacy_pending(
        &self,
        account: &str,
        username: &str,
        operation: &str,
    ) -> Result<()> {
        self.store
            .put_runtime(account, &key("revision", username), operation.as_bytes())?;
        self.store
            .put_runtime(account, &key("unresolved", username), operation.as_bytes())
    }

    pub(super) fn contact_privacy_resolved(&self, account: &str, username: &str) -> Result<bool> {
        Ok(self
            .store
            .runtime(account, &key("unresolved", username))?
            .is_none())
    }

    /// Keep only receipt ordering and an unresolved marker, never a privacy-state copy.
    pub(super) fn invalidate_contact_privacy(
        &self,
        account: &str,
        record: &ContactRecord,
        receipt: &str,
    ) -> Result<()> {
        if !relevant(&record.username) {
            return Ok(());
        }
        let revision_key = key("revision", &record.username);
        let phase_key = format!("contact-privacy-observation:{receipt}:{}", record.username);
        let current = self.store.runtime(account, &revision_key)?;
        let prior = if let Some(raw) = self.store.runtime(account, &phase_key)? {
            serde_json::from_slice::<PrivacyInvalidation>(&raw)?
        } else {
            let prior = PrivacyInvalidation {
                previous_revision: current.clone(),
            };
            self.store
                .put_runtime(account, &phase_key, &serde_json::to_vec(&prior)?)?;
            prior
        };
        if current != prior.previous_revision && current.as_deref() != Some(receipt.as_bytes()) {
            return Ok(());
        }
        self.store
            .put_runtime(account, &revision_key, receipt.as_bytes())?;
        // Even a full replacement stays unresolved until the owned profile write
        // completes. This also prevents a failed write from exposing old flags.
        self.store.put_runtime(
            account,
            &key("unresolved", &record.username),
            receipt.as_bytes(),
        )
    }

    /// Clear freshness once the record's row is written: its flag, or the
    /// saved one its field controls keep, is then canonical.
    pub(super) fn settle_contact_privacy_projection(
        &self,
        account: &str,
        username: &str,
        receipt: &str,
    ) -> Result<()> {
        if !relevant(username)
            || self
                .store
                .runtime(account, &key("revision", username))?
                .as_deref()
                != Some(receipt.as_bytes())
        {
            return Ok(());
        }
        let current = self.profile_reader_owned(account)?.contact(username)?;
        let Some(SqlValue::Integer(flag)) = current.raw_fields.get("flag") else {
            return Ok(());
        };
        let flag: u32 = flag.parse()?;
        self.store
            .clear_runtime(account, &key("unresolved", username))?;
        self.settle_contact_relationship(account, username, flag & 1 != 0, receipt)?;
        self.settle_partial_contact_privacy(account, username)
    }

    /// Clear the unresolved mark `receipt` left when no record will settle
    /// it: a contact lookup that WeChat answered without a readable record
    /// leaves the saved flag canonical. Only the mark is cleared; pending
    /// friend and privacy operations stay pending until a readable record
    /// arrives. While a privacy change WeChat applied in part waits for that
    /// record, the mark is its only read guard, so it stays. Returns whether
    /// a mark was cleared.
    pub(super) fn release_contact_privacy(
        &self,
        account: &str,
        username: &str,
        receipt: &str,
    ) -> Result<bool> {
        let unresolved = key("unresolved", username);
        if self
            .store
            .runtime(account, &key("revision", username))?
            .as_deref()
            != Some(receipt.as_bytes())
            || self.store.runtime(account, &unresolved)?.is_none()
            || self.partial_contact_privacy_waiting(account, username)?
        {
            return Ok(false);
        }
        self.store.clear_runtime(account, &unresolved)?;
        Ok(true)
    }

    /// The receipt that owns the contact's unresolved privacy mark, if one
    /// is set.
    pub(super) fn contact_privacy_owner(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Option<Vec<u8>>> {
        if self.contact_privacy_resolved(account, username)? {
            return Ok(None);
        }
        self.store.runtime(account, &key("revision", username))
    }
}
