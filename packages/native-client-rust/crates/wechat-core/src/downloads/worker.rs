//! Ephemeral in-memory download registry, background media retrieval with fallback, and streaming content opener.
use super::{
    plan::{
        asset_byte_estimate, download_variant_to_media, extension_for_mime,
        is_terminal_unavailable_state, plan_to_preview, render_manifest_json, render_messages_txt,
        sanitize_filename, should_use_wxgf_preview, summarize_items, AssetCandidate, DownloadPlan,
    },
    types::*,
    zip_stream::{compute_stream_crc32, dos_datetime, ZipArchiveStream, ZipEntryData, ZipEntrySpec},
};
use crate::{Core, MediaAsset, MediaTransferRequest, MediaVariant};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const MAX_BUNDLES_PER_ACCOUNT: usize = 32;
const BUNDLE_IDLE_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_CONCURRENT_TRANSFERS: usize = 3;
const POLL_INTERVAL: Duration = Duration::from_millis(120);

/// Ephemeral in-memory registry of active and recently prepared message downloads.
#[derive(Default)]
pub(crate) struct DownloadRegistry {
    bundles: BTreeMap<(String, String), BundleRecord>,
}

pub(crate) struct BundleRecord {
    pub public: MessageDownload,
    pub plan: DownloadPlan,
    pub logout_epoch: Option<Vec<u8>>,
    pub cancel: Arc<AtomicBool>,
    pub started_jobs: Vec<String>,
    pub last_touched: Instant,
    pub finalized: Option<FinalizedBundle>,
}

#[derive(Clone)]
pub(crate) struct FinalizedBundle {
    pub packaging: DownloadPackaging,
    pub filename: String,
    pub content_type: String,
    pub content_bytes: u64,
    pub entries: Vec<FinalizedEntry>,
}

#[derive(Clone)]
pub(crate) enum FinalizedEntry {
    Memory {
        name: String,
        mtime: (u16, u16),
        bytes: Vec<u8>,
    },
    Asset {
        name: String,
        mtime: (u16, u16),
        asset_id: String,
        use_preview: bool,
        byte_length: u64,
        crc32: u32,
    },
}

pub(crate) struct RuntimeItem {
    candidate_idx: usize,
    item: MessageDownloadItem,
    active_job: Option<String>,
    use_preview: bool,
    verified_sha256: Option<String>,
    verified_crc32: Option<u32>,
    verified_mime: Option<String>,
    settled: bool,
}

impl DownloadRegistry {
    pub(crate) fn sweep(&mut self, account: &str, now: Instant) {
        self.bundles.retain(|(acc, _), rec| {
            if acc != account {
                return true;
            }
            rec.public.state == DownloadBundleState::Preparing
                || now.saturating_duration_since(rec.last_touched) < BUNDLE_IDLE_TTL
        });
        while self.account_count(account) >= MAX_BUNDLES_PER_ACCOUNT {
            let victim = self
                .bundles
                .iter()
                .filter(|((acc, _), _)| acc == account)
                .min_by_key(|(_, rec)| {
                    (
                        rec.public.state == DownloadBundleState::Preparing,
                        rec.last_touched,
                    )
                })
                .map(|(k, _)| k.clone());
            let Some(key) = victim else { break };
            if let Some(removed) = self.bundles.remove(&key) {
                removed.cancel.store(true, Ordering::Release);
            }
        }
    }

    fn account_count(&self, account: &str) -> usize {
        self.bundles
            .keys()
            .filter(|(acc, _)| acc == account)
            .count()
    }

    pub(crate) fn insert(&mut self, account: &str, id: String, record: BundleRecord) {
        self.sweep(account, Instant::now());
        self.bundles.insert((account.to_owned(), id), record);
    }

    pub(crate) fn get_mut(&mut self, account: &str, id: &str) -> Option<&mut BundleRecord> {
        self.sweep(account, Instant::now());
        let rec = self
            .bundles
            .get_mut(&(account.to_owned(), id.to_owned()))?;
        rec.last_touched = Instant::now();
        Some(rec)
    }

    pub(crate) fn remove(&mut self, account: &str, id: &str) -> Option<BundleRecord> {
        self.bundles.remove(&(account.to_owned(), id.to_owned()))
    }

    pub(crate) fn clear_account(&mut self, account: &str) {
        let keys: Vec<_> = self
            .bundles
            .keys()
            .filter(|(acc, _)| acc == account)
            .cloned()
            .collect();
        for key in keys {
            if let Some(rec) = self.bundles.remove(&key) {
                rec.cancel.store(true, Ordering::Release);
            }
        }
    }
}

