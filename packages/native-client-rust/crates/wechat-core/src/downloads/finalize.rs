//! Bundle initialization, CRC32 verification, archive assembly, and streaming content opening.
use super::{
    candidates::should_use_wxgf_preview,
    plan::{plan_to_preview, summarize_items, DownloadPlan},
    registry::{FinalizedBundle, FinalizedEntry, RuntimeItem, BUNDLE_IDLE_TTL},
    render::{
        deduplicate_name, extension_for_mime, kind_fallback_stem, media_sequence_pad,
        render_manifest_json, render_messages_txt, sanitize_filename,
    },
    types::*,
    zip_stream::{
        compute_stream_crc32, dos_datetime, ZipArchiveStream, ZipEntryData, ZipEntrySpec,
    },
};
use crate::Core;
use anyhow::ensure;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Cursor, Read},
    sync::Arc,
};
use wechat_error::codes;

pub(crate) fn build_initial_bundle(
    account: &str,
    id: &str,
    plan: &DownloadPlan,
) -> (MessageDownload, Vec<RuntimeItem>) {
    let preview = plan_to_preview(plan);
    let mut runtime = Vec::with_capacity(plan.messages.len());
    let mut needs_fetch = false;

    for (msg, mut item) in plan.messages.iter().zip(preview.items.into_iter()) {
        let settled = if item.state == DownloadItemState::NeedsFetch {
            item.state = DownloadItemState::Queued;
            needs_fetch = true;
            false
        } else {
            true
        };
        let use_preview = msg.candidates.first().is_some_and(|c| c.use_preview);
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

    let items: Vec<MessageDownloadItem> = runtime.iter().map(|r| r.item.clone()).collect();
    let summary = summarize_items(&items);
    let (completed_bytes, total_bytes) = aggregate_progress(&items);
    let now_dt = chrono::Utc::now();
    let created_at = now_dt.to_rfc3339();
    let expires_at =
        (now_dt + chrono::Duration::seconds(BUNDLE_IDLE_TTL.as_secs() as i64)).to_rfc3339();
    let state = if needs_fetch {
        DownloadBundleState::Preparing
    } else if summary.included_items > 0 {
        DownloadBundleState::Ready
    } else {
        DownloadBundleState::Failed
    };
    let reason = if state == DownloadBundleState::Failed {
        Some(DownloadBundleReason::NoDownloadableItems)
    } else {
        None
    };

    let public = MessageDownload {
        id: id.to_owned(),
        account_id: account.to_owned(),
        state,
        packaging: plan.packaging,
        quality: plan.quality,
        suggested_filename: plan.suggested_filename.clone(),
        content_bytes: None,
        content_type: None,
        completed_bytes,
        total_bytes,
        summary,
        items,
        reason,
        created_at: created_at.clone(),
        updated_at: created_at,
        expires_at,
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

/// Synchronously finalizes a bundle once all items have settled.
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
            mark_item_failed(rt, DownloadItemReason::MediaUnavailable);
            continue;
        };
        if let Err(reason) = verify_ready_asset(core, account, &asset_id, rt) {
            mark_item_failed(rt, reason);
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
            public.reason = Some(DownloadBundleReason::NoDownloadableItems);
            Ok(None)
        }
    }
}

fn verify_ready_asset(
    core: &Core,
    account: &str,
    asset_id: &str,
    rt: &mut RuntimeItem,
) -> std::result::Result<(), DownloadItemReason> {
    if let Ok(latest) = core.media_asset(account, asset_id) {
        rt.use_preview = should_use_wxgf_preview(&latest);
    }
    if rt.use_preview {
        let content = core
            .media_preview_content(account, asset_id)
            .map_err(|_| DownloadItemReason::MediaUnavailable)?;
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
        .map_err(|_| DownloadItemReason::MediaUnavailable)?;
    let crc = compute_stream_crc32(stream.body, stream.byte_length)
        .map_err(|_| DownloadItemReason::MediaIntegrityFailed)?;
    rt.verified_crc32 = Some(crc);
    rt.verified_sha256 = Some(stream.sha256);
    rt.verified_mime = Some(stream.content_type);
    rt.item.actual_bytes = Some(stream.byte_length);
    rt.item.estimated_bytes = Some(stream.byte_length);
    rt.item.size_known = true;
    rt.item.completed_bytes = stream.byte_length;
    Ok(())
}

fn mark_item_failed(rt: &mut RuntimeItem, reason: DownloadItemReason) {
    rt.item.state = DownloadItemState::Failed;
    rt.item.archive_path = None;
    rt.item.reason = Some(reason);
    rt.settled = true;
}

fn refresh_media_archive_paths(plan: &DownloadPlan, runtime: &mut [RuntimeItem]) {
    let mut used = BTreeSet::new();
    used.insert("messages.txt".to_ascii_lowercase());
    used.insert("manifest.json".to_ascii_lowercase());
    let pad = media_sequence_pad(&plan.messages);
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
        let base = sanitize_filename(
            raw_name.unwrap_or(kind_fallback_stem(msg.kind)),
            default_ext,
        );
        let adjusted = ensure_matching_extension(&base, msg.kind, mime);
        if plan.packaging == DownloadPackaging::SingleFile {
            rt.item.archive_path = Some(adjusted);
        } else {
            let candidate = format!("{seq:0pad$}_{adjusted}");
            rt.item.archive_path = Some(deduplicate_name(candidate, &mut used));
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
        .unwrap_or_else(|| format!("{}.bin", kind_fallback_stem(msg.kind)));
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

/// Opens the streaming response body for a `ready` download bundle.
pub(crate) fn open_finalized_content(
    core: &Arc<Core>,
    account: &str,
    finalized: &FinalizedBundle,
) -> std::result::Result<MessageDownloadContent, DownloadError> {
    if finalized.packaging == DownloadPackaging::SingleFile {
        let entry = finalized.entries.first().ok_or(DownloadError::NotReady)?;
        let body: Box<dyn Read + Send> = match entry {
            FinalizedEntry::Memory { bytes, .. } => {
                if bytes.len() as u64 != finalized.content_bytes {
                    return Err(DownloadError::IntegrityFailed);
                }
                Box::new(Cursor::new(bytes.clone()))
            }
            FinalizedEntry::Asset {
                asset_id,
                use_preview,
                byte_length,
                ..
            } => {
                if *byte_length != finalized.content_bytes {
                    return Err(DownloadError::IntegrityFailed);
                }
                open_asset_reader(core, account, asset_id, *use_preview, *byte_length)
                    .map_err(|_| DownloadError::IntegrityFailed)?
            }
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
                let expected = *byte_length;
                specs.push(ZipEntrySpec {
                    name: name.clone(),
                    mtime: *mtime,
                    data: ZipEntryData::Stream {
                        byte_length: *byte_length,
                        crc32: *crc32,
                        opener: Box::new(move || {
                            open_asset_reader(&core_clone, &acc, &aid, preview, expected)
                        }),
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
    expected_len: u64,
) -> anyhow::Result<Box<dyn Read + Send>> {
    if use_preview {
        let content = core.media_preview_content(account, asset_id)?;
        ensure!(
            content.bytes.len() as u64 == expected_len,
            codes::MEDIA_PREVIEW_LENGTH_CHANGED
        );
        return Ok(Box::new(Cursor::new(content.bytes)));
    }
    let stream = core.media_content_stream(account, asset_id, |_, _| None)?;
    ensure!(
        stream.byte_length == expected_len,
        codes::MEDIA_CONTENT_LENGTH_CHANGED
    );
    Ok(stream.body)
}
