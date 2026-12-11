//! Pure range planning, prefix probing, and streaming sinks for WeChat Channels videos
//! shared across Chat messages, Moments posts, and Favorites.
use super::CachedChannelsSource;
use crate::moments_media::{
    etag_matches, parse_byte_range_u64, parse_open_byte_range_u64, MomentMediaRangeRequest,
};
use anyhow::{bail, Result};
use std::io::Write;
use std::sync::Arc;
use wechat_error::codes;
use wechat_media::channels::CHANNELS_PREFIX_BYTES;
use wechat_protocol::media::{
    channels_box_type, stream_channels_video_range_async, ChannelsDownloadFacts, ChannelsRangeHead,
    ChannelsRangeSink,
};
use wechat_protocol::transport::{HttpTransport, TransportFuture};
use wechat_protocol::CdnHttpStatus;

/// Bounded in-flight chunks per active streaming HTTP response (`4 * <= 256 KiB <= 1 MiB`).
const STREAM_CHANNEL_CAPACITY: usize = 4;
/// Maximum bytes skipped when slicing an upstream `200 OK` fallback into a `206` range.
const MAX_200_FALLBACK_SKIP_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn channels_etag(object_id: u64, total_bytes: Option<u64>) -> String {
    match total_bytes {
        Some(total) => format!("\"channels-{object_id}-{total}\""),
        None => format!("\"channels-{object_id}\""),
    }
}

pub(super) fn is_retryable_cached_source_error(error: &anyhow::Error) -> bool {
    CdnHttpStatus::find(error).is_some() || codes::CHANNELS_DOWNLOAD_FAILED.is_in(error)
}

#[derive(Debug)]
struct StreamStop;
impl std::fmt::Display for StreamStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stream_stop")
    }
}
impl std::error::Error for StreamStop {}

pub(super) struct ProbedChannelsPrefix {
    pub(super) total_bytes: Option<u64>,
    pub(super) content_type: String,
    pub(super) prefix: Arc<[u8]>,
}

struct PrefixProbeSink {
    head: Option<ChannelsRangeHead>,
    bytes: Vec<u8>,
    stopped_early: bool,
}

impl ChannelsRangeSink for PrefixProbeSink {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        self.head = Some(head);
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        let remaining = CHANNELS_PREFIX_BYTES.saturating_sub(self.bytes.len());
        let overflow = bytes.len() > remaining;
        let take = bytes.len().min(remaining);
        self.bytes.extend_from_slice(&bytes[..take]);
        let known_longer_200 = self.head.as_ref().is_some_and(|head| {
            head.status == 200
                && head
                    .content_length
                    .is_some_and(|len| len > CHANNELS_PREFIX_BYTES as u64)
        });
        if overflow || (self.bytes.len() >= CHANNELS_PREFIX_BYTES && known_longer_200) {
            self.stopped_early = true;
            return Box::pin(std::future::ready(Err(StreamStop.into())));
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

/// Sink that streams a complete decoded Channels video directly into a writer in O(1) RAM
/// while enforcing a size cap and reporting download progress.
struct WriterDownloadSink<'w, 'p> {
    output: &'w mut (dyn Write + Send),
    progress: &'p (dyn Fn(u64, Option<u64>) -> Result<()> + Sync),
    max_bytes: u64,
    content_length: Option<u64>,
    content_type: Option<String>,
    received: u64,
    decoded_head: Vec<u8>,
}

impl ChannelsRangeSink for WriterDownloadSink<'_, '_> {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        if let Some(len) = head.content_length {
            if len > self.max_bytes {
                return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                    codes::CHANNELS_MEDIA_TOO_LARGE
                ))));
            }
        }
        self.content_length = head.content_length;
        self.content_type = Some(head.content_type);
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        let next = self.received.saturating_add(bytes.len() as u64);
        if next > self.max_bytes {
            return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                codes::CHANNELS_MEDIA_TOO_LARGE
            ))));
        }
        if self.decoded_head.len() < 16 {
            let need = 16 - self.decoded_head.len();
            self.decoded_head
                .extend_from_slice(&bytes[..bytes.len().min(need)]);
        }
        if let Err(error) = self.output.write_all(&bytes) {
            return Box::pin(std::future::ready(Err(error.into())));
        }
        self.received = next;
        let result = (self.progress)(self.received, self.content_length);
        Box::pin(std::future::ready(result))
    }
}

