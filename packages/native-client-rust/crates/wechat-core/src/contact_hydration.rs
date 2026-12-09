//! What an exact contact lookup (CGI 182) answered for each contact it asked
//! about: saved, refused, or a record this build couldn't read, which saves
//! nothing and doesn't settle the contact. Metadata refresh, the catalog
//! sync, the remark lookups and the friend profile backfill read the answer
//! from here.
use super::contact_remarks::{LookupFailure, MAX_ATTEMPTS};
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
                rejections: vec![],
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
    // Keep stable serialization and the existing catalog order on replay.
    out.settled
        .sort_by_key(|name| catalog.iter().position(|candidate| candidate == name));
    Ok(out)
}
/// The runtime key counting, for catalog page `id`, the passes that couldn't
/// read each contact's record. It sits beside the page's checkpoint rather
/// than in it, so an earlier build still reads that checkpoint.
fn unreadable_key(id: &str) -> String {
    format!("metadata-unreadable:{id}")
}

impl Core {
    /// The passes so far, for each contact of catalog page `id` whose record
    /// couldn't be read.
    pub(super) fn catalog_unreadable(
        &self,
        account: &str,
        id: &str,
        catalog: &[String],
    ) -> Result<BTreeMap<String, u8>> {
        let key = unreadable_key(id);
        let Some(sealed) = self.store.runtime(account, &key)? else {
            return Ok(BTreeMap::new());
        };
        let passes: BTreeMap<String, u8> =
            serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
        ensure!(
            passes.iter().all(|(name, attempts)| {
                catalog.contains(name) && (1..=MAX_ATTEMPTS).contains(attempts)
            }),
            codes::INVALID_METADATA_HYDRATION_CHECKPOINT
        );
        Ok(passes)
    }

    /// Take one lookup of catalog page `id`'s contacts into its progress:
    /// settle those saved or refused, and count a pass for each whose record
    /// couldn't be read. One still unreadable after [`MAX_ATTEMPTS`] passes is
    /// settled too and reported, so a single malformed record can't hold the
    /// catalog. Returns how many were given up now.
    pub(super) fn record_catalog_lookup(
        &self,
        account: &str,
        (id, catalog): (&str, &[String]),
        progress: &mut CatalogHydration,
        outcome: &ContactHydration,
    ) -> Result<usize> {
        progress.settled.extend(outcome.settled.iter().cloned());
        progress
            .rejections
            .extend(outcome.rejections.iter().cloned());
        let mut passes = self.catalog_unreadable(account, id, catalog)?;
        passes.retain(|name, _| !outcome.settled.contains(name));
        let mut given_up = Vec::new();
        let unreadable: std::collections::BTreeSet<&String> = outcome.unreadable.iter().collect();
        for name in unreadable {
            let attempts = passes.entry(name.clone()).or_default();
            *attempts = attempts.saturating_add(1).min(MAX_ATTEMPTS);
            if *attempts == MAX_ATTEMPTS && !progress.settled.contains(name) {
                progress.settled.push(name.clone());
                given_up.push(name.clone());
            }
        }
        let key = unreadable_key(id);
        self.store.put_runtime(
            account,
            &key,
            &self
                .vault
                .seal(account, &key, &serde_json::to_vec(&passes)?)?,
        )?;
        for name in &given_up {
            self.store.append_event_once(
                account,
                &format!("catalog-unreadable:{id}:{name}"),
                "contacts.lookup",
                &json!({"contactId":name,"state":"dropped","reason":LookupFailure::RecordUnreadable,
                    "attempts":MAX_ATTEMPTS,"released":false,"error":null,"source":"catalog"}),
            )?;
        }
        Ok(given_up.len())
    }

    /// Contacts of catalog page `id` whose record couldn't be read and that
    /// are still retried, so the page isn't finished yet.
    pub(super) fn catalog_unreadable_waiting(
        &self,
        account: &str,
        (id, catalog): (&str, &[String]),
        progress: &CatalogHydration,
    ) -> Result<usize> {
        Ok(self
            .catalog_unreadable(account, id, catalog)?
            .keys()
            .filter(|name| !progress.settled.contains(name))
            .count())
    }

    /// Forget catalog page `id`'s pass counts once the page is finished.
    pub(super) fn clear_catalog_unreadable(&self, account: &str, id: &str) -> Result<()> {
        self.store.clear_runtime(account, &unreadable_key(id))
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
/// A pass that stopped before finishing a page because `waiting` of its
/// records couldn't be read yet; the next pass asks for them again.
/// `given_up` counts records this pass gave up on other pages.
pub(super) fn unreadable_catalog_result(
    count: usize,
    pages: u32,
    unavailable: usize,
    (waiting, given_up): (usize, usize),
) -> Value {
    json!({
        "recordCount": count,
        "failedItems": unavailable + waiting + given_up,
        "pages": pages,
        "complete": false,
        "reason": "unreadable_contact_records",
        "catalogComplete": false,
        "unavailableCount": unavailable,
        "unreadableCount": waiting + given_up,
        "resumeAvailable": true,
        "coverage": "contact_inventory",
        "profileProjection": "partial",
    })
}
/// A pass that stopped because `unresolved` contacts got no answer.
/// `unreadable` counts records this pass gave up on.
pub(super) fn unresolved_catalog_result(
    count: usize,
    pages: u32,
    unavailable: usize,
    (unresolved, unreadable): (usize, usize),
) -> Value {
    json!({
        "recordCount": count,
        "failedItems": unavailable + unresolved + unreadable,
        "pages": pages,
        "complete": false,
        "reason": "unresolved_contact_results",
        "catalogComplete": false,
        "unavailableCount": unavailable,
        "unreadableCount": unreadable,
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
