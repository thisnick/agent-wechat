//! Shrinking sealed plans in place.
//!
//! The store cannot open sealed plans, so the core rewrites two kinds that
//! hold bytes the account already keeps elsewhere:
//!
//! | Plan | Kept whole while | Then keeps |
//! | --- | --- | --- |
//! | Voice asset plan | the official profile does not return the note's encoded audio | server ID and length; a download reads the profile's copy first |
//! | Finished sticker acquisition, among the newest of its pack | unfinished, or awaiting a profile write; for a day | pack, item IDs, captions and archive locator |
//! | Blocked message batch outside the newest 256 | never fully: unapplied commands and contact records stay | every command, in place; an applied one other than a contact record keeps its ID with an empty payload |
//!
//! A blocked batch is retried command by command, skipping each one with a
//! `projected:{batch}:{index}` receipt, so an applied command's bytes are never
//! read again. Contact records (command 2) stay whole: resuming a held group
//! refresh re-reads its source record by index. Recall evidence and the voice
//! fallback read only the newest 256 message batches, which stay whole.
//! Each rewrite is one compare-and-swap row update, so a crash leaves the
//! old plan or the new one. A rewrite reads only the sealed plan and the
//! official profile; it never sends a request or starts a transfer. Running it
//! again finds nothing more to do.
use super::*;
use wechat_error::codes;
use wechat_store::Store;

/// Sealed voice plans smaller than this hold no audio.
const VOICE_PLAN_MIN: usize = 1024;
/// Plans examined per guarded step.
pub(super) const PLAN_STEP: usize = 20;
/// Upper bound on steps in one pass; the next pass continues.
pub(super) const PLAN_STEPS: usize = 10_000;

/// Byte fields of sealed job plans and wire receipts. New records write base64
/// text. Records written by earlier versions hold JSON number arrays, about
/// 3.6 times the size of the bytes, and still read.
pub(crate) mod plan_bytes {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

    struct Text<'a>(&'a [u8]);
    impl Serialize for Text<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(&STANDARD.encode(self.0))
        }
    }
    struct Bytes(Vec<u8>);
    impl<'de> Deserialize<'de> for Bytes {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Visit;
            impl<'de> de::Visitor<'de> for Visit {
                type Value = Bytes;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("base64 text or an array of bytes")
                }
                fn visit_str<E: de::Error>(self, value: &str) -> Result<Bytes, E> {
                    STANDARD.decode(value).map(Bytes).map_err(E::custom)
                }
                fn visit_bytes<E: de::Error>(self, value: &[u8]) -> Result<Bytes, E> {
                    Ok(Bytes(value.to_vec()))
                }
                fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Bytes, A::Error> {
                    let mut bytes = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1 << 20));
                    while let Some(byte) = seq.next_element::<u8>()? {
                        bytes.push(byte);
                    }
                    Ok(Bytes(bytes))
                }
            }
            deserializer.deserialize_any(Visit)
        }
    }
    /// `Vec<u8>`.
    pub(crate) mod bytes {
        use super::*;
        pub(crate) fn serialize<S: Serializer>(
            value: &[u8],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            Text(value).serialize(serializer)
        }
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<u8>, D::Error> {
            Ok(Bytes::deserialize(deserializer)?.0)
        }
    }
    /// `Option<Vec<u8>>`.
    pub(crate) mod option {
        use super::*;
        pub(crate) fn serialize<S: Serializer>(
            value: &Option<Vec<u8>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(bytes) => serializer.serialize_some(&Text(bytes)),
                None => serializer.serialize_none(),
            }
        }
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Vec<u8>>, D::Error> {
            Ok(Option::<Bytes>::deserialize(deserializer)?.map(|bytes| bytes.0))
        }
    }
    /// `Vec<Vec<u8>>`.
    pub(crate) mod list {
        use super::*;
        pub(crate) fn serialize<S: Serializer>(
            value: &[Vec<u8>],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(value.iter().map(|bytes| Text(bytes)))
        }
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<Vec<u8>>, D::Error> {
            Ok(Vec::<Bytes>::deserialize(deserializer)?
                .into_iter()
                .map(|bytes| bytes.0)
                .collect())
        }
    }
}