pub(crate) fn current_logout_epoch(
    core: &Core,
    account: &str,
) -> std::result::Result<Option<Vec<u8>>, DownloadError> {
    core.store
        .runtime(account, "logout-epoch")
        .map_err(|e| DownloadError::Internal(e.to_string()))
}

pub(crate) fn build_initial_bundle(
    account: &str,
    id: &str,
    plan: &DownloadPlan,
) -> (MessageDownload, Vec<RuntimeItem>) {
    let preview = plan_to_preview(plan);
    let now = chrono::Utc::now();
    let expires = now + chrono::Duration::seconds(BUNDLE_IDLE_TTL.as_secs() as i64);
    let mut runtime = Vec::with_capacity(plan.messages.len());
    let mut items = Vec::with_capacity(plan.messages.len());

    for (msg, mut item) in plan.messages.iter().zip(preview.items.into_iter()) {
        let needs_fetch = item.state == DownloadItemState::NeedsFetch;
        if needs_fetch {
            item.state = DownloadItemState::Queued;
        }
        let use_preview = msg.candidates.first().is_some_and(|c| c.use_preview);
        let settled = !needs_fetch;
        items.push(item.clone());
        runtime.push(RuntimeItem {
            candidate_idx: 0,
            item,
            active_job: None,
            use_preview,
            verified_sha256: None,
            verified_crc32: None,
            verified_mime: None,
            settled,
        });
    }

    let summary = summarize_items(&items);
    let (completed_bytes, total_bytes) = aggregate_progress(&items);
    let has_pending = runtime.iter().any(|r| !r.settled);
    let public = MessageDownload {
        id: id.to_owned(),
        account_id: account.to_owned(),
        state: if has_pending {
            DownloadBundleState::Preparing
        } else if summary.included_items > 0 {
            DownloadBundleState::Ready
        } else {
            DownloadBundleState::Failed
        },
        packaging: plan.packaging,
        quality: plan.quality,
        suggested_filename: plan.suggested_filename.clone(),
        content_bytes: None,
        content_type: None,
        completed_bytes,
        total_bytes,
        summary,
        items,
        reason: if !has_pending && preview.summary.included_items == 0 {
            Some("no_downloadable_items".into())
        } else {
            None
        },
        created_at: now.to_rfc3339(),
        updated_at: now.to_rfc3339(),
        expires_at: expires.to_rfc3339(),
    };
    (public, runtime)
}

pub(crate) fn aggregate_progress(items: &[MessageDownloadItem]) -> (u64, Option<u64>) {
    let mut completed = 0u64;
    let mut total = 0u64;
    let mut all_known = true;
    for item in items {
        if matches!(
            item.state,
            DownloadItemState::Skipped | DownloadItemState::Failed | DownloadItemState::Cancelled
        ) {
            continue;
        }
        completed = completed.saturating_add(item.completed_bytes);
        match item.actual_bytes.or(item.estimated_bytes) {
            Some(b) => total = total.saturating_add(b),
            None => all_known = false,
        }
    }
    (completed, all_known.then_some(total))
}

/// Synchronously finalizes a bundle when no network transfers are required.
pub(crate) fn finalize_ready_bundle(
    core: &Core,
    account: &str,
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
    public: &mut MessageDownload,
) -> std::result::Result<Option<FinalizedBundle>, DownloadError> {
    let exported_at = chrono::Utc::now().to_rfc3339();
    for (idx, rt) in runtime.iter_mut().enumerate() {
        let msg = &plan.messages[idx];
        if msg.kind == DownloadItemKind::Text
            || !matches!(
                rt.item.state,
                DownloadItemState::Ready | DownloadItemState::FallbackReady
            )
        {
            continue;
        }
        let Some(asset_id) = rt.item.asset_id.clone() else {
            mark_item_failed(rt, "media_asset_not_found");
            continue;
        };
        if let Err(reason) = verify_ready_asset(core, account, &asset_id, rt) {
            mark_item_failed(rt, &reason);
        }
    }
    refresh_media_archive_paths(plan, runtime);
    let finalized = assemble_finalized_bundle(plan, runtime, &exported_at)?;
    let items: Vec<MessageDownloadItem> = runtime.iter().map(|r| r.item.clone()).collect();
    let summary = summarize_items(&items);
    let (completed_bytes, total_bytes) = aggregate_progress(&items);
    public.items = items;
    public.summary = summary;
    public.completed_bytes = completed_bytes;
    public.total_bytes = total_bytes;
    public.updated_at = exported_at;
    match finalized {
        Some(bundle) => {
            public.state = DownloadBundleState::Ready;
            public.suggested_filename = bundle.filename.clone();
            public.content_bytes = Some(bundle.content_bytes);
            public.content_type = Some(bundle.content_type.clone());
            public.reason = None;
            Ok(Some(bundle))
        }
        None => {
            public.state = DownloadBundleState::Failed;
            public.content_bytes = None;
            public.content_type = None;
            public.reason = Some("no_downloadable_items".into());
            Ok(None)
        }
    }
}