/// Stream a complete resolved Channels video through `stream_channels_video_range_async`
/// directly into `output` in O(1) RAM, enforcing `max_bytes` and reporting `progress`.
pub(crate) async fn download_channels_media_to_writer(
    media: &wechat_protocol::ChannelsMedia,
    max_bytes: u64,
    http: &dyn HttpTransport,
    progress: &(dyn Fn(u64, Option<u64>) -> Result<()> + Sync),
    output: &mut (dyn Write + Send),
) -> Result<ChannelsDownloadFacts> {
    let mut sink = WriterDownloadSink {
        output,
        progress,
        max_bytes,
        content_length: None,
        content_type: None,
        received: 0,
        decoded_head: Vec::new(),
    };
    stream_channels_video_range_async(media, None, http, &mut sink).await?;
    if sink.received == 0 {
        bail!(codes::CHANNELS_DOWNLOAD_FAILED);
    }
    Ok(ChannelsDownloadFacts {
        advertised_bytes: media.file_size,
        advertised_cdn_bytes: media.cdn_file_size,
        content_length: sink.content_length,
        received_bytes: sink.received,
        content_type: sink.content_type,
        encoded_box: None,
        decoded_box: channels_box_type(&sink.decoded_head),
    })
}

#[derive(Default)]
pub(super) struct UpstreamStreamSpec {
    pub(super) upstream_range: Option<(u64, Option<u64>)>,
    pub(super) prepend: Option<Vec<u8>>,
    pub(super) slice_if_200: Option<(u64, Option<u64>)>,
}

struct MpscRangeSink {
    head_tx: Option<tokio::sync::oneshot::Sender<Result<ChannelsRangeHead>>>,
    chunk_tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
    prepend: Option<Vec<u8>>,
    slice_if_200: Option<(u64, Option<u64>)>,
    skip_remaining: u64,
    take_remaining: Option<u64>,
}

impl ChannelsRangeSink for MpscRangeSink {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        if head.status == 200 {
            if let Some((skip, take_opt)) = self.slice_if_200 {
                if skip > MAX_200_FALLBACK_SKIP_BYTES {
                    // Retrying MMTLS resolution will not make an upstream `200 OK`
                    // fallback sliceable past the skip cap, so avoid `RetryFresh`.
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                        codes::MOMENTS_MEDIA_DOWNLOAD_FAILED
                    ))));
                }
                let Some(cl) = head.content_length else {
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(
                        codes::MOMENTS_MEDIA_DOWNLOAD_FAILED
                    ))));
                };
                if cl <= skip {
                    let code = if self.prepend.is_some() {
                        codes::CHANNELS_DOWNLOAD_FAILED
                    } else {
                        codes::CHANNELS_RANGE_NOT_SATISFIABLE
                    };
                    return Box::pin(std::future::ready(Err(anyhow::anyhow!(code))));
                }
                let available = cl - skip;
                self.skip_remaining = skip;
                self.take_remaining = Some(take_opt.map_or(available, |take| take.min(available)));
            }
        }
        if let Some(prefix_bytes) = self.prepend.take() {
            if !prefix_bytes.is_empty() && self.chunk_tx.try_send(Ok(prefix_bytes)).is_err() {
                return Box::pin(std::future::ready(Err(StreamStop.into())));
            }
        }
        if let Some(tx) = self.head_tx.take() {
            let _ = tx.send(Ok(head));
        }
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, mut bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            if self.skip_remaining > 0 {
                let drop_len = usize::try_from(self.skip_remaining)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len());
                self.skip_remaining -= drop_len as u64;
                if drop_len == bytes.len() {
                    return Ok(());
                }
                bytes.drain(..drop_len);
            }
            if let Some(rem) = self.take_remaining.as_mut() {
                if *rem == 0 {
                    return Err(StreamStop.into());
                }
                if bytes.len() as u64 > *rem {
                    bytes.truncate(*rem as usize);
                }
                *rem -= bytes.len() as u64;
                if bytes.is_empty() {
                    return Err(StreamStop.into());
                }
            }
            self.chunk_tx
                .send(Ok(bytes))
                .await
                .map_err(|_| anyhow::Error::new(StreamStop))?;
            if self.take_remaining == Some(0) {
                return Err(StreamStop.into());
            }
            Ok(())
        })
    }
}

