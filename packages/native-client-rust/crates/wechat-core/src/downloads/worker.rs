//! Background media retrieval coordinator with automatic variant fallback and disconnect/cancel handling.
use super::{
    candidates::{
        asset_byte_estimate, asset_is_cached, download_variant_to_media,
        is_terminal_unavailable_state, should_use_wxgf_preview,
    },
    finalize::{aggregate_progress, finalize_ready_bundle},
    plan::{summarize_items, DownloadPlan, PlannedMessage},
    registry::{current_download_fence, lock_registry, DownloadFence, RuntimeItem},
    types::*,
};
use crate::{Core, MediaTransferRequest, MediaVariant};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

const MAX_CONCURRENT_TRANSFERS: usize = 3;
const POLL_INTERVAL: Duration = Duration::from_millis(120);

enum StartOutcome {
    Started,
    QueueFull,
    Failed,
}

/// Spawns the background retrieval task for a bundle with uncached media items.
pub(crate) fn spawn_bundle_worker(
    core: Arc<Core>,
    account: String,
    bundle_id: String,
    plan: DownloadPlan,
    mut runtime: Vec<RuntimeItem>,
    fence: DownloadFence,
    cancel: Arc<AtomicBool>,
) {
    tokio::spawn(async move {
        run_bundle_worker(core, account, bundle_id, plan, &mut runtime, fence, cancel).await;
    });
}

async fn check_worker_status(core: &Arc<Core>, account: &str) -> (Option<DownloadFence>, bool) {
    let core_c = core.clone();
    let acc_c = account.to_owned();
    tokio::task::spawn_blocking(move || {
        let fence = current_download_fence(&core_c, &acc_c).ok();
        let suspended = core_c.media_network_suspended(&acc_c).unwrap_or(false);
        (fence, suspended)
    })
    .await
    .unwrap_or((None, true))
}

async fn run_bundle_worker(
    core: Arc<Core>,
    account: String,
    bundle_id: String,
    plan: DownloadPlan,
    runtime: &mut [RuntimeItem],
    fence: DownloadFence,
    cancel: Arc<AtomicBool>,
) {
    let mut owned_jobs: Vec<String> = Vec::new();
    loop {
        let (live_fence, network_suspended) = check_worker_status(&core, &account).await;
        if cancel.load(Ordering::Acquire)
            || core.stopping.load(Ordering::Acquire)
            || live_fence.as_ref() != Some(&fence)
        {
            cancel_owned_jobs(&core, &account, &owned_jobs).await;
            mark_bundle_cancelled(&core, &account, &bundle_id, runtime);
            return;
        }

        if network_suspended {
            cancel_owned_jobs(&core, &account, &owned_jobs).await;
            owned_jobs.clear();
            settle_disconnected_items(&core, &account, &plan, runtime).await;
            sync_bundle_progress(&core, &account, &bundle_id, runtime, &owned_jobs);
            break;
        }

        let mut active_count = runtime.iter().filter(|r| r.active_job.is_some()).count();
        let mut queue_full = false;
        for (msg, rt) in plan.messages.iter().zip(runtime.iter_mut()) {
            if active_count >= MAX_CONCURRENT_TRANSFERS {
                break;
            }
            if rt.settled || rt.active_job.is_some() {
                continue;
            }
            match start_item_candidate(&core, &account, msg, rt, &mut owned_jobs).await {
                StartOutcome::Started => active_count += 1,
                StartOutcome::QueueFull => {
                    queue_full = true;
                    break;
                }
                StartOutcome::Failed => {}
            }
        }

        let any_running = poll_active_jobs(&core, &account, &plan, runtime).await;
        sync_bundle_progress(&core, &account, &bundle_id, runtime, &owned_jobs);

        if runtime.iter().all(|r| r.settled) {
            break;
        }
        if any_running || queue_full || runtime.iter().any(|r| r.active_job.is_some()) {
            tokio::time::sleep(POLL_INTERVAL).await;
        } else {
            tokio::task::yield_now().await;
        }
    }

    let (live_fence, _) = check_worker_status(&core, &account).await;
    if cancel.load(Ordering::Acquire)
        || core.stopping.load(Ordering::Acquire)
        || live_fence.as_ref() != Some(&fence)
    {
        cancel_owned_jobs(&core, &account, &owned_jobs).await;
        mark_bundle_cancelled(&core, &account, &bundle_id, runtime);
        return;
    }

    finalize_in_blocking_pool(&core, &account, &bundle_id, &plan, runtime).await;
}