fn verify_ready_asset(
    core: &Core,
    account: &str,
    asset_id: &str,
    rt: &mut RuntimeItem,
) -> std::result::Result<(), String> {
    if let Ok(latest) = core.media_asset(account, asset_id) {
        if should_use_wxgf_preview(&latest) {
            rt.use_preview = true;
        }
    }
    if rt.use_preview {
        let content = core
            .media_preview_content(account, asset_id)
            .map_err(|_| "media_preview_unavailable".to_owned())?;
        let len = content.bytes.len() as u64;
        rt.verified_crc32 = Some(crc32fast::hash(&content.bytes));
        rt.verified_sha256 = Some(content.sha256);
        rt.verified_mime = Some(content.content_type);
        rt.item.actual_bytes = Some(len);
        rt.item.estimated_bytes = Some(len);
        rt.item.size_known = true;
        rt.item.completed_bytes = len;
        return Ok(());
    }
    let stream = core
        .media_content_stream(account, asset_id, |_, _| None)
        .map_err(|_| "media_not_available".to_owned())?;
    let crc = compute_stream_crc32(stream.body, stream.byte_length)
        .map_err(|_| "media_integrity_failed".to_owned())?;
    rt.verified_crc32 = Some(crc);
    rt.verified_sha256 = Some(stream.sha256);
    rt.verified_mime = Some(stream.content_type);
    rt.item.actual_bytes = Some(stream.byte_length);
    rt.item.estimated_bytes = Some(stream.byte_length);
    rt.item.size_known = true;
    rt.item.completed_bytes = stream.byte_length;
    Ok(())
}

fn mark_item_failed(rt: &mut RuntimeItem, reason: &str) {
    rt.item.state = DownloadItemState::Failed;
    rt.item.archive_path = None;
    rt.item.reason = Some(reason.to_owned());
    rt.settled = true;
}

fn refresh_media_archive_paths(plan: &DownloadPlan, runtime: &mut [RuntimeItem]) {
    let mut used = BTreeSet::new();
    used.insert("messages.txt".to_ascii_lowercase());
    used.insert("manifest.json".to_ascii_lowercase());
    let pad = if plan.messages.len() >= 100 { 3 } else { 2 };
    let mut seq = 0usize;
    for (msg, rt) in plan.messages.iter().zip(runtime.iter_mut()) {
        if msg.kind == DownloadItemKind::Text {
            continue;
        }
        if !matches!(
            rt.item.state,
            DownloadItemState::Ready | DownloadItemState::FallbackReady
        ) {
            rt.item.archive_path = None;
            continue;
        }
        seq += 1;
        let cand = msg.candidates.get(rt.candidate_idx);
        let raw_name = cand.and_then(|c| {
            if rt.use_preview {
                c.asset.preview.as_ref().map(|p| p.filename.as_str())
            } else {
                c.asset.filename.as_deref()
            }
        });
        let mime = rt.verified_mime.as_deref().or_else(|| {
            cand.and_then(|c| {
                if rt.use_preview {
                    c.asset.preview.as_ref().map(|p| p.content_type.as_str())
                } else {
                    c.asset.content_type.as_deref()
                }
            })
        });
        let default_ext = extension_for_mime(mime, msg.kind);
        let base = sanitize_filename(raw_name.unwrap_or("attachment"), default_ext);
        let adjusted = ensure_matching_extension(&base, msg.kind, mime);
        if plan.packaging == DownloadPackaging::SingleFile {
            rt.item.archive_path = Some(adjusted);
        } else {
            let mut candidate = format!("{seq:0pad$}_{adjusted}");
            if !used.insert(candidate.to_ascii_lowercase()) {
                candidate = format!("{seq:0pad$}_{}_{adjusted}", rt.candidate_idx + 1);
                used.insert(candidate.to_ascii_lowercase());
            }
            rt.item.archive_path = Some(candidate);
        }
    }
}

fn ensure_matching_extension(name: &str, kind: DownloadItemKind, mime: Option<&str>) -> String {
    if kind == DownloadItemKind::File {
        return name.to_owned();
    }
    let Some(mime) = mime else {
        return name.to_owned();
    };
    let expected = extension_for_mime(Some(mime), kind);
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return format!("{name}.{expected}");
    };
    let ext_lower = ext.to_ascii_lowercase();
    let matches = match expected {
        "jpg" => matches!(ext_lower.as_str(), "jpg" | "jpeg"),
        other => ext_lower == other,
    };
    if matches {
        name.to_owned()
    } else {
        format!("{stem}.{expected}")
    }
}

