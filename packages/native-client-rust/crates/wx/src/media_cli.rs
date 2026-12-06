//! `wx messages media`: retrieve a message's attachment, or one chat-history item's.
use super::*;
use crate::wait::wait_resource;

/// Which attachment `wx messages media` retrieves: a message's, or one chat-history item's.
#[derive(Clone, Copy)]
pub struct MediaTarget<'a> {
    pub thread: &'a str,
    pub message: &'a str,
    pub item: Option<&'a str>,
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
    let quality = if quality == "full" {
        "original"
    } else {
        quality
    };
    // A chat-history item's attachment has its own routes under the message.
    let base = match item {
        Some(item) => format!("messages/{}/items/{}", encode(message), encode(item)),
        None => format!("messages/{}", encode(message)),
    };
    let list = r.get(&r.path(&format!("{base}/media"))?).await?;
    let items = list["items"].as_array().context("invalid media catalog")?;
    let mut candidates = items
        .iter()
        .filter(|a| {
            a["state"] == "available" && (quality == "best" || a["actualVariant"] == quality)
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|a| match a["actualVariant"].as_str() {
        Some("original") => 0,
        Some("standard" | "normal") => 1,
        Some("thumbnail") => 2,
        _ => 3,
    });
    let found = candidates.first().copied().cloned();
    let asset = if let Some(asset) = found {
        asset
    } else if cached_only {
        return Ok(json!({"state":"not_cached","quality":quality,"messageId":message}));
    } else {
        let job = r
            .post(
                &r.path(&format!("{base}/media-transfers"))?,
                json!({"messageId":message,"quality":quality}),
            )
            .await?;
        let job = wait_resource(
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
            return Ok(job);
        }
        let id = job["assetId"]
            .as_str()
            .context("completed transfer asset missing")?;
        r.get(&r.path(&format!("media/{}", encode(id)))?).await?
    };
    if let Some(path) = output {
        if asset["state"] != "available" {
            return Ok(asset);
        }
        let id = asset["id"].as_str().context("media identity missing")?;
        let response = r
            .response_with_timeout(
                reqwest::Method::GET,
                &r.path(&format!("media/{}/content", encode(id)))?,
                None,
                None,
                Duration::from_secs(3600),
            )
            .await?;
        private_media_output(
            &path,
            response,
            media_output_limit(asset["kind"].as_str()),
            asset["byteLength"].as_u64(),
            asset["sha256"].as_str(),
        )
        .await?;
        let mut asset = asset;
        asset["output"] = json!(path);
        return Ok(asset);
    }
    Ok(asset)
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
fn media_output_limit(kind: Option<&str>) -> usize {
    match kind {
        Some("file" | "video") => wechat_core::MAX_SOURCE_BYTES,
        _ => 128 * 1024 * 1024,
    }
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
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let expected = expected_bytes
        .filter(|n| *n > 0 && *n <= limit as u64)
        .context("invalid media size")?;
    let expected_sha256 = expected_sha256
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("invalid media digest")?;
    if response.content_length().is_some_and(|n| n != expected) {
        bail!("media integrity check failed");
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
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
    temp.persist_noclobber(path)
        .map_err(|_| anyhow::anyhow!("output already exists or cannot be installed"))?;
    wechat_platform::sync_dir(parent)?;
    Ok(())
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