async fn poll_active_jobs(
    core: &Arc<Core>,
    account: &str,
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
) -> bool {
    let mut any_running = false;
    for (msg, rt) in plan.messages.iter().zip(runtime.iter_mut()) {
        let Some(job_id) = rt.active_job.clone() else {
            continue;
        };
        let core_c = core.clone();
        let acc_c = account.to_owned();
        let job_res = tokio::task::spawn_blocking(move || core_c.media(&acc_c).job(&job_id)).await;
        let Ok(Ok(job)) = job_res else {
            advance_or_fail_item(
                core,
                account,
                msg,
                rt,
                DownloadItemReason::MediaTransferFailed,
                false,
            )
            .await;
            continue;
        };
        rt.item.completed_bytes = job.completed_bytes;
        if let Some(total) = job.total_bytes {
            rt.item.estimated_bytes = Some(total);
            rt.item.size_known = true;
        }
        match job.state.as_str() {
            "queued" => {
                rt.item.state = DownloadItemState::Queued;
                any_running = true;
            }
            "running" => {
                rt.item.state = DownloadItemState::Downloading;
                any_running = true;
            }
            "available" => {
                finish_downloaded_item(core, account, msg, rt).await;
            }
            other => {
                let expired = is_terminal_unavailable_state(other);
                let reason =
                    DownloadItemReason::from_media_state_and_reason(other, job.reason.as_deref());
                advance_or_fail_item(core, account, msg, rt, reason, expired).await;
            }
        }
    }
    any_running
}

async fn settle_disconnected_items(
    core: &Arc<Core>,
    account: &str,
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
) {
    for (msg, rt) in plan.messages.iter().zip(runtime.iter_mut()) {
        if rt.settled {
            continue;
        }
        rt.active_job = None;
        let mut found_cached = false;
        for (idx, cand) in msg.candidates.iter().enumerate().skip(rt.candidate_idx) {
            let core_c = core.clone();
            let acc_c = account.to_owned();
            let asset_id = cand.asset.id.clone();
            let Ok(Ok(asset)) =
                tokio::task::spawn_blocking(move || core_c.media_asset(&acc_c, &asset_id)).await
            else {
                continue;
            };
            if asset_is_cached(&asset) {
                let use_preview = should_use_wxgf_preview(&asset);
                let bytes = asset_byte_estimate(&asset, use_preview);
                rt.candidate_idx = idx;
                rt.item.asset_id = Some(asset.id);
                rt.item.resolved_variant = Some(cand.variant);
                rt.item.fallback_reason = if idx > 0 {
                    cand.fallback_reason
                        .or(Some(DownloadFallbackReason::OriginalNotCached))
                } else {
                    cand.fallback_reason
                };
                rt.use_preview = use_preview;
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
                found_cached = true;
                break;
            }
        }
        if !found_cached {
            rt.item.state = DownloadItemState::Skipped;
            rt.item.resolved_variant = None;
            rt.item.archive_path = None;
            rt.item.reason = Some(DownloadItemReason::MediaDisconnected);
            rt.settled = true;
        }
    }
}

async fn finalize_in_blocking_pool(
    core: &Arc<Core>,
    account: &str,
    bundle_id: &str,
    plan: &DownloadPlan,
    runtime: &mut [RuntimeItem],
) {
    let pub_snapshot = {
        let Ok(mut reg) = lock_registry(core) else {
            return;
        };
        let Some(rec) = reg.get_mut(account, bundle_id) else {
            return;
        };
        rec.public.clone()
    };
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let plan_c = plan.clone();
    let mut rt_owned = runtime.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        let mut public = pub_snapshot;
        let finalized =
            finalize_ready_bundle(&core_c, &acc_c, &plan_c, &mut rt_owned, &mut public)?;
        Ok::<_, DownloadError>((public, finalized))
    })
    .await;

    let Ok(mut reg) = lock_registry(core) else {
        return;
    };
    let Some(rec) = reg.get_mut(account, bundle_id) else {
        return;
    };
    match res {
        Ok(Ok((public, finalized))) => {
            rec.public = public;
            rec.finalized = finalized;
        }
        _ => {
            rec.public.state = DownloadBundleState::Failed;
            rec.public.reason = Some(DownloadBundleReason::DownloadFinalizeFailed);
            rec.public.updated_at = chrono::Utc::now().to_rfc3339();
        }
    }
}