fn assemble_finalized_bundle(
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
    exported_at: &str,
) -> std::result::Result<Option<FinalizedBundle>, DownloadError> {
    let included = runtime
        .iter()
        .filter(|r| {
            matches!(
                r.item.state,
                DownloadItemState::Ready | DownloadItemState::FallbackReady
            )
        })
        .count();
    if included == 0 {
        return Ok(None);
    }
    if plan.packaging == DownloadPackaging::SingleFile {
        return assemble_single_file(plan, runtime, exported_at).map(Some);
    }
    assemble_zip_bundle(plan, runtime, exported_at).map(Some)
}

fn assemble_single_file(
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
    exported_at: &str,
) -> std::result::Result<FinalizedBundle, DownloadError> {
    let msg = &plan.messages[0];
    let rt = &mut runtime[0];
    if msg.kind == DownloadItemKind::Text {
        let items = vec![rt.item.clone()];
        let bytes = render_messages_txt(plan, &items, exported_at);
        let len = bytes.len() as u64;
        rt.item.actual_bytes = Some(len);
        rt.item.estimated_bytes = Some(len);
        rt.item.completed_bytes = len;
        let filename = rt
            .item
            .archive_path
            .clone()
            .unwrap_or_else(|| "message.txt".into());
        return Ok(FinalizedBundle {
            packaging: DownloadPackaging::SingleFile,
            filename: filename.clone(),
            content_type: "text/plain; charset=utf-8".into(),
            content_bytes: len,
            entries: vec![FinalizedEntry::Memory {
                name: filename,
                mtime: dos_datetime(msg.create_time),
                bytes,
            }],
        });
    }
    let asset_id = rt
        .item
        .asset_id
        .clone()
        .ok_or(DownloadError::IntegrityFailed)?;
    let len = rt.item.actual_bytes.ok_or(DownloadError::IntegrityFailed)?;
    let crc32 = rt.verified_crc32.ok_or(DownloadError::IntegrityFailed)?;
    let filename = rt
        .item
        .archive_path
        .clone()
        .unwrap_or_else(|| "attachment.bin".into());
    let content_type = rt
        .verified_mime
        .clone()
        .unwrap_or_else(|| "application/octet-stream".into());
    Ok(FinalizedBundle {
        packaging: DownloadPackaging::SingleFile,
        filename: filename.clone(),
        content_type,
        content_bytes: len,
        entries: vec![FinalizedEntry::Asset {
            name: filename,
            mtime: dos_datetime(msg.create_time),
            asset_id,
            use_preview: rt.use_preview,
            byte_length: len,
            crc32,
        }],
    })
}

fn assemble_zip_bundle(
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
    exported_at: &str,
) -> std::result::Result<FinalizedBundle, DownloadError> {
    let now_dos = dos_datetime(chrono::Utc::now().timestamp());
    let mut entries = Vec::new();
    let mut items_snapshot: Vec<MessageDownloadItem> =
        runtime.iter().map(|r| r.item.clone()).collect();
    let mut text_sha = None;
    if plan.includes_text_file {
        let txt = render_messages_txt(plan, &items_snapshot, exported_at);
        let len = txt.len() as u64;
        text_sha = Some(format!("{:x}", Sha256::digest(&txt)));
        let mut first_text = true;
        for (rt, snap) in runtime.iter_mut().zip(items_snapshot.iter_mut()) {
            if rt.item.kind == DownloadItemKind::Text {
                let assigned = if first_text {
                    first_text = false;
                    len
                } else {
                    0
                };
                rt.item.actual_bytes = Some(assigned);
                rt.item.estimated_bytes = Some(assigned);
                rt.item.completed_bytes = assigned;
                snap.actual_bytes = Some(assigned);
                snap.estimated_bytes = Some(assigned);
                snap.completed_bytes = assigned;
            }
        }
        entries.push(FinalizedEntry::Memory {
            name: "messages.txt".into(),
            mtime: now_dos,
            bytes: txt,
        });
    }

    for (msg, rt) in plan.messages.iter().zip(runtime.iter()) {
        if msg.kind == DownloadItemKind::Text {
            continue;
        }
        if !matches!(
            rt.item.state,
            DownloadItemState::Ready | DownloadItemState::FallbackReady
        ) {
            continue;
        }
        if let (Some(name), Some(asset_id), Some(byte_length), Some(crc32)) = (
            rt.item.archive_path.clone(),
            rt.item.asset_id.clone(),
            rt.item.actual_bytes,
            rt.verified_crc32,
        ) {
            entries.push(FinalizedEntry::Asset {
                name,
                mtime: dos_datetime(msg.create_time),
                asset_id,
                use_preview: rt.use_preview,
                byte_length,
                crc32,
            });
        }
    }

    let summary = summarize_items(&items_snapshot);
    let shas: Vec<Option<String>> = runtime
        .iter()
        .map(|rt| {
            if rt.item.kind == DownloadItemKind::Text {
                text_sha.clone()
            } else {
                rt.verified_sha256.clone()
            }
        })
        .collect();
    let manifest = render_manifest_json(plan, &summary, &items_snapshot, &shas, exported_at);
    entries.push(FinalizedEntry::Memory {
        name: "manifest.json".into(),
        mtime: now_dos,
        bytes: manifest,
    });

    let probe_specs: Vec<ZipEntrySpec> = entries
        .iter()
        .map(|entry| match entry {
            FinalizedEntry::Memory { name, mtime, bytes } => ZipEntrySpec {
                name: name.clone(),
                mtime: *mtime,
                data: ZipEntryData::Memory(bytes.clone()),
            },
            FinalizedEntry::Asset {
                name,
                mtime,
                byte_length,
                crc32,
                ..
            } => ZipEntrySpec {
                name: name.clone(),
                mtime: *mtime,
                data: ZipEntryData::Stream {
                    byte_length: *byte_length,
                    crc32: *crc32,
                    opener: Box::new(|| Ok(Box::new(std::io::empty()))),
                },
            },
        })
        .collect();
    let zip_len = ZipArchiveStream::new(probe_specs)
        .map_err(|e| DownloadError::Internal(e.to_string()))?
        .total_bytes();

    Ok(FinalizedBundle {
        packaging: DownloadPackaging::Zip,
        filename: plan.suggested_filename.clone(),
        content_type: "application/zip".into(),
        content_bytes: zip_len,
        entries,
    })
}

