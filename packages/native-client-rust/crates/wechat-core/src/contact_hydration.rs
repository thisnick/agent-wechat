//! What an exact contact lookup (CGI 182) answered for each contact it asked
//! about: saved, refused, or a record this build couldn't read, which saves
//! nothing. Metadata refresh, the remark lookups and the friend profile
//! backfill read the answer from here.
use super::*;
use wechat_protocol::ContactLookup;

/// A contact WeChat refused to look up (result code 1). It doesn't prove the
/// contact was deleted or is permanently unavailable.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CatalogRejection {
    pub(super) username: String,
    pub(super) service_code: i32,
}

/// What an exact lookup of known contacts answered.
pub(super) struct ContactHydration {
    /// Records saved.
    pub(super) applied: usize,
    /// Contacts refused or left without an answer.
    pub(super) failed: usize,
    /// Contacts left without an answer.
    pub(super) unresolved: usize,
    /// Contacts the service answered for: saved, refused, or a record that
    /// couldn't be read.
    pub(super) settled: Vec<String>,
    /// Contacts refused.
    pub(super) rejections: Vec<CatalogRejection>,
    /// Of `settled`, the contacts whose record couldn't be read, so nothing
    /// was saved for them.
    pub(super) unreadable: Vec<String>,
}

impl ContactHydration {
    /// The contacts the lookup saved or WeChat refused, leaving out those
    /// whose record couldn't be read.
    pub(super) fn saved_or_refused(self) -> Vec<String> {
        let unreadable = self.unreadable;
        self.settled
            .into_iter()
            .filter(|name| !unreadable.contains(name))
            .collect()
    }
}

/// What applying a staged reply saved.
#[derive(Debug)]
pub(super) struct AppliedReceipt {
    /// Records, or roster members, saved.
    pub(super) count: usize,
    /// Contacts whose record couldn't be read, so nothing was saved for them.
    pub(super) unreadable: Vec<String>,
}

/// Sort the requested contacts by the reply's per-contact results. `applied`
/// is the number of records saved, when already known.
pub(super) fn contact_hydration(
    requested: &[String],
    reply: &ContactLookup,
    applied: usize,
) -> ContactHydration {
    let mut out = ContactHydration {
        applied,
        failed: 0,
        unresolved: 0,
        settled: vec![],
        rejections: vec![],
        unreadable: vec![],
    };
    for (index, username) in requested.iter().enumerate() {
        let present = reply
            .contacts
            .iter()
            .any(|record| &record.username == username);
        match reply.results.get(index).copied() {
            Some(0) | None if present => out.settled.push(username.clone()),
            Some(1) => {
                out.failed += 1;
                out.settled.push(username.clone());
                out.rejections.push(CatalogRejection {
                    username: username.clone(),
                    service_code: 1,
                });
            }
            _ => {
                out.failed += 1;
                out.unresolved += 1;
            }
        }
    }
    out
}