pub(super) async fn probe_channels_prefix(
    media: &wechat_protocol::ChannelsMedia,
    http: &dyn HttpTransport,
) -> Result<ProbedChannelsPrefix> {
    let mut sink = PrefixProbeSink {
        head: None,
        bytes: Vec::new(),
        stopped_early: false,
    };
    let end = (CHANNELS_PREFIX_BYTES as u64).saturating_sub(1);
    match stream_channels_video_range_async(media, Some((0, Some(end))), http, &mut sink).await {
        Ok(_) => {}
        Err(error) if error.downcast_ref::<StreamStop>().is_some() => {}
        Err(error) => return Err(error),
    }
    let head = sink
        .head
        .ok_or_else(|| anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED))?;
    if head.start != 0 || sink.bytes.is_empty() {
        bail!(codes::CHANNELS_DOWNLOAD_FAILED);
    }
    let total_bytes = head
        .total_bytes
        .or_else(|| {
            (head.status == 200)
                .then_some(head.content_length)
                .flatten()
        })
        .or_else(|| (!sink.stopped_early && head.status == 200).then_some(sink.bytes.len() as u64))
        .filter(|&n| n > 0);
    Ok(ProbedChannelsPrefix {
        total_bytes,
        content_type: head.content_type,
        prefix: Arc::from(sink.bytes),
    })
}

pub(super) async fn open_channels_upstream_stream(
    media: Arc<wechat_protocol::ChannelsMedia>,
    http: Arc<dyn HttpTransport>,
    spec: UpstreamStreamSpec,
) -> Result<(
    ChannelsRangeHead,
    tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
)> {
    let (head_tx, head_rx) = tokio::sync::oneshot::channel();
    let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let UpstreamStreamSpec {
        upstream_range,
        prepend,
        slice_if_200,
    } = spec;
    tokio::spawn(async move {
        let mut sink = MpscRangeSink {
            head_tx: Some(head_tx),
            chunk_tx: chunk_tx.clone(),
            prepend,
            slice_if_200,
            skip_remaining: 0,
            take_remaining: None,
        };
        let outcome =
            stream_channels_video_range_async(&media, upstream_range, &*http, &mut sink).await;
        match outcome {
            Ok(_) => {
                if let Some(tx) = sink.head_tx.take() {
                    let _ = tx.send(Err(anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED)));
                } else if (sink.skip_remaining > 0
                    || sink.take_remaining.is_some_and(|rem| rem > 0))
                    && !chunk_tx.is_closed()
                {
                    let _ = chunk_tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "upstream stream ended before requested range completed",
                        )))
                        .await;
                }
            }
            Err(error) if error.downcast_ref::<StreamStop>().is_some() => {}
            Err(error) => {
                if let Some(tx) = sink.head_tx.take() {
                    let _ = tx.send(Err(error));
                } else if !chunk_tx.is_closed() {
                    let _ = chunk_tx
                        .send(Err(std::io::Error::other(error.to_string())))
                        .await;
                }
            }
        }
    });
    let head = head_rx
        .await
        .map_err(|_| anyhow::anyhow!(codes::CHANNELS_DOWNLOAD_FAILED))??;
    Ok((head, chunk_rx))
}

pub(super) enum PlannedChannelsStream {
    NotModified {
        etag: String,
    },
    RangeNotSatisfiable {
        total_bytes: u64,
        etag: String,
    },
    Immediate {
        range: Option<(u64, u64)>,
        total_bytes: Option<u64>,
        body: Option<Vec<u8>>,
        etag: String,
        content_type: String,
    },
    Stream {
        client_range: Option<(u64, Option<u64>)>,
        spec: UpstreamStreamSpec,
        etag: String,
    },
}

fn plan_bounded_range(
    start: u64,
    end: u64,
    total_bytes: Option<u64>,
    source: &CachedChannelsSource,
    etag: String,
) -> PlannedChannelsStream {
    let prefix_len = source.prefix.len() as u64;
    if end < prefix_len {
        return PlannedChannelsStream::Immediate {
            range: Some((start, end)),
            total_bytes,
            body: Some(source.prefix[start as usize..=end as usize].to_vec()),
            etag,
            content_type: source.content_type.clone(),
        };
    }
    let (upstream_start, prepend) = if start < prefix_len {
        (prefix_len, Some(source.prefix[start as usize..].to_vec()))
    } else {
        (start, None)
    };
    let take = end - upstream_start + 1;
    PlannedChannelsStream::Stream {
        client_range: Some((start, Some(end))),
        spec: UpstreamStreamSpec {
            upstream_range: Some((upstream_start, Some(end))),
            prepend,
            slice_if_200: Some((upstream_start, Some(take))),
        },
        etag,
    }
}