/// Spawns the background retrieval task for a bundle with uncached media items.
pub(crate) fn spawn_bundle_worker(
    core: Arc<Core>,
    account: String,
    bundle_id: String,
    plan: DownloadPlan,
    mut runtime: Vec<RuntimeItem>,
    logout_epoch: Option<Vec<u8>>,
    cancel: Arc<AtomicBool>,
) {
    tokio::spawn(async move {
        run_bundle_worker(core, account, bundle_id, plan, &mut runtime, logout_epoch, cancel).await;
    });
}

async fn run_bundle_worker(
    core: Arc<Core>,
    account: String,
    bundle_id: String,
    plan: DownloadPlan,
    runtime: &mut [RuntimeItem],
    logout_epoch: Option<Vec<u8>>,
    cancel: Arc<AtomicBool>,
) {
    let mut started_jobs: Vec<String> = Vec::new();
    loop {
        if cancel.load(Ordering::Acquire)
            || core.stopping.load(Ordering::Acquire)
            || current_logout_epoch(&core, &account).ok() != Some(logout_epoch.clone())
        {
            cancel_started_jobs(&core, &account, &started_jobs).await;
            mark_bundle_cancelled(&core, &account, &bundle_id, runtime);
            return;
        }

        let mut active_count = runtime.iter().filter(|r| r.active_job.is_some()).count();
        for idx in 0..runtime.len() {
            if active_count >= MAX_CONCURRENT_TRANSFERS {
                break;
            }
            if runtime[idx].settled || runtime[idx].active_job.is_some() {
                continue;
            }
            let started = start_item_candidate(
                &core,
                &account,
                &plan.messages[idx],
                &mut runtime[idx],
                &mut started_jobs,
            )
            .await;
            if started {
                active_count += 1;
            }
        }

        // Poll every active job once.
        let mut any_running = false;
        for idx in 0..runtime.len() {
            let Some(job_id) = runtime[idx].active_job.clone() else {
                continue;
            };
            let core_c = core.clone();
            let acc_c = account.clone();
            let job_res =
                tokio::task::spawn_blocking(move || core_c.media_job(&acc_c, &job_id)).await;
            let Ok(Ok(job)) = job_res else {
                advance_or_fail_item(&core, &account, &plan.messages[idx], &mut runtime[idx], "media_transfer_failed", false).await;
                continue;
            };
            runtime[idx].item.completed_bytes = job.completed_bytes;
            if let Some(total) = job.total_bytes {
                runtime[idx].item.estimated_bytes = Some(total);
                runtime[idx].item.size_known = true;
            }
            match job.state.as_str() {
                "queued" => {
                    runtime[idx].item.state = DownloadItemState::Queued;
                    any_running = true;
                }
                "running" => {
                    runtime[idx].item.state = DownloadItemState::Downloading;
                    any_running = true;
                }
                "available" => {
                    finish_downloaded_item(&core, &account, &plan.messages[idx], &mut runtime[idx])
                        .await;
                }
                other => {
                    let expired = is_terminal_unavailable_state(other);
                    let reason = job
                        .reason
                        .unwrap_or_else(|| format!("media_{other}"));
                    advance_or_fail_item(
                        &core,
                        &account,
                        &plan.messages[idx],
                        &mut runtime[idx],
                        &reason,
                        expired,
                    )
                    .await;
                }
            }
        }

        sync_bundle_progress(&core, &account, &bundle_id, runtime, &started_jobs);

        let all_settled = runtime.iter().all(|r| r.settled);
        if all_settled {
            break;
        }
        if any_running || runtime.iter().any(|r| r.active_job.is_some()) {
            tokio::time::sleep(POLL_INTERVAL).await;
        } else {
            tokio::task::yield_now().await;
        }
    }

    if cancel.load(Ordering::Acquire)
        || core.stopping.load(Ordering::Acquire)
        || current_logout_epoch(&core, &account).ok() != Some(logout_epoch)
    {
        cancel_started_jobs(&core, &account, &started_jobs).await;
        mark_bundle_cancelled(&core, &account, &bundle_id, runtime);
        return;
    }

    // Finalize in spawn_blocking so CRC32 checks never block the async runtime.
    let core_c = core.clone();
    let acc_c = account.clone();
    let plan_c = plan.clone();
    let mut rt_owned = runtime.to_vec_snapshot();
    let pub_snapshot = {
        let mut reg = core.message_downloads.lock().unwrap();
        reg.get_mut(&account, &bundle_id)
            .map(|r| r.public.clone())
    };
    let Some(mut public) = pub_snapshot else {
        return;
    };
    let finalized_res = tokio::task::spawn_blocking(move || {
        let fin = finalize_ready_bundle(&core_c, &acc_c, &plan_c, &mut rt_owned, &mut public);
        (fin, public)
    })
    .await;

    if let Ok((Ok(finalized), updated_public)) = finalized_res {
        let mut reg = core.message_downloads.lock().unwrap();
        if let Some(rec) = reg.get_mut(&account, &bundle_id) {
            if !rec.cancel.load(Ordering::Acquire) {
                rec.public = updated_public;
                rec.finalized = finalized;
            }
        }
    } else {
        let mut reg = core.message_downloads.lock().unwrap();
        if let Some(rec) = reg.get_mut(&account, &bundle_id) {
            rec.public.state = DownloadBundleState::Failed;
            rec.public.reason = Some("download_finalize_failed".into());
            rec.public.updated_at = chrono::Utc::now().to_rfc3339();
        }
    }
}