async fn start_item_candidate(
    core: &Arc<Core>,
    account: &str,
    msg: &PlannedMessage,
    rt: &mut RuntimeItem,
    owned_jobs: &mut Vec<String>,
) -> StartOutcome {
    let Some(cand) = msg.candidates.get(rt.candidate_idx).cloned() else {
        rt.item.state = DownloadItemState::Skipped;
        rt.item.archive_path = None;
        rt.item.reason = Some(DownloadItemReason::MediaUnavailable);
        rt.settled = true;
        return StartOutcome::Failed;
    };
    let Ok(guard) = core.lock_account(account).await else {
        advance_or_fail_item(
            core,
            account,
            msg,
            rt,
            DownloadItemReason::MediaTransferFailed,
            false,
        )
        .await;
        return StartOutcome::Failed;
    };
    let asset_id = cand.asset.id.clone();
    let quality = download_variant_to_media(cand.variant).unwrap_or(MediaVariant::Best);
    let msg_id = msg.message_id.clone();
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let start_res = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let (job, created) = core_c.start_media_transfer_owned(
            &acc_c,
            MediaTransferRequest {
                message_id: msg_id,
                asset_id: Some(asset_id),
                quality,
            },
        )?;
        if matches!(job.state.as_str(), "failed" | "cancelled") && job.retryable {
            core_c.retry_media_job(&acc_c, &job.id).map(|j| (j, true))
        } else {
            Ok((job, created))
        }
    })
    .await;

    match start_res {
        Ok(Ok((job, owned))) => {
            // Only record jobs this bundle created or retried so cancel/evict never aborts
            // a shared in-flight transfer started by a forward, auto-download, or API caller.
            if owned
                && matches!(job.state.as_str(), "queued" | "running")
                && !owned_jobs.contains(&job.id)
            {
                owned_jobs.push(job.id.clone());
            }
            rt.item.job_id = Some(job.id.clone());
            rt.item.asset_id = Some(cand.asset.id.clone());
            rt.item.resolved_variant = Some(cand.variant);
            rt.item.fallback_reason = cand.fallback_reason;
            rt.use_preview = cand.use_preview;
            rt.active_job = Some(job.id);
            rt.item.state = DownloadItemState::Downloading;
            StartOutcome::Started
        }
        Ok(Err(err))
            if err
                .downcast_ref::<wechat_store::MediaQueueFullError>()
                .is_some() =>
        {
            rt.item.state = DownloadItemState::Queued;
            StartOutcome::QueueFull
        }
        _ => {
            advance_or_fail_item(
                core,
                account,
                msg,
                rt,
                DownloadItemReason::MediaTransferFailed,
                false,
            )
            .await;
            StartOutcome::Failed
        }
    }
}

