//! Copy receipts describe official files separately from native recovery state.
use super::*;
use sha2::{Digest, Sha256};
use std::path::Path;

/// The account stores, relative to an account's folder, that a saved sync
/// position may rewrite.
const POSITION_STORES: [&str; 2] = ["config/login_configv2", "config/rs_config"];

/// Refuse a profile copy in which a rewrite of a position store is unfinished.
/// `--allow-incomplete` doesn't cover this: it leaves out updates, not half of
/// one. `wx store recover-projection` finishes the rewrite.
pub fn require_finished_rewrites(profile: &Path) -> Result<()> {
    let mut accounts = vec![profile.to_owned()];
    if let Ok(entries) = std::fs::read_dir(profile.join("xwechat_files")) {
        for entry in entries {
            accounts.push(entry?.path());
        }
    }
    for path in accounts
        .iter()
        .flat_map(|account| POSITION_STORES.map(|store| account.join(store)))
    {
        let metadata = path.with_extension("crc");
        if !path.is_file() || !metadata.is_file() {
            continue;
        }
        let data = read_bounded(&path, 4 * 1024 * 1024 + 4)?;
        if wechat_profile::mmkv_rewrite_unfinished(&data, &read_bounded(&metadata, 4096)?) {
            return Err(failure(
                9,
                "profile_projection_pending",
                "a sync position is only partly saved in the official profile; run `wx store recover-projection` for this account, then export again",
            ));
        }
    }
    Ok(())
}