trait SnapshotRuntime {
    fn to_vec_snapshot(&self) -> Vec<RuntimeItem>;
}
impl SnapshotRuntime for [RuntimeItem] {
    fn to_vec_snapshot(&self) -> Vec<RuntimeItem> {
        self.iter()
            .map(|r| RuntimeItem {
                candidate_idx: r.candidate_idx,
                item: r.item.clone(),
                active_job: r.active_job.clone(),
                use_preview: r.use_preview,
                verified_sha256: r.verified_sha256.clone(),
                verified_crc32: r.verified_crc32,
                verified_mime: r.verified_mime.clone(),
                settled: r.settled,
            })
            .collect()
    }
}

async fn start_item_candidate(
    core: &Arc<Core>,
    account: &str,
    msg: &super::plan::PlannedMessage,
    rt: &mut RuntimeItem,
    started_jobs: &mut Vec<String>,
) -> bool {
    let Some(cand) = msg.candidates.get(rt.candidate_idx).cloned() else {
        rt.item.state = DownloadItemState::Skipped;
        rt.item.archive_path = None;
        rt.settled = true;
        return false;
    };
    let asset_id = cand.asset.id.clone();
    let quality = download_variant_to_media(cand.variant).unwrap_or(MediaVariant::Best);
    let msg_id = msg.message_id.clone();
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let start_res = tokio::task::spawn_blocking(move || {
        let job = core_c.start_media_transfer(
            &acc_c,
            MediaTransferRequest {
                message_id: msg_id,
                asset_id: Some(asset_id),
                quality,
            },
        )?;
        if matches!(job.state.as_str(), "failed" | "cancelled") && job.retryable {
            core_c.retry_media_job(&acc_c, &job.id)
        } else {
            Ok(job)
        }
    })
    .await;

    match start_res {
        Ok(Ok(job)) => {
            if matches!(job.state.as_str(), "queued" | "running")
                && !started_jobs.contains(&job.id)
            {
                started_jobs.push(job.id.clone());
            }
            rt.item.job_id = Some(job.id.clone());
            rt.item.asset_id = Some(cand.asset.id.clone());
            rt.item.resolved_variant = Some(cand.variant);
            rt.item.fallback_reason = cand.fallback_reason;
            rt.use_preview = cand.use_preview;
            rt.active_job = Some(job.id);
            rt.item.state = DownloadItemState::Downloading;
            true
        }
        _ => {
            advance_or_fail_item(core, account, msg, rt, "media_transfer_start_failed", false)
                .await;
            false
        }
    }
}