/// The encoded audio the official profile holds for a voice message, if any.
pub(super) fn profile_voice(
    reader: &wechat_profile::ProfileReader,
    message: &wechat_profile::Message,
) -> Option<Vec<u8>> {
    let chat = message.peer.as_deref()?;
    let server = message.server_message_id.as_deref()?;
    let shards = reader
        .schemas()
        .iter()
        .filter(|schema| schema.database.rsplit('/').next() == Some("media_0.db"))
        .collect::<Vec<_>>();
    if shards.len() != 1 {
        return None;
    }
    reader
        .cached_voice(
            &shards[0].database,
            chat,
            &message.id.local_id,
            Some(server),
        )
        .ok()
        .map(|cached| cached.bytes)
}

/// Plans rewritten smaller in one pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanCompaction {
    /// Voice asset plans that dropped audio the profile holds.
    pub(super) voice: usize,
    /// Finished sticker acquisitions reduced to what reuse reads.
    pub(super) sticker_acquisitions: usize,
    /// Old blocked sync batches reduced to their unapplied commands.
    pub(super) blocked_batches: usize,
}
/// One bounded step: plans rewritten and where the next step starts.
#[derive(Debug, Default)]
pub(crate) struct PlanStep {
    pub(crate) rewritten: usize,
    /// The last ID examined, or `None` when nothing is left.
    pub(crate) next: Option<String>,
}
fn step(rewritten: usize, examined: &[String], limit: usize) -> PlanStep {
    PlanStep {
        rewritten,
        next: (examined.len() >= limit)
            .then(|| examined.last().cloned())
            .flatten(),
    }
}

impl Core {
    /// The encoded audio the official profile holds for an asset's message.
    pub(super) fn profile_voice_for(&self, account: &str, asset: &MediaAsset) -> Option<Vec<u8>> {
        let source = source_message_id(asset.message_id.as_deref()?).ok()?;
        let reader = self.profile_reader_owned(account).ok()?;
        let own = self.profile_username(account).ok()?;
        let message = reader.message(&source, own.as_deref()).ok()?;
        profile_voice(&reader, &message)
    }
    /// Rewrite up to `limit` voice asset plans after `after` without encoded
    /// audio that the official profile returns unchanged for the same message,
    /// or that a download would ignore because its length does not match.
    /// Anything else is kept.
    pub(super) fn compact_voice_plans(
        &self,
        account: &str,
        after: &str,
        limit: usize,
    ) -> Result<PlanStep> {
        let rows = self
            .store
            .voice_plans_after(account, after, VOICE_PLAN_MIN, limit)?;
        let examined = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        let Ok(reader) = self.profile_reader_owned(account) else {
            return Ok(PlanStep::default());
        };
        let own = self.profile_username(account)?;
        let mut rewritten = 0;
        for row in &rows {
            if let Ok(Some(sealed)) =
                self.voice_plan_without_audio(account, row, &reader, own.as_deref())
            {
                if self
                    .store
                    .replace_media_asset_plan(account, &row.id, &row.plan, &sealed)?
                {
                    rewritten += 1;
                }
            }
        }
        Ok(step(rewritten, &examined, limit))
    }
    fn voice_plan_without_audio(
        &self,
        account: &str,
        row: &MediaAssetRecord,
        reader: &wechat_profile::ProfileReader,
        own: Option<&str>,
    ) -> Result<Option<Vec<u8>>> {
        let mut authorized = self.asset_plan(account, row)?;
        let DownloadPlan::Voice {
            length,
            inline,
            voice_format,
            ..
        } = &mut authorized.plan
        else {
            return Ok(None);
        };
        let Some(audio) = inline.as_deref() else {
            return Ok(None);
        };
        if voice::is_usable_inline_voice(audio, *length, *voice_format) {
            // The asset must still name the message it was captured from.
            self.authorize_media_record(account, row)?;
            let source = source_message_id(
                row.message_id
                    .as_deref()
                    .context(codes::MEDIA_MESSAGE_MISSING)?,
            )?;
            let message = reader.message(&source, own)?;
            let stored = profile_voice(reader, &message);
            let normalized = voice::normalize_encoded_voice(audio.to_vec(), *voice_format);
            if stored.as_deref() != Some(audio) && stored.as_deref() != Some(normalized.as_slice())
            {
                return Ok(None);
            }
        }
        *inline = None;
        Ok(Some(self.vault.seal(
            account,
            &format!("plan:{}", row.id),
            &serde_json::to_vec(&authorized)?,
        )?))
    }
    /// Reduce up to `limit` finished acquisitions after `after`, among the
    /// newest of their pack, to what a later pack add reads.
    pub(super) fn compact_sticker_plans(
        &self,
        account: &str,
        after: &str,
        limit: usize,
    ) -> Result<PlanStep> {
        compact_sticker_plans_with(
            &self.store,
            &self.vault,
            account,
            chrono::Utc::now().timestamp(),
            after,
            limit,
        )
    }
    /// Keep only the unapplied commands, and every contact record, of up to
    /// `limit` blocked message batches after `after` that are outside the
    /// newest 256. Indices and command IDs never change.
    pub(crate) fn slim_blocked_batches(
        &self,
        account: &str,
        after: &str,
        limit: usize,
    ) -> Result<PlanStep> {
        slim_blocked_batches_with(&self.store, &self.vault, account, after, limit)
    }
    /// Prune up to `limit` aged message attachment rows whose safety requires
    /// opening their sealed plan.
    pub(super) fn prune_recreatable_assets(
        &self,
        account: &str,
        now: i64,
        after: &str,
        limit: usize,
    ) -> Result<PlanStep> {
        prune_recreatable_assets_with(&self.store, &self.vault, account, now, after, limit)
    }

