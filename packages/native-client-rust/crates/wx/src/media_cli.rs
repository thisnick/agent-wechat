//! `wx messages media` and shared single-item media retrieval helpers.
use super::*;
use crate::wait::wait_resource;
use wechat_api::contracts::NativeMediaAssets;
use wechat_core::{MediaAsset, MediaKind, MediaVariant};

/// Which attachment `wx messages media` retrieves: a message's, or one chat-history item's.
#[derive(Clone, Copy)]
pub struct MediaTarget<'a> {
    pub thread: &'a str,
    pub message: &'a str,
    pub item: Option<&'a str>,
}

/// Shared options for retrieving one media item from a `{base}/media` and
/// `{base}/media-transfers` resource pair (messages or favorites).
pub(crate) struct MediaRetrieveOptions<'a> {
    pub base: &'a str,
    pub quality: MediaVariant,
    pub transfer_body: Value,
    pub not_cached_payload: Value,
    pub output: Option<PathBuf>,
    pub cached_only: bool,
    pub detach: bool,
    pub wait: u64,
}

/// Parses a CLI `--quality` value into [`MediaVariant`] (`full` maps to `Original`).
pub(crate) fn parse_media_variant(quality: &str) -> Result<MediaVariant> {
    Ok(match quality {
        "best" => MediaVariant::Best,
        "thumbnail" => MediaVariant::Thumbnail,
        "standard" => MediaVariant::Standard,
        "original" | "full" => MediaVariant::Original,
        "normal" => MediaVariant::Normal,
        "encoded" => MediaVariant::Encoded,
        other => bail!("invalid quality: {other}"),
    })
}

pub async fn media(
    r: &Remote,
    target: MediaTarget<'_>,
    quality: &str,
    output: Option<PathBuf>,
    cached_only: bool,
    detach: bool,
    wait: u64,
) -> Result<Value> {
    let MediaTarget {
        thread,
        message,
        item,
    } = target;
    let record = r
        .get(&r.path(&format!("messages/{}", encode(message)))?)
        .await?;
    if record["threadId"] != thread {
        bail!("message does not belong to selected thread");
    }
    if item.is_none() {
        if let Some(history) = record.get("chatHistory") {
            bail!("{}", chat_history_item_hint(message, history));
        }
    }
    let variant = parse_media_variant(quality)?;
    let quality_str = if quality == "full" {
        "original"
    } else {
        quality
    };
    // A chat-history item's attachment has its own routes under the message.
    let base = match item {
        Some(item) => format!("messages/{}/items/{}", encode(message), encode(item)),
        None => format!("messages/{}", encode(message)),
    };
    retrieve_media_item(
        r,
        MediaRetrieveOptions {
            base: &base,
            quality: variant,
            transfer_body: json!({"messageId": message, "quality": variant}),
            not_cached_payload: json!({
                "state": "not_cached",
                "quality": quality_str,
                "messageId": message,
            }),
            output,
            cached_only,
            detach,
            wait,
        },
    )
    .await
}

/// Lists copies under `{base}/media`, reuses an already-available copy or starts
/// `{base}/media-transfers`, polls via `wait_resource`, and optionally streams
/// `/media/{assetId}/content` to `--output` with no-clobber and integrity checks.
pub(crate) async fn retrieve_media_item(
    r: &Remote,
    options: MediaRetrieveOptions<'_>,
) -> Result<Value> {
    let MediaRetrieveOptions {
        base,
        quality,
        transfer_body,
        not_cached_payload,
        output,
        cached_only,
        detach,
        wait,
    } = options;
    if let Some(path) = &output {
        downloads_cli::check_output_noclobber(path)?;
    }
    let list_raw = r.get(&r.path(&format!("{base}/media"))?).await?;
    let list: NativeMediaAssets =
        serde_json::from_value(list_raw).context("invalid media catalog")?;
    let mut candidates: Vec<&MediaAsset> = list
        .items
        .iter()
        .filter(|a| {
            a.state == "available"
                && (quality == MediaVariant::Best || a.actual_variant == Some(quality))
        })
        .collect();
    candidates.sort_by_key(|a| match a.actual_variant {
        Some(MediaVariant::Original) => 0,
        Some(MediaVariant::Standard | MediaVariant::Normal) => 1,
        Some(MediaVariant::Thumbnail) => 2,
        _ => 3,
    });
    let found = candidates.first().copied().cloned();
    let asset = if let Some(asset) = found {
        asset
    } else if cached_only {
        return Ok(not_cached_payload);
    } else {
        let job = r
            .post(&r.path(&format!("{base}/media-transfers"))?, transfer_body)
            .await?;
        let mut job = wait_resource(
            r,
            job,
            crate::wait::Polled::MediaJob,
            if detach { 0 } else { wait },
        )
        .await?;
        if !matches!(
            job["state"].as_str(),
            Some("succeeded" | "available" | "completed")
        ) {
            if !detach
                && matches!(job["state"].as_str(), Some("queued" | "running"))
                && job["clientInterrupted"] != true
            {
                job["clientWaitExpired"] = json!(true);
            }
            return Ok(job);
        }
        let id = job["assetId"]
            .as_str()
            .context("completed transfer asset missing")?;
        let raw_asset = r.get(&r.path(&format!("media/{}", encode(id)))?).await?;
        serde_json::from_value(raw_asset).context("invalid media asset")?
    };
    let mut value = serde_json::to_value(&asset)?;
    if let Some(path) = output {
        if asset.state != "available" {
            return Ok(value);
        }
        let response = r
            .response_with_timeout(
                reqwest::Method::GET,
                &r.path(&format!("media/{}/content", encode(&asset.id)))?,
                None,
                None,
                Duration::from_secs(3600),
            )
            .await?;
        private_media_output(
            &path,
            response,
            media_output_limit_for_kind(asset.kind) as usize,
            asset.byte_length,
            asset.sha256.as_deref(),
        )
        .await?;
        value["output"] = json!(path);
    }
    Ok(value)
}

