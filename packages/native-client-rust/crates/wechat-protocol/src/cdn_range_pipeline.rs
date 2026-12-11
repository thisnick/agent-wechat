//! Bounded concurrent sliding-window range pipeline for AES-128-ECB WeChat CDN
//! downloads (`/download`, `/downloadbig`, `/downloadstorage`, `/downloadstoragev4`).
//!
//! Pure async Rust (`wasm32`-compatible, no blocking I/O, no `tokio::spawn`):
//! reuses `media.rs`'s `post_cdn_once`, `poll_pool_or_timer`, and
//! `CDN_DOWNLOAD_CONCURRENCY` to keep up to 4 range POSTs in flight while
//! emitting decrypted plaintext slices strictly in byte order.
use super::super::favorites_download::is_retryable_favorite_reply;
use super::super::*;
use super::{check_cdn_chunk_bounds, decrypt_aligned_slice, next_range_sequence, CdnRangeProbe};
use crate::favorites::is_favorite_media_expired_code;
use std::collections::BTreeMap;

struct PipelinedRangeJob {
    cipher_start: u64,
    chunk_cipher_end: u64,
    seq: u32,
    body: Vec<u8>,
    ip_index: usize,
    attempt: usize,
    retried_same_ip: bool,
    close_connection: bool,
}

struct PendingRangeJob {
    job: PipelinedRangeJob,
    remaining: Duration,
}

type RangePostFuture<'a> = TransportFuture<'a, std::result::Result<CdnFields, PostAttemptError>>;
type ReadyMap = BTreeMap<u64, Result<(u32, u64, CdnFields)>>;

pub(crate) struct CdnRangePipelineConfig<'a> {
    pub(crate) path: &'static str,
    pub(crate) chunk_bytes: u64,
    pub(crate) ciphertext_limit: u64,
    pub(crate) strict_seq: bool,
    pub(crate) aes_key: &'a [u8],
}

struct PipelineWindow<'a> {
    concurrency: usize,
    next_dispatch_cipher: u64,
    wanted_cipher_end: u64,
    in_flight_jobs: Vec<PipelinedRangeJob>,
    in_flight_futs: Vec<RangePostFuture<'a>>,
    pending: Vec<PendingRangeJob>,
    ready: ReadyMap,
}

impl<'a> PipelineWindow<'a> {
    fn new(start_cipher: u64, wanted_cipher_end: u64) -> Self {
        Self {
            concurrency: CDN_DOWNLOAD_CONCURRENCY,
            next_dispatch_cipher: start_cipher,
            wanted_cipher_end,
            in_flight_jobs: Vec::new(),
            in_flight_futs: Vec::new(),
            pending: Vec::new(),
            ready: BTreeMap::new(),
        }
    }

    fn dispatch_due_retries(
        &mut self,
        cfg: &CdnRangePipelineConfig<'_>,
        session: &AsyncCdnSession<'a>,
    ) {
        let mut idx = 0;
        while idx < self.pending.len() {
            if self.pending[idx].remaining.is_zero() {
                let job = self.pending.swap_remove(idx).job;
                let fut = spawn_range_post(session, cfg.path, &job);
                self.in_flight_jobs.push(job);
                self.in_flight_futs.push(fut);
            } else {
                idx += 1;
            }
        }
    }

    fn fill_window<FBuild>(
        &mut self,
        client: &CdnClient,
        cfg: &CdnRangePipelineConfig<'_>,
        session: &mut AsyncCdnSession<'a>,
        build_fields: &FBuild,
    ) -> Result<()>
    where
        FBuild: Fn(u32, u64, u64) -> Result<CdnFields>,
    {
        while self.next_dispatch_cipher <= self.wanted_cipher_end
            && self.in_flight_jobs.len() + self.pending.len() + self.ready.len() < self.concurrency
        {
            let cipher_start = self.next_dispatch_cipher;
            let chunk_cipher_end = (cipher_start + cfg.chunk_bytes - 1).min(self.wanted_cipher_end);
            let seq = next_range_sequence();
            let fields = build_fields(seq, cipher_start, chunk_cipher_end)?;
            let (_, body) =
                cdn_request_body(cfg.path, &fields, client.config.uin, session.endpoints())?;
            let ip_index = session.current_ip();
            let close_connection = session.take_force_close();
            let job = PipelinedRangeJob {
                cipher_start,
                chunk_cipher_end,
                seq,
                body,
                ip_index,
                attempt: 0,
                retried_same_ip: false,
                close_connection,
            };
            let fut = spawn_range_post(session, cfg.path, &job);
            self.in_flight_jobs.push(job);
            self.in_flight_futs.push(fut);
            self.next_dispatch_cipher = chunk_cipher_end + 1;
        }
        Ok(())
    }