async fn finish_downloaded_item(
    core: &Arc<Core>,
    account: &str,
    msg: &PlannedMessage,
    rt: &mut RuntimeItem,
) {
    rt.active_job = None;
    let Some(asset_id) = rt.item.asset_id.clone() else {
        advance_or_fail_item(
            core,
            account,
            msg,
            rt,
            DownloadItemReason::MediaUnavailable,
            false,
        )
        .await;
        return;
    };
    let core_c = core.clone();
    let acc_c = account.to_owned();
    let asset_res =
        tokio::task::spawn_blocking(move || core_c.media_asset(&acc_c, &asset_id)).await;
    let Ok(Ok(asset)) = asset_res else {
        advance_or_fail_item(
            core,
            account,
            msg,
            rt,
            DownloadItemReason::MediaUnavailable,
            false,
        )
        .await;
        return;
    };
    if asset.state != "available" {
        let expired = is_terminal_unavailable_state(&asset.state);
        let reason =
            DownloadItemReason::from_media_state_and_reason(&asset.state, asset.reason.as_deref());
        advance_or_fail_item(core, account, msg, rt, reason, expired).await;
        return;
    }
    let use_preview = should_use_wxgf_preview(&asset);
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
    msg: &PlannedMessage,
    rt: &mut RuntimeItem,
    failure_reason: DownloadItemReason,
    was_expired: bool,
) {
    rt.active_job = None;
    let mut last_reason = failure_reason;
    let mut last_expired = was_expired;
    let mut prev_variant = msg.candidates.get(rt.candidate_idx).map(|c| c.variant);
    let mut next_idx = rt.candidate_idx + 1;

    while let Some(next_cand) = msg.candidates.get(next_idx) {
        let fb_reason = match (prev_variant, last_expired) {
            (Some(DownloadVariant::Original), true) => DownloadFallbackReason::OriginalExpired,
            (Some(DownloadVariant::Original), false) => DownloadFallbackReason::OriginalFailed,
            _ => DownloadFallbackReason::StandardUnavailable,
        };
        let asset_id = next_cand.asset.id.clone();
        let core_c = core.clone();
        let acc_c = account.to_owned();
        let refreshed =
            tokio::task::spawn_blocking(move || core_c.media_asset(&acc_c, &asset_id)).await;

        if let Ok(Ok(asset)) = refreshed {
            if is_terminal_unavailable_state(&asset.state) {
                last_expired = true;
                last_reason = DownloadItemReason::from_media_state_and_reason(
                    &asset.state,
                    asset.reason.as_deref(),
                );
                prev_variant = Some(next_cand.variant);
                next_idx += 1;
                continue;
            }
            let use_preview = should_use_wxgf_preview(&asset);
            rt.candidate_idx = next_idx;
            rt.item.asset_id = Some(asset.id.clone());
            rt.item.resolved_variant = Some(next_cand.variant);
            rt.item.fallback_reason = Some(fb_reason);
            rt.item.job_id = None;
            rt.use_preview = use_preview;
            let bytes = asset_byte_estimate(&asset, use_preview);
            if asset_is_cached(&asset) {
                rt.item.actual_bytes = bytes;
                rt.item.estimated_bytes = bytes;
                rt.item.size_known = bytes.is_some();
                rt.item.completed_bytes = bytes.unwrap_or(0);
                rt.item.state = DownloadItemState::FallbackReady;
                rt.settled = true;
            } else {
                rt.item.estimated_bytes = bytes;
                rt.item.size_known = bytes.is_some();
                rt.item.completed_bytes = 0;
                rt.item.state = DownloadItemState::Queued;
            }
            return;
        }

        rt.candidate_idx = next_idx;
        rt.item.asset_id = Some(next_cand.asset.id.clone());
        rt.item.resolved_variant = Some(next_cand.variant);
        rt.item.fallback_reason = Some(fb_reason);
        rt.item.job_id = None;
        rt.item.completed_bytes = 0;
        rt.use_preview = next_cand.use_preview;
        rt.item.state = DownloadItemState::Queued;
        return;
    }

    rt.item.state = if last_expired {
        DownloadItemState::Skipped
    } else {
        DownloadItemState::Failed
    };
    rt.item.resolved_variant = None;
    rt.item.archive_path = None;
    rt.item.reason = Some(last_reason);
    rt.settled = true;
}

fn sync_bundle_progress(
    core: &Core,
    account: &str,
    bundle_id: &str,
    runtime: &[RuntimeItem],
    owned_jobs: &[String],
) {
    let Ok(mut reg) = lock_registry(core) else {
        return;
    };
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
    rec.owned_jobs = owned_jobs.to_vec();
}

async fn cancel_owned_jobs(core: &Arc<Core>, account: &str, job_ids: &[String]) {
    for job_id in job_ids {
        let core_c = core.clone();
        let acc_c = account.to_owned();
        let jid = job_id.clone();
        let _ = tokio::task::spawn_blocking(move || core_c.media(&acc_c).cancel_job(&jid)).await;
    }
}

fn mark_bundle_cancelled(core: &Core, account: &str, bundle_id: &str, runtime: &mut [RuntimeItem]) {
    for rt in runtime.iter_mut() {
        if !rt.settled {
            rt.item.state = DownloadItemState::Cancelled;
            rt.settled = true;
        }
    }
    let Ok(mut reg) = lock_registry(core) else {
        return;
    };
    if let Some(rec) = reg.get_mut(account, bundle_id) {
        let items: Vec<MessageDownloadItem> = runtime.iter().map(|r| r.item.clone()).collect();
        rec.public.state = DownloadBundleState::Cancelled;
        rec.public.summary = summarize_items(&items);
        rec.public.items = items;
        rec.public.updated_at = chrono::Utc::now().to_rfc3339();
    }
}
