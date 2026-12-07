//! The privacy settings and version read from an official contact row.

use super::*;
use wechat_error::codes;

#[derive(Debug, Serialize)]
pub(super) struct ContactPrivacySnapshot {
    pub(super) privacy: ContactPrivacySettings,
    pub(super) version: String,
}

pub(super) fn canonical_privacy(
    account: &str,
    username: &str,
    contact: &wechat_profile::Contact,
) -> Result<ContactPrivacySnapshot> {
    ensure!(
        contact.username == username,
        codes::CONTACT_PRIVACY_IDENTITY_CONFLICT
    );
    let flags = match contact.raw_fields.get("flag") {
        Some(wechat_profile::SqlValue::Integer(value)) => value
            .parse::<u32>()
            .context(codes::CONTACT_FLAGS_UNRESOLVED)?,
        _ => bail!(codes::CONTACT_FLAGS_UNRESOLVED),
    };
    let member = flag(contact);
    // The version covers the flags and membership. A remark write copies
    // WeChat's current record, so it does not depend on the saved remark.
    let version = digest(&serde_json::to_vec(&(
        "contact-privacy-v1",
        account,
        username,
        flags,
        member,
    ))?);
    Ok(ContactPrivacySnapshot {
        privacy: ContactPrivacySettings::from_contact_flags(flags),
        version,
    })
}

pub(super) fn ordinary_privacy_contact(contact: &wechat_profile::Contact, own: &str) -> Result<()> {
    wechat_protocol::ordinary_identity(&contact.username)?;
    let system = crate::peer_classification::peer_classification(&contact.username, None).category
        == crate::PeerCategory::System;
    let verified_service = matches!(contact.raw_fields.get("verify_flag"), Some(wechat_profile::SqlValue::Integer(value)) if value.parse::<u32>().is_ok_and(|value| value & 8 != 0));
    ensure!(
        !contact.is_group
            && !contact.username.contains('@')
            && contact.username != own
            && contact.local_type == Some(1)
            && !system
            && !verified_service
            && flag(contact),
        codes::ORDINARY_CONTACT_REQUIRED
    );
    Ok(())
}

/// The code to record on a contact change that is held because the contact's
/// privacy state is stale, unresolved or still pending, or because a label
/// it names was deleted or a name it uses was taken meanwhile; `None` for any
/// other error.
pub(super) fn privacy_hold_code(error: &anyhow::Error) -> Option<&'static str> {
    match wechat_error::ErrorCode::of(error) {
        Some(
            code @ (codes::STALE_CONTACT_PRIVACY
            | codes::CONTACT_PRIVACY_UNRESOLVED
            | codes::CONTACT_PRIVACY_PENDING
            | codes::CONTACT_LABEL_NOT_FOUND
            | codes::CONTACT_LABEL_NAME_TAKEN),
        ) => Some(code.as_str()),
        _ => None,
    }
}