    /// Run [`Self::prune_recreatable_assets`] across all aged candidates for
    /// one account, returning how many rows were removed.
    pub(super) fn run_recreatable_plan_pruning(&self, account: &str, now: i64) -> Result<usize> {
        run_recreatable_plan_pruning_with(&self.store, &self.vault, account, now)
    }

    /// [`Self::run_recreatable_plan_pruning`] one small step at a time under
    /// the account's mutation guard.
    pub(super) async fn guarded_recreatable_plan_pruning(
        self: &Arc<Self>,
        account: &str,
        now: i64,
    ) {
        let mut after = String::new();
        for _ in 0..PLAN_STEPS {
            let from = after.clone();
            let Some(step) = self
                .guarded_storage_step(account, move |core, id| {
                    core.prune_recreatable_assets(id, now, &from, PLAN_STEP)
                })
                .await
            else {
                break;
            };
            let Some(next) = step.next else { break };
            if self.stopping.load(Ordering::Acquire) {
                return;
            }
            after = next;
            tokio::task::yield_now().await;
        }
    }

    /// Run every rewrite for one account until none has work left.
    pub(super) fn run_plan_compaction(&self, account: &str) -> Result<PlanCompaction> {
        let mut total = PlanCompaction::default();
        let mut after = String::new();
        for _ in 0..PLAN_STEPS {
            let step = self.compact_voice_plans(account, &after, PLAN_STEP)?;
            total.voice += step.rewritten;
            let Some(next) = step.next else { break };
            after = next;
        }
        after.clear();
        for _ in 0..PLAN_STEPS {
            let step = self.compact_sticker_plans(account, &after, PLAN_STEP)?;
            total.sticker_acquisitions += step.rewritten;
            let Some(next) = step.next else { break };
            after = next;
        }
        after.clear();
        for _ in 0..PLAN_STEPS {
            let step = self.slim_blocked_batches(account, &after, PLAN_STEP)?;
            total.blocked_batches += step.rewritten;
            let Some(next) = step.next else { break };
            after = next;
        }
        Ok(total)
    }
    /// [`Self::run_plan_compaction`] one small step at a time under the
    /// account's mutation guard, so other work for the account interleaves.
    pub(super) async fn guarded_plan_compaction(self: &Arc<Self>, account: &str) {
        for family in 0..3 {
            let mut after = String::new();
            for _ in 0..PLAN_STEPS {
                let from = after.clone();
                let Some(step) = self
                    .guarded_storage_step(account, move |core, id| match family {
                        0 => core.compact_voice_plans(id, &from, PLAN_STEP),
                        1 => core.compact_sticker_plans(id, &from, PLAN_STEP),
                        _ => core.slim_blocked_batches(id, &from, PLAN_STEP),
                    })
                    .await
                else {
                    break;
                };
                let Some(next) = step.next else { break };
                if self.stopping.load(Ordering::Acquire) {
                    return;
                }
                after = next;
                tokio::task::yield_now().await;
            }
        }
    }
}

/// Sidecar-only sticker acquisition compaction shared between live daemon
/// maintenance and offline `wx daemon doctor --fix`.
pub(super) fn compact_sticker_plans_with(
    store: &Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
    now: i64,
    after: &str,
    limit: usize,
) -> Result<PlanStep> {
    let rows = store.reusable_sticker_acquisitions_after(account, now, after, limit)?;
    let examined = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    let mut rewritten = 0;
    for row in &rows {
        if sticker_pack_download::compact_acquisition_with(store, vault, account, row)
            .unwrap_or(false)
        {
            rewritten += 1;
        }
    }
    Ok(step(rewritten, &examined, limit))
}