/// The start of a file, up to one byte past what a store may have.
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut out)?;
    Ok(out)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionState {
    pub pending_projection_batches: usize,
    pub pending_read_projections: usize,
    pub pending_recall_projections: usize,
    pub pending_message_recalls: usize,
    pub pending_cursor_projection: bool,
    pub pending_saved_login_projection: bool,
    pub pending_metadata_projections: bool,
    pub pending_text_projections: bool,
    pub pending_media_projections: bool,
    pub incomplete_media_writeback: bool,
    pub sync_checkpoint_projected: bool,
    pub sync_checkpoint_evidence: &'static str,
}
impl ProjectionState {
    pub fn read(store: &wechat_store::Store, account: &str) -> Result<Self> {
        let received = store.runtime(account, "received-cursor")?;
        let generation = received
            .as_ref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        let same_generation = store
            .runtime(account, "projected-received-generation")?
            .as_deref()
            == generation.as_deref().map(str::as_bytes);
        let projected = store
            .runtime(account, "projected-cursor")?
            .is_some_and(|bytes| !bytes.is_empty());
        let hash = store
            .runtime(account, "projected-cursor-hash")?
            .is_some_and(|bytes| bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit));
        let recorded = received.is_some() && same_generation && projected && hash;
        let pending_projection_batches = store.pending_sync_count(account)?;
        let pending_recall_projections = store.pending_recall_projections(account)?;
        let pending_message_recalls = store.pending_message_recalls(account)?;
        // An older received cursor without a publication receipt cannot prove
        // that its ordinary files and official cursor reached the same barrier.
        let pending_cursor_projection =
            store.pending_cursor_projection(account)? || (received.is_some() && !recorded);
        let sync_checkpoint_projected = recorded
            && !pending_cursor_projection
            && pending_projection_batches == 0
            && pending_recall_projections == 0
            && pending_message_recalls == 0;
        let accepted_state = store.runtime(account, "saved-login-accepted-state-generation")?;
        let projected_state = store.runtime(account, "saved-login-projected-state-generation")?;
        let actual_state = store.runtime(account, "account-state")?;
        let actual_generation = actual_state
            .as_ref()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        let pending_saved_login_projection = store
            .runtime(account, "saved-login-projection-needed")?
            .is_some()
            || store.runtime(account, "saved-login-publication")?.is_some()
            || accepted_state.as_ref().is_some_and(|accepted| {
                projected_state.as_ref() != Some(accepted)
                    || actual_generation.as_deref().map(str::as_bytes) != Some(accepted.as_slice())
            });
        Ok(Self {
            pending_projection_batches,
            pending_read_projections: store.pending_reads(account)?,
            pending_recall_projections,
            pending_message_recalls,
            pending_cursor_projection,
            pending_saved_login_projection,
            pending_metadata_projections: !store.pending_metadata(account)?.is_empty(),
            pending_text_projections: !store.pending_text_projections(account)?.is_empty(),
            pending_media_projections: !store.pending_media_projections(account)?.is_empty(),
            incomplete_media_writeback: store.incomplete_media_writeback(account)?,
            sync_checkpoint_projected,
            sync_checkpoint_evidence: if sync_checkpoint_projected {
                "durable_projection_receipt"
            } else if pending_cursor_projection
                || pending_projection_batches != 0
                || pending_recall_projections != 0
                || pending_message_recalls != 0
            {
                "pending"
            } else {
                "unverified"
            },
        })
    }
    pub fn pending(&self) -> bool {
        self.pending_projection_batches != 0
            || self.pending_read_projections != 0
            || self.pending_recall_projections != 0
            || self.pending_message_recalls != 0
            || self.pending_cursor_projection
            || self.pending_saved_login_projection
            || self.pending_metadata_projections
            || self.pending_text_projections
            || self.pending_media_projections
            || self.incomplete_media_writeback
    }
    pub fn require_copy_permission(&self, allow_incomplete: bool) -> Result<()> {
        if self.pending() && !allow_incomplete {
            return Err(failure(
                9,
                "profile_projection_pending",
                "official profile updates remain pending; --allow-incomplete copies only current official files",
            ));
        }
        Ok(())
    }
    pub fn receipt(&self, entries: usize) -> Result<Value> {
        let mut value = serde_json::to_value(self)?;
        let object = value.as_object_mut().context("invalid export receipt")?;
        object.insert("state".into(), json!("copied"));
        object.insert("entries".into(), json!(entries));
        object.insert("incompleteCopy".into(), json!(self.pending()));
        object.insert("daemonSidecarIncluded".into(), json!(false));
        object.insert("daemonActiveCredentialsIncluded".into(), json!(false));
        object.insert("officialLoginMaterialMayBeIncluded".into(), json!(true));
        object.insert("officialTakeover".into(), json!("unverified"));
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Metadata naming `current` and, as last confirmed, `confirmed`.
    fn metadata(current: &[u8], confirmed: &[u8]) -> Vec<u8> {
        let crc = |bytes: &[u8]| {
            let mut crc = u32::MAX;
            for byte in bytes {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
                }
            }
            (!crc).to_le_bytes()
        };
        let mut out = vec![0; 4096];
        out[..4].copy_from_slice(&crc(current));
        out[4] = 4;
        out[28..32].copy_from_slice(&(current.len() as u32).to_le_bytes());
        out[32..36].copy_from_slice(&(confirmed.len() as u32).to_le_bytes());
        out[36..40].copy_from_slice(&crc(confirmed));
        out
    }

    #[test]
    fn an_unfinished_rewrite_of_either_store_refuses_the_copy() {
        let directory = tempfile::tempdir().unwrap();
        for account in ["", "xwechat_files/synthetic_account"] {
            let profile = directory.path().join(format!("root-{}", account.len()));
            for store in POSITION_STORES {
                let path = profile.join(account).join(store);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let write = |data: &[u8], metadata: &[u8]| {
                    let mut file = vec![0; 4096];
                    file[4..4 + data.len()].copy_from_slice(data);
                    std::fs::write(&path, file).unwrap();
                    std::fs::write(path.with_extension("crc"), metadata).unwrap();
                };
                write(b"old records", &metadata(b"old records", b"new"));
                require_finished_rewrites(&profile).unwrap();
                // The data file was replaced, the final metadata was not.
                write(b"new", &metadata(b"old records", b"new"));
                let error = require_finished_rewrites(&profile).unwrap_err();
                assert!(error.to_string().contains("only partly saved"), "{error}");
                write(b"new", &metadata(b"new", b"new"));
                require_finished_rewrites(&profile).unwrap();
            }
        }
    }
}