async fn finish_downloaded_item(
    core: &Arc<Core>,
    account: &str,
    msg: &super::plan::PlannedMessage,
    rt: &mut RuntimeItem,
) {
    rt.active_job = None;
    let Some(asset_id) = rt.item.asset_id.clone() else {
        advance_or_fail_item(core, account, msg, rt, "media_asset_not_found", false).await;
        return;
    };
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let asset_res =
        tokio::task::spawn_blocking(move || core_c.media_asset(&acc_c, &asset_id)).await;
    let Ok(Ok(asset)) = asset_res else {
        advance_or_fail_item(core, account, msg, rt, "media_asset_not_found", false).await;
        return;
    };
    if asset.state != "available" {
        let expired = is_terminal_unavailable_state(&asset.state);
        let reason = asset
            .reason
            .unwrap_or_else(|| "media_not_available".into());
        advance_or_fail_item(core, account, msg, rt, &reason, expired).await;
        return;
    }
    let use_preview =
        rt.use_preview || (rt.item.resolved_variant != Some(DownloadVariant::Original) && asset.preview.is_some());
    rt.use_preview = use_preview;
    let bytes = asset_byte_estimate(&asset, use_preview);
    rt.item.actual_bytes = bytes;
    rt.item.estimated_bytes = bytes;
    rt.item.size_known = bytes.is_some();
    rt.item.completed_bytes = bytes.unwrap_or(0);
    rt.item.state = if rt.item.fallback_reason.is_some() {
        DownloadItemState::FallbackReady
    } else {
        DownloadItemState::Ready
    };
    rt.settled = true;
}

async fn advance_or_fail_item(
    core: &Arc<Core>,
    account: &str,
    msg: &super::plan::PlannedMessage,
    rt: &mut RuntimeItem,
    failure_reason: &str,
    was_expired: bool,
) {
    rt.active_job = None;
    let prev_variant = msg.candidates.get(rt.candidate_idx).map(|c| c.variant);
    let next_idx = rt.candidate_idx + 1;
    let Some(next_cand) = msg.candidates.get(next_idx) else {
        rt.item.state = if was_expired {
            DownloadItemState::Skipped
        } else {
            DownloadItemState::Failed
        };
        rt.item.resolved_variant = None;
        rt.item.archive_path = None;
        rt.item.reason = Some(failure_reason.to_owned());
        rt.settled = true;
        return;
    };

    let fb_reason = match (prev_variant, was_expired) {
        (Some(DownloadVariant::Original), true) => DownloadFallbackReason::OriginalExpired,
        (Some(DownloadVariant::Original), false) => DownloadFallbackReason::OriginalFailed,
        _ => DownloadFallbackReason::StandardUnavailable,
    };
    rt.candidate_idx = next_idx;
    rt.item.asset_id = Some(next_cand.asset.id.clone());
    rt.item.resolved_variant = Some(next_cand.variant);
    rt.item.fallback_reason = Some(fb_reason);
    rt.item.job_id = None;
    rt.item.completed_bytes = 0;
    rt.use_preview = next_cand.use_preview;

    // Refresh the fallback asset from the store — it may already be cached locally.
    let asset_id = next_cand.asset.id.clone();
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let refreshed =
        tokio::task::spawn_blocking(move || core_c.media_asset(&acc_c, &asset_id)).await;
    if let Ok(Ok(asset)) = refreshed {
        apply_refreshed_fallback_candidate(&asset, next_cand, rt);
    } else {
        rt.item.state = DownloadItemState::Queued;
    }
}

fn apply_refreshed_fallback_candidate(
    asset: &MediaAsset,
    next_cand: &AssetCandidate,
    rt: &mut RuntimeItem,
) {
    if asset.state == "available" && asset.actual_variant == Some(asset.variant) {
        let bytes = asset_byte_estimate(asset, next_cand.use_preview);
        rt.item.actual_bytes = bytes;
        rt.item.estimated_bytes = bytes;
        rt.item.size_known = bytes.is_some();
        rt.item.completed_bytes = bytes.unwrap_or(0);
        rt.item.state = DownloadItemState::FallbackReady;
        rt.settled = true;
    } else if is_terminal_unavailable_state(&asset.state) {
        rt.item.state = DownloadItemState::Queued;
    } else {
        let bytes = asset_byte_estimate(asset, next_cand.use_preview);
        rt.item.estimated_bytes = bytes;
        rt.item.size_known = bytes.is_some();
        rt.item.state = DownloadItemState::Queued;
    }
}