pub(super) fn resolve_final_range(
    client_range: Option<(u64, Option<u64>)>,
    head: &ChannelsRangeHead,
) -> Result<Option<(u64, u64)>> {
    let valid = |start: u64, end: u64| {
        end.checked_sub(start)
            .and_then(|d| d.checked_add(1))
            .map(|_| (start, end))
            .ok_or_else(|| anyhow::anyhow!(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED))
    };
    match client_range {
        Some((client_start, Some(client_end))) => {
            let actual_end = head.end.map_or(client_end, |end| end.min(client_end));
            Ok(Some(valid(client_start, actual_end)?))
        }
        Some((client_start, None)) => {
            let actual_end = head
                .end
                .or_else(|| (head.status == 206).then_some(head.start))
                .ok_or_else(|| anyhow::anyhow!(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED))?;
            Ok(Some(valid(client_start, actual_end)?))
        }
        None => Ok(None),
    }
}

pub(super) fn plan_channels_stream(
    object_id: u64,
    source: &CachedChannelsSource,
    request: &MomentMediaRangeRequest,
) -> PlannedChannelsStream {
    let etag = channels_etag(object_id, source.total_bytes);
    if request
        .if_none_match
        .as_deref()
        .is_some_and(|header| etag_matches(header, &etag))
    {
        return PlannedChannelsStream::NotModified { etag };
    }
    let use_range = request.range.is_some()
        && request
            .if_range
            .as_deref()
            .is_none_or(|value| value.trim() == etag);
    let prefix_len = source.prefix.len() as u64;
    if !use_range {
        if request.head_only {
            return PlannedChannelsStream::Immediate {
                range: None,
                total_bytes: source.total_bytes,
                body: None,
                etag,
                content_type: source.content_type.clone(),
            };
        }
        if let Some(total) = source.total_bytes.filter(|&total| total <= prefix_len) {
            return PlannedChannelsStream::Immediate {
                range: None,
                total_bytes: Some(total),
                body: Some(source.prefix[..total as usize].to_vec()),
                etag,
                content_type: source.content_type.clone(),
            };
        }
        return PlannedChannelsStream::Stream {
            client_range: None,
            spec: UpstreamStreamSpec::default(),
            etag,
        };
    }
    let raw_range = request.range.as_deref().unwrap_or_default();
    if let Some(total) = source.total_bytes {
        let Some((start, end)) = parse_byte_range_u64(raw_range, total) else {
            return PlannedChannelsStream::RangeNotSatisfiable {
                total_bytes: total,
                etag,
            };
        };
        if request.head_only {
            return PlannedChannelsStream::Immediate {
                range: Some((start, end)),
                total_bytes: Some(total),
                body: None,
                etag,
                content_type: source.content_type.clone(),
            };
        }
        return plan_bounded_range(start, end, Some(total), source, etag);
    }
    if request.head_only {
        return PlannedChannelsStream::Immediate {
            range: None,
            total_bytes: None,
            body: None,
            etag,
            content_type: source.content_type.clone(),
        };
    }
    let Some((start, end_opt)) = parse_open_byte_range_u64(raw_range) else {
        return PlannedChannelsStream::Stream {
            client_range: None,
            spec: UpstreamStreamSpec::default(),
            etag,
        };
    };
    if let Some(end) = end_opt {
        if end
            .checked_sub(start)
            .and_then(|d| d.checked_add(1))
            .is_none()
        {
            return PlannedChannelsStream::Stream {
                client_range: None,
                spec: UpstreamStreamSpec::default(),
                etag,
            };
        }
        return plan_bounded_range(start, end, None, source, etag);
    }
    let (upstream_start, prepend) = if start < prefix_len {
        (prefix_len, Some(source.prefix[start as usize..].to_vec()))
    } else {
        (start, None)
    };
    PlannedChannelsStream::Stream {
        client_range: Some((start, None)),
        spec: UpstreamStreamSpec {
            upstream_range: Some((upstream_start, None)),
            prepend,
            slice_if_200: Some((upstream_start, None)),
        },
        etag,
    }
}
