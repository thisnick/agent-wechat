//! What an exact contact lookup (CGI 182) answered for each contact it asked
//! about: saved, refused, or a record this build couldn't read, which saves
//! nothing and doesn't settle the contact. Metadata refresh, the catalog
//! sync, the remark lookups and the friend profile backfill read the answer
//! from here.
use super::contact_remarks::MAX_ATTEMPTS;
use super::*;
use anyhow::ensure;
use std::collections::BTreeMap;
use wechat_error::codes;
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
    /// Contacts refused, left without an answer, or whose record couldn't be
    /// read.
    pub(super) failed: usize,
    /// Contacts left without an answer.
    pub(super) unresolved: usize,
    /// Contacts the lookup saved or WeChat refused.
    pub(super) settled: Vec<String>,
    /// Contacts refused.
    pub(super) rejections: Vec<CatalogRejection>,
    /// Contacts whose record couldn't be read, so nothing was saved for them.
    /// They aren't in `settled` and count as `failed`.
    pub(super) unreadable: Vec<String>,
}

impl ContactHydration {
    /// Take the contacts whose record couldn't be read out of `settled` and
    /// count them as failed: WeChat answered, but nothing was saved.
    pub(super) fn take_unreadable(&mut self, unreadable: Vec<String>) {
        let before = self.settled.len();
        self.settled.retain(|name| !unreadable.contains(name));
        self.failed += before - self.settled.len();
        self.unreadable = unreadable;
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CatalogHydration {
    schema: u32,
    pub(super) settled: Vec<String>,
    pub(super) rejections: Vec<CatalogRejection>,
    /// Contacts whose record couldn't be read, with the passes that tried
    /// them. One that reaches [`MAX_ATTEMPTS`] is settled and given up.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    unreadable: BTreeMap<String, u8>,
}
pub(super) fn catalog_hydration(
    bytes: Option<&[u8]>,
    catalog: &[String],
) -> Result<CatalogHydration> {
    let mut out = match bytes {
        Some(bytes) => match serde_json::from_slice::<Vec<String>>(bytes) {
            Ok(settled) => CatalogHydration {
                schema: 1,
                settled,
                ..Default::default()
            },
            Err(_) => serde_json::from_slice(bytes)?,
        },
        None => CatalogHydration {
            schema: 1,
            ..Default::default()
        },
    };
    ensure!(
        out.schema == 1 && out.settled.len() <= catalog.len(),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    let mut settled = std::collections::HashSet::new();
    ensure!(
        out.settled
            .iter()
            .all(|name| catalog.contains(name) && settled.insert(name.clone())),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    let mut rejected = std::collections::HashSet::new();
    ensure!(
        out.rejections.iter().all(|r| r.service_code == 1
            && settled.contains(&r.username)
            && rejected.insert(r.username.clone())),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    ensure!(
        out.unreadable.iter().all(|(name, attempts)| {
            catalog.contains(name) && (1..=MAX_ATTEMPTS).contains(attempts)
        }),
        codes::INVALID_METADATA_HYDRATION_CHECKPOINT
    );
    // Keep stable serialization and the existing catalog order on replay.
    out.settled
        .sort_by_key(|name| catalog.iter().position(|candidate| candidate == name));
    Ok(out)
}
impl CatalogHydration {
    /// Take in one lookup of catalog contacts: settle those saved or refused,
    /// and count a pass for each whose record couldn't be read. One still
    /// unreadable after [`MAX_ATTEMPTS`] passes is settled too, so a single
    /// malformed record can't hold the catalog. Returns those given up now.
    fn record(&mut self, outcome: &ContactHydration) -> Vec<String> {
        self.settled.extend(outcome.settled.iter().cloned());
        self.rejections.extend(outcome.rejections.iter().cloned());
        let mut given_up = Vec::new();
        for name in &outcome.unreadable {
            let attempts = self.unreadable.entry(name.clone()).or_default();
            *attempts = attempts.saturating_add(1).min(MAX_ATTEMPTS);
            if *attempts == MAX_ATTEMPTS && !self.settled.contains(name) {
                self.settled.push(name.clone());
                given_up.push(name.clone());
            }
        }
        given_up
    }
    /// Contacts whose record couldn't be read and that are still retried, so
    /// the page isn't finished yet.
    pub(super) fn unreadable_waiting(&self) -> usize {
        self.unreadable
            .keys()
            .filter(|name| !self.settled.contains(name))
            .count()
    }
    /// Contacts given up after their record couldn't be read on every pass.
    pub(super) fn unreadable_given_up(&self) -> usize {
        self.unreadable.len() - self.unreadable_waiting()
    }
}

impl Core {
    /// Take one catalog lookup into the page's progress, reporting each
    /// contact given up after its record couldn't be read on every pass.
    pub(super) fn record_catalog_lookup(
        &self,
        account: &str,
        progress: &mut CatalogHydration,
        outcome: &ContactHydration,
    ) -> Result<()> {
        for name in progress.record(outcome) {
            self.store.append_event(
                account,
                "contacts.lookup",
                &json!({"contactId":name,"state":"dropped","reason":"contact_record_unreadable","attempts":MAX_ATTEMPTS,"released":false,"error":null,"source":"catalog"}),
            )?;
        }
        Ok(())
    }
}

/// The result of a catalog pass. `unreadable` counts contacts given up after
/// their record couldn't be read on every pass up to the bound.
pub(super) fn contact_catalog_result(
    count: usize,
    pages: u32,
    catalog_complete: bool,
    unavailable: usize,
    unreadable: usize,
) -> Value {
    let failed = unavailable + unreadable;
    let reason = if !catalog_complete {
        json!("page_bound")
    } else if unavailable > 0 {
        json!("contact_lookup_unavailable")
    } else if unreadable > 0 {
        json!("contact_record_unreadable")
    } else {
        Value::Null
    };
    json!({
        "recordCount": count,
        "failedItems": failed,
        "pages": pages,
        "complete": catalog_complete && failed == 0,
        "catalogComplete": catalog_complete,
        "unavailableCount": unavailable,
        "unreadableCount": unreadable,
        "reason": reason,
        "resumeAvailable": !catalog_complete || unavailable > 0,
        "coverage": "contact_inventory",
        "profileProjection": if failed == 0 { "complete" } else { "partial" },
    })
}
/// A pass that stopped before finishing a page because some of its records
/// couldn't be read yet; the next pass asks for them again.
pub(super) fn unreadable_catalog_result(
    count: usize,
    pages: u32,
    unavailable: usize,
    waiting: usize,
) -> Value {
    json!({
        "recordCount": count,
        "failedItems": unavailable + waiting,
        "pages": pages,
        "complete": false,
        "reason": "unreadable_contact_records",
        "catalogComplete": false,
        "unavailableCount": unavailable,
        "unreadableCount": waiting,
        "resumeAvailable": true,
        "profileProjection": "partial",
    })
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