fn sync_bundle_progress(
    core: &Core,
    account: &str,
    bundle_id: &str,
    runtime: &[RuntimeItem],
    started_jobs: &[String],
) {
    let mut reg = core.message_downloads.lock().unwrap();
    let Some(rec) = reg.get_mut(account, bundle_id) else {
        return;
    };
    let items: Vec<MessageDownloadItem> = runtime.iter().map(|r| r.item.clone()).collect();
    let (completed_bytes, total_bytes) = aggregate_progress(&items);
    rec.public.summary = summarize_items(&items);
    rec.public.items = items;
    rec.public.completed_bytes = completed_bytes;
    rec.public.total_bytes = total_bytes;
    rec.public.updated_at = chrono::Utc::now().to_rfc3339();
    rec.started_jobs = started_jobs.to_vec();
}

async fn cancel_started_jobs(core: &Arc<Core>, account: &str, job_ids: &[String]) {
    for job_id in job_ids {
        let core_c = core.clone();
        let acc_c = account.to_owned();
        let jid = job_id.clone();
        let _ = tokio::task::spawn_blocking(move || core_c.cancel_media_job(&acc_c, &jid)).await;
    }
}

fn mark_bundle_cancelled(
    core: &Core,
    account: &str,
    bundle_id: &str,
    runtime: &mut [RuntimeItem],
) {
    for rt in runtime.iter_mut() {
        if !rt.settled {
            rt.item.state = DownloadItemState::Cancelled;
            rt.settled = true;
        }
    }
    let mut reg = core.message_downloads.lock().unwrap();
    if let Some(rec) = reg.get_mut(account, bundle_id) {
        let items: Vec<MessageDownloadItem> = runtime.iter().map(|r| r.item.clone()).collect();
        rec.public.state = DownloadBundleState::Cancelled;
        rec.public.summary = summarize_items(&items);
        rec.public.items = items;
        rec.public.updated_at = chrono::Utc::now().to_rfc3339();
    }
}

/// Opens the streaming response body for a `ready` download bundle.
pub(crate) fn open_finalized_content(
    core: &Arc<Core>,
    account: &str,
    finalized: &FinalizedBundle,
) -> std::result::Result<MessageDownloadContent, DownloadError> {
    if finalized.packaging == DownloadPackaging::SingleFile {
        let entry = finalized.entries.first().ok_or(DownloadError::NotReady)?;
        let body: Box<dyn Read + Send> = match entry {
            FinalizedEntry::Memory { bytes, .. } => Box::new(Cursor::new(bytes.clone())),
            FinalizedEntry::Asset {
                asset_id,
                use_preview,
                ..
            } => open_asset_reader(core, account, asset_id, *use_preview)
                .map_err(|_| DownloadError::IntegrityFailed)?,
        };
        return Ok(MessageDownloadContent {
            content_type: finalized.content_type.clone(),
            filename: finalized.filename.clone(),
            byte_length: finalized.content_bytes,
            body,
        });
    }

    let mut specs = Vec::with_capacity(finalized.entries.len());
    for entry in &finalized.entries {
        match entry {
            FinalizedEntry::Memory { name, mtime, bytes } => {
                specs.push(ZipEntrySpec {
                    name: name.clone(),
                    mtime: *mtime,
                    data: ZipEntryData::Memory(bytes.clone()),
                });
            }
            FinalizedEntry::Asset {
                name,
                mtime,
                asset_id,
                use_preview,
                byte_length,
                crc32,
            } => {
                let core_clone = core.clone();
                let acc = account.to_owned();
                let aid = asset_id.clone();
                let preview = *use_preview;
                specs.push(ZipEntrySpec {
                    name: name.clone(),
                    mtime: *mtime,
                    data: ZipEntryData::Stream {
                        byte_length: *byte_length,
                        crc32: *crc32,
                        opener: Box::new(move || open_asset_reader(&core_clone, &acc, &aid, preview)),
                    },
                });
            }
        }
    }
    let zip = ZipArchiveStream::new(specs).map_err(|e| DownloadError::Internal(e.to_string()))?;
    let total = zip.total_bytes();
    Ok(MessageDownloadContent {
        content_type: "application/zip".into(),
        filename: finalized.filename.clone(),
        byte_length: total,
        body: Box::new(zip),
    })
}

fn open_asset_reader(
    core: &Core,
    account: &str,
    asset_id: &str,
    use_preview: bool,
) -> anyhow::Result<Box<dyn Read + Send>> {
    if use_preview {
        let content = core.media_preview_content(account, asset_id)?;
        return Ok(Box::new(Cursor::new(content.bytes)));
    }
    let stream = core.media_content_stream(account, asset_id, |_, _| None)?;
    Ok(stream.body)
}