    fn advance_pending(&mut self, elapsed: Duration) {
        for item in &mut self.pending {
            item.remaining = item.remaining.saturating_sub(elapsed);
        }
    }

    fn handle_outcome<FBuild>(
        &mut self,
        client: &CdnClient,
        cfg: &CdnRangePipelineConfig<'_>,
        session: &mut AsyncCdnSession<'a>,
        build_fields: &FBuild,
        mut job: PipelinedRangeJob,
        outcome: std::result::Result<CdnFields, PostAttemptError>,
    ) where
        FBuild: Fn(u32, u64, u64) -> Result<CdnFields>,
    {
        match outcome {
            Ok(reply) => {
                let ret = match integer(&reply, "retcode") {
                    Ok(code) => code,
                    Err(err) => {
                        self.ready.insert(job.cipher_start, Err(err));
                        return;
                    }
                };
                if ret == 0 {
                    session.mark_ip_success(job.ip_index);
                    self.ready
                        .insert(job.cipher_start, Ok((job.seq, job.chunk_cipher_end, reply)));
                } else if is_retryable_favorite_reply(&reply, ret) {
                    self.schedule_server_retry(client, cfg, session, build_fields, job, ret);
                } else {
                    self.ready.insert(
                        job.cipher_start,
                        Err(range_rejection_error(
                            cfg.path,
                            job.cipher_start,
                            job.chunk_cipher_end,
                            ret,
                        )),
                    );
                }
            }
            Err(PostAttemptError::Fatal(error)) => {
                self.ready.insert(job.cipher_start, Err(error));
            }
            Err(PostAttemptError::Retryable {
                error,
                prefer_failover,
            }) => {
                if let Some(delay) = session.backoff(job.attempt) {
                    job.ip_index = session.choose_retry_ip(
                        job.ip_index,
                        prefer_failover,
                        &mut job.retried_same_ip,
                    );
                    job.attempt += 1;
                    job.close_connection = true;
                    self.pending.push(PendingRangeJob {
                        job,
                        remaining: delay,
                    });
                } else {
                    self.ready.insert(job.cipher_start, Err(error));
                }
            }
        }
    }

    fn schedule_server_retry<FBuild>(
        &mut self,
        client: &CdnClient,
        cfg: &CdnRangePipelineConfig<'_>,
        session: &mut AsyncCdnSession<'a>,
        build_fields: &FBuild,
        mut job: PipelinedRangeJob,
        ret: i64,
    ) where
        FBuild: Fn(u32, u64, u64) -> Result<CdnFields>,
    {
        let Some(delay) = session.backoff(job.attempt) else {
            self.ready.insert(
                job.cipher_start,
                Err(range_rejection_error(
                    cfg.path,
                    job.cipher_start,
                    job.chunk_cipher_end,
                    ret,
                )),
            );
            return;
        };
        job.ip_index = session.choose_retry_ip(job.ip_index, true, &mut job.retried_same_ip);
        job.attempt += 1;
        job.seq = next_range_sequence();
        let rebuilt = build_fields(job.seq, job.cipher_start, job.chunk_cipher_end).and_then(|f| {
            cdn_request_body(cfg.path, &f, client.config.uin, session.endpoints()).map(|(_, b)| b)
        });
        match rebuilt {
            Ok(body) => {
                job.body = body;
                job.close_connection = true;
                self.pending.push(PendingRangeJob {
                    job,
                    remaining: delay,
                });
            }
            Err(err) => {
                self.ready.insert(job.cipher_start, Err(err));
            }
        }
    }

    fn fall_back_sequential(&mut self, next_cipher: u64) {
        self.in_flight_jobs.clear();
        self.in_flight_futs.clear();
        self.pending.clear();
        self.ready.clear();
        self.concurrency = 1;
        self.next_dispatch_cipher = next_cipher;
    }
}