/// Sidecar-only blocked batch slimming shared between live daemon maintenance
/// and offline `wx daemon doctor --fix`.
pub(super) fn slim_blocked_batches_with(
    store: &Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
    after: &str,
    limit: usize,
) -> Result<PlanStep> {
    let rows = store.old_blocked_batches_after(account, after, limit)?;
    let examined = rows.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    let mut rewritten = 0;
    for (id, sealed) in &rows {
        if slim_blocked_batch_with(store, vault, account, id, sealed).unwrap_or(false) {
            rewritten += 1;
        }
    }
    Ok(step(rewritten, &examined, limit))
}

fn slim_blocked_batch_with(
    store: &Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
    id: &str,
    sealed: &[u8],
) -> Result<bool> {
    let purpose = format!("apply:{id}");
    // Read the journal entry with its WeCom (CGI 810) marker, so the
    // rewrite keeps it and a retry still applies WeCom commands.
    let mut journal: crate::runtime::openim_sync::JournalBatch =
        serde_json::from_slice(&vault.open_record(account, &purpose, sealed)?)?;
    let batch = &mut journal.batch;
    let mut changed = false;
    for start in (0..batch.commands.len()).step_by(500) {
        let end = batch.commands.len().min(start + 500);
        let receipts = (start..end)
            .map(|index| format!("projected:{id}:{index}"))
            .collect::<Vec<_>>();
        let applied = store.runtime_keys(account, &receipts)?;
        for (index, command) in batch.commands[start..end].iter_mut().enumerate() {
            if command.id != 2 && !command.payload.is_empty() && applied.contains(&receipts[index])
            {
                command.payload.clear();
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(false);
    }
    let resealed = vault.seal(account, &purpose, &serde_json::to_vec(&journal)?)?;
    store.replace_blocked_batch_payload(account, id, sealed, &resealed)
}

/// Sidecar-only recreatable media-asset pruning shared between live daemon
/// maintenance and offline `wx daemon doctor --fix`.
/// - profile-backed `file`/`video` rows whose XML carries `expected_md5 == profile_key`
///   (leaving MD5-less sent/WeCom video thumbnails intact);
/// - byte-less `voice` rows whose plan holds `inline: None` (never dropping
///   even a short inline voice clip that isn't yet in `media_0.db`).
pub(super) fn prune_recreatable_assets_with(
    store: &Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
    now: i64,
    after: &str,
    limit: usize,
) -> Result<PlanStep> {
    let rows = store.recreatable_plan_candidates_after(account, now, after, limit)?;
    let examined = rows
        .iter()
        .map(|row| row.record.id.clone())
        .collect::<Vec<_>>();
    let mut pruned = 0;
    for row in &rows {
        let Ok(authorized) = identity::open_asset_plan(vault, account, &row.record) else {
            continue;
        };
        let can_prune = match (row.record.kind.as_str(), row.profile_key.as_deref()) {
            ("voice", None) => {
                matches!(authorized.plan, DownloadPlan::Voice { inline: None, .. })
            }
            ("file" | "video", Some(profile_key)) => {
                let expected_md5 = match &authorized.plan {
                    DownloadPlan::Cdn { descriptor } => descriptor.expected_md5.as_deref(),
                    DownloadPlan::TpHttp { descriptor } => descriptor.expected_md5.as_deref(),
                    _ => None,
                };
                expected_md5 == Some(profile_key)
            }
            _ => false,
        };
        if can_prune
            && store.delete_recreatable_media_asset(
                account,
                &row.record.id,
                &row.updated_at,
                &row.record.plan,
            )?
        {
            pruned += 1;
        }
    }
    Ok(step(pruned, &examined, limit))
}

/// Run [`prune_recreatable_assets_with`] across all aged candidates for one
/// account, returning how many rows were removed.
pub(super) fn run_recreatable_plan_pruning_with(
    store: &Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
    now: i64,
) -> Result<usize> {
    let mut removed = 0;
    let mut after = String::new();
    for _ in 0..PLAN_STEPS {
        let step = prune_recreatable_assets_with(store, vault, account, now, &after, PLAN_STEP)?;
        removed += step.rewritten;
        let Some(next) = step.next else { break };
        after = next;
    }
    Ok(removed)
}
