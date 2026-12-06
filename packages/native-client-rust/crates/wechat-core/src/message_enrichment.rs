//! Read-time additions to a normalized message that need the profile reader:
//! a payment's saved status, a shared contact card's matched contact, and a
//! pat's sentence filled in with current names.
use crate::Core;
use serde_json::Value;

/// Whether a message gets read-time additions, so callers copy it only then.
pub(crate) fn needs_enrichment(msg: &wechat_profile::Message) -> bool {
    crate::payments::payment_message(msg)
        || matches!(msg.message_type, 42 | 66 | 67)
        || crate::pats::is_pat(msg)
}

impl Core {
    /// Apply the read-time additions to `value`, the normalized form of `msg`.
    pub(crate) fn enrich_normalized(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        msg: &wechat_profile::Message,
        own: Option<&str>,
        include_card_recipient_ref: bool,
        value: &mut Value,
    ) {
        if crate::payments::payment_message(msg) {
            crate::payments::apply_saved_status(reader, msg, value);
        }
        if matches!(msg.message_type, 42 | 66 | 67) {
            self.enrich_contact_card_summary(
                account,
                reader,
                msg,
                own,
                include_card_recipient_ref,
                value,
            );
        }
        if crate::pats::is_pat(msg) {
            crate::pats::render_for_read(reader, msg, value);
        }
    }
}