fn spawn_range_post<'a>(
    session: &AsyncCdnSession<'a>,
    path: &'static str,
    job: &PipelinedRangeJob,
) -> RangePostFuture<'a> {
    let ip = session.ip(job.ip_index);
    Box::pin(post_cdn_once(
        session.http(),
        session.timeout(),
        ip,
        path.to_owned(),
        job.seq,
        job.body.clone(),
        job.close_connection,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream_pipelined_cdn_ranges<FBuild, FMeta>(
    client: &CdnClient,
    cfg: &CdnRangePipelineConfig<'_>,
    probe: &CdnRangeProbe,
    start: u64,
    end_inclusive: u64,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
    build_fields: FBuild,
    check_meta: FMeta,
) -> Result<u64>
where
    FBuild: Fn(u32, u64, u64) -> Result<CdnFields>,
    FMeta: Fn(&CdnFields) -> Result<()>,
{
    let mut cursor = start;
    let mut emitted = 0u64;
    if cursor < probe.head_bytes.len() as u64 {
        let take_end = end_inclusive.min(probe.head_bytes.len() as u64 - 1);
        let slice = &probe.head_bytes[cursor as usize..=take_end as usize];
        sink.write_all(slice).await?;
        emitted += slice.len() as u64;
        cursor = take_end + 1;
    }
    if cursor > end_inclusive {
        sink.flush().await?;
        return Ok(emitted);
    }

    let wanted_cipher_end = ((end_inclusive | 15) + 1).min(probe.total_ciphertext_bytes) - 1;
    let mut session = client.async_session(http, clock);
    let slice_step = session.sleep_slice().max(Duration::from_millis(1));
    let mut window = PipelineWindow::new(cursor & !15, wanted_cipher_end);

    while cursor <= end_inclusive {
        window.dispatch_due_retries(cfg, &session);
        window.fill_window(client, cfg, &mut session, &build_fields)?;

        if window.in_flight_futs.is_empty()
            && window.pending.is_empty()
            && !window.ready.contains_key(&(cursor & !15))
        {
            anyhow::bail!("CDN range made no progress");
        }

        if !window.ready.contains_key(&(cursor & !15)) {
            let sleep_step = window
                .pending
                .iter()
                .map(|item| item.remaining)
                .min()
                .map(|min| min.min(slice_step));
            let before_ms = session.clock().monotonic_ms();
            match poll_pool_or_timer(&mut window.in_flight_futs, session.clock(), sleep_step).await
            {
                PoolEvent::Timer => {
                    let elapsed = Duration::from_millis(
                        session.clock().monotonic_ms().saturating_sub(before_ms),
                    );
                    window.advance_pending(sleep_step.unwrap().max(elapsed));
                }
                PoolEvent::Completed(completed) => {
                    if !window.pending.is_empty() {
                        let elapsed = Duration::from_millis(
                            session.clock().monotonic_ms().saturating_sub(before_ms),
                        );
                        window.advance_pending(elapsed);
                    }
                    let mut finished = Vec::with_capacity(completed.len());
                    for (done_idx, outcome) in completed.into_iter().rev() {
                        let job = window.in_flight_jobs.swap_remove(done_idx);
                        drop(window.in_flight_futs.swap_remove(done_idx));
                        finished.push((job, outcome));
                    }
                    finished.reverse();
                    for (job, outcome) in finished {
                        window.handle_outcome(
                            client,
                            cfg,
                            &mut session,
                            &build_fields,
                            job,
                            outcome,
                        );
                    }
                }
            }
        }

        while cursor <= end_inclusive {
            let cipher_start = cursor & !15;
            let Some(outcome) = window.ready.remove(&cipher_start) else {
                break;
            };
            let (seq, chunk_cipher_end, reply) = outcome?;
            check_meta(&reply)?;
            let (_, ct) = check_cdn_chunk_bounds(
                &reply,
                seq,
                cipher_start,
                chunk_cipher_end,
                cfg.ciphertext_limit,
                Some(probe.total_ciphertext_bytes),
                cfg.strict_seq,
            )?;
            let expected_len = chunk_cipher_end - cipher_start + 1;
            let plain = decrypt_aligned_slice(
                cfg.aes_key,
                ct,
                cipher_start,
                probe.total_ciphertext_bytes,
                probe.total_plaintext_bytes,
            )?;
            let plain_end = cipher_start + plain.len() as u64;
            let slice_from = (cursor - cipher_start) as usize;
            let slice_to = (end_inclusive + 1).min(plain_end) - cipher_start;
            let out = &plain[slice_from..slice_to as usize];
            ensure!(!out.is_empty(), "CDN range made no progress");
            sink.write_all(out).await?;
            emitted += out.len() as u64;
            cursor += out.len() as u64;
            if (ct.len() as u64) < expected_len && cursor <= end_inclusive {
                window.fall_back_sequential(cursor & !15);
                break;
            }
        }
    }
    sink.flush().await?;
    Ok(emitted)
}

fn range_rejection_error(path: &str, start: u64, end: u64, ret: i64) -> anyhow::Error {
    if start > 0 && !is_favorite_media_expired_code(ret) {
        return super::RangeUnsupported::new(format!(
            "CDN rejected range {start}..={end} on {path} with retcode {ret}"
        ))
        .into();
    }
    match ServiceRejected::check_wide(Service::CdnDownload, ret) {
        Ok(()) => anyhow::anyhow!("CDN range rejected with retcode {ret}"),
        Err(err) => err,
    }
}
