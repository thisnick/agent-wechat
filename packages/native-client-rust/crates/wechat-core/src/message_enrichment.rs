//! Read-time additions to a normalized message that need the profile reader or
//! single-message read context: a shared contact card's matched contact and
//! single-read `recipientRef`, a Mini Program card's single-read page link
//! fields, and a pat's sentence filled in with current names. A payment's saved
//! status is added from a page's batch of statuses (`payments::PaymentStatuses`)
//! before these.
use crate::Core;
use serde_json::Value;

/// Whether a message gets read-time additions, so callers copy it only then.
pub(crate) fn needs_enrichment(msg: &wechat_profile::Message, single_message_read: bool) -> bool {
    crate::payments::payment_message(msg)
        || matches!(msg.message_type, 42 | 66 | 67)
        || crate::pats::is_pat(msg)
        || (single_message_read && crate::mini_program_cards::is_mini_program_message(msg))
}

impl Core {
    /// Apply the read-time additions to `value`, the normalized form of `msg`.
    pub(crate) fn enrich_normalized(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        msg: &wechat_profile::Message,
        own: Option<&str>,
        single_message_read: bool,
        value: &mut Value,
    ) {
        if matches!(msg.message_type, 42 | 66 | 67) {
            self.enrich_contact_card_summary(account, reader, msg, own, single_message_read, value);
        }
        if single_message_read && crate::mini_program_cards::is_mini_program_message(msg) {
            crate::mini_program_cards::enrich_message(msg, value);
        }
        if crate::pats::is_pat(msg) {
            crate::pats::render_for_read(reader, msg, value);
        }
    }
}