/// Why `wx messages media` needs `--item` for a chat history, listing the items that have an
/// image, video or file.
fn chat_history_item_hint(message: &str, history: &Value) -> String {
    fn collect(items: &Value, out: &mut Vec<String>) {
        for item in items.as_array().into_iter().flatten() {
            let kind = item["kind"].as_str().unwrap_or_default();
            if matches!(kind, "image" | "video" | "file") {
                let mut line = format!("  {:<8} {kind}", item["id"].as_str().unwrap_or("?"));
                if let Some(title) = item["title"].as_str().filter(|_| kind == "file") {
                    line.push(' ');
                    line.push_str(title);
                }
                out.push(line);
            }
            collect(&item["items"], out);
        }
    }
    let mut lines = Vec::new();
    collect(&history["items"], &mut lines);
    if lines.is_empty() {
        return format!("{message} is a forwarded chat history with no images, videos or files.");
    }
    format!(
        "{message} is a forwarded chat history; its attachments belong to its items. Pass --item <ID>:\n{}\nSee wx messages get for the whole history.",
        lines.join("\n")
    )
}

/// Saved files and videos use the daemon's 512 MiB download ceiling; the
/// output writer streams to disk and still checks size and SHA-256.
pub(crate) fn media_output_limit_for_kind(kind: MediaKind) -> u64 {
    match kind {
        MediaKind::File | MediaKind::Video => wechat_core::MAX_SOURCE_BYTES as u64,
        MediaKind::Image | MediaKind::Voice | MediaKind::Sticker => 128 * 1024 * 1024,
    }
}

#[cfg(test)]
fn media_output_limit(kind: Option<&str>) -> usize {
    match kind {
        Some("file" | "video") => wechat_core::MAX_SOURCE_BYTES,
        _ => 128 * 1024 * 1024,
    }
}

/// Streams a verified media response into a private temporary file in `parent`,
/// checking byte length and SHA-256 while streaming (never buffering the file).
pub(crate) async fn stream_asset_to_tempfile(
    parent: &Path,
    response: reqwest::Response,
    limit: u64,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
) -> Result<(tempfile::NamedTempFile, u64)> {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let expected = expected_bytes
        .filter(|n| *n > 0 && *n <= limit)
        .context("invalid media size")?;
    let expected_sha256 = expected_sha256
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("invalid media digest")?;
    if response.content_length().is_some_and(|n| n != expected) {
        bail!("media integrity check failed");
    }
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-media-output-")?;
    let mut stream = response.bytes_stream();
    let mut hash = Sha256::new();
    let mut size = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        size = size
            .checked_add(chunk.len() as u64)
            .context("media size overflow")?;
        if size > expected {
            bail!("media integrity check failed");
        }
        hash.update(&chunk);
        temp.write_all(&chunk)?;
    }
    if size != expected || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected_sha256) {
        bail!("media integrity check failed");
    }
    temp.as_file().sync_all()?;
    Ok((temp, size))
}

/// Save a downloaded attachment to a new private file, checking its size and SHA-256 while it
/// streams; an existing file is never replaced.
pub(crate) async fn private_media_output(
    path: &Path,
    response: reqwest::Response,
    limit: usize,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
) -> Result<()> {
    let parent = downloads_cli::parent_dir(path);
    let (temp, _) = stream_asset_to_tempfile(
        parent,
        response,
        limit as u64,
        expected_bytes,
        expected_sha256,
    )
    .await?;
    downloads_cli::persist_tempfile_noclobber(temp, path, parent)
}

impl Remote {
    pub(crate) async fn upload(&self, bytes: Vec<u8>, name: &str) -> Result<Value> {
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(name.to_string())
            .mime_str("application/octet-stream")?;
        let response = self
            .http
            .post(self.base.join(&self.path("uploads")?)?)
            .bearer_auth(self.bearer_token())
            .timeout(std::time::Duration::from_secs(3600))
            .multipart(reqwest::multipart::Form::new().part("file", part))
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status();
            let value: Value = response.json().await.unwrap_or(Value::Null);
            bail!(
                "upload failed({status}): {}",
                value["error"]["code"].as_str().unwrap_or("request_failed")
            );
        }
        Ok(response.json().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_history_media_without_an_item_names_the_items_to_pass() {
        let history = json!({"items":[
            {"id":"0","kind":"text","text":"hi"},
            {"id":"1","kind":"image"},
            {"id":"2","kind":"chat_history","items":[{"id":"2_0","kind":"file","title":"q3.pdf"}]}]});
        assert_eq!(
            chat_history_item_hint("msg_1", &history),
            "msg_1 is a forwarded chat history; its attachments belong to its items. Pass --item <ID>:\n  1        image\n  2_0      file q3.pdf\nSee wx messages get for the whole history."
        );
        assert_eq!(
            chat_history_item_hint("msg_1", &json!({"items":[{"id":"0","kind":"text"}]})),
            "msg_1 is a forwarded chat history with no images, videos or files."
        );
    }

    #[test]
    fn media_output_limits_follow_download_ceilings_not_send_limits() {
        assert_eq!(
            media_output_limit(Some("file")),
            wechat_core::MAX_SOURCE_BYTES
        );
        // Matches wechat-protocol's incoming MAX_VIDEO_DOWNLOAD_BYTES.
        assert_eq!(media_output_limit(Some("video")), 536_870_912);
        for kind in [Some("image"), Some("voice"), Some("sticker"), None] {
            assert_eq!(media_output_limit(kind), 128 * 1024 * 1024);
        }
    }
}
