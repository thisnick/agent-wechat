//! `wx messages send <chat> --image a.jpg --video b.mp4 --image c.png [--as-set]`: two or more
//! images and videos go out as one batch (`kind: "media_batch"`), one after another in the order
//! given; with `--as-set` WeChat shows them together as one set. Like other sends it keeps a local
//! receipt: a retry with the same key reuses the uploads already made and never sends twice.
use super::*;
use crate::client_actions::{read_send_source, receipt, wait_resource, write_replace};
use sha2::{Digest, Sha256};
use wechat_core::{
    MediaBatchItem, MediaBatchSendKind, MediaBatchSendRequest, MediaKind, VideoSendQuality,
};

/// Most files one batch sends, as the daemon accepts.
const MAX_ITEMS: usize = 99;
/// Fewest files sent as a set.
const MIN_SET_ITEMS: usize = 3;

/// The images and videos of one `wx messages send`.
pub(crate) struct MediaBatchSend {
    pub(crate) thread: String,
    /// Each file with its kind, in command-line order.
    pub(crate) items: Vec<(MediaKind, PathBuf)>,
    pub(crate) as_set: bool,
    /// `--image-quality`, for every image.
    pub(crate) image_quality: Option<String>,
    /// `--video-quality`, for every video.
    pub(crate) video_quality: Option<String>,
    /// Reply reference attached to the first item only.
    pub(crate) quote: Option<wechat_core::QuoteSendReference>,
    pub(crate) key: Option<String>,
}

/// A file's send kind as the receipt and size limit name it.
fn kind_name(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Video {
        "video"
    } else {
        "image"
    }
}

/// Compute the receipt identity digest for one media-batch send. Unquoted sends omit
/// `"quote"` so existing receipts keep their historical digest; quoted sends bind the target.
fn batch_identity_hash(
    as_set: bool,
    video_quality: VideoSendQuality,
    image_quality: Option<wechat_core::ImageSendQuality>,
    items: &[(MediaKind, PathBuf)],
    hashes: &[String],
    quote: Option<&wechat_core::QuoteSendReference>,
) -> Result<String> {
    let mut identity = json!({
        "asSet": as_set,
        "videoQuality": video_quality,
        "imageQuality": image_quality,
        "items": items.iter().zip(hashes)
            .map(|((kind, _), sha256)| json!([kind_name(*kind), sha256]))
            .collect::<Vec<_>>(),
    });
    if let Some(quote) = quote {
        identity["quote"] = serde_json::to_value(quote)?;
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity)?)
    ))
}

/// Read one file and return its SHA-256, checking it against the limit for its kind.
fn file_sha256(kind: MediaKind, path: &std::path::Path) -> Result<String> {
    let (bytes, _) = read_send_source(kind_name(kind), path)?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

impl MediaBatchSend {
    /// Upload the files not yet uploaded under this key, then submit the batch once, or return
    /// the earlier batch when the receipt already names one. The flag says whether the daemon
    /// replayed an earlier send.
    pub(crate) async fn run(
        self,
        r: &Remote,
        config: &settings::File,
        detach: bool,
        wait: u64,
    ) -> Result<(Value, bool)> {
        let count = self.items.len();
        if self.as_set && count < MIN_SET_ITEMS {
            bail!("--as-set needs at least {MIN_SET_ITEMS} --image or --video files");
        }
        if count > MAX_ITEMS {
            bail!("send at most {MAX_ITEMS} images and videos at once");
        }
        let video_quality: VideoSendQuality = match self.video_quality.as_deref() {
            Some("original") => VideoSendQuality::Original,
            _ => VideoSendQuality::Normal,
        };
        // `standard` is the same request as leaving the option out, as for one image.
        let image_quality = self
            .image_quality
            .filter(|quality| quality == "original")
            .map(|_| wechat_core::ImageSendQuality::Original);
        // Hash every file before anything is uploaded, so a changed file is caught by the
        // receipt. Each file is read again when it is uploaded.
        let hashes = self
            .items
            .iter()
            .map(|(kind, path)| file_sha256(*kind, path))
            .collect::<Result<Vec<_>>>()?;
        let hash = batch_identity_hash(
            self.as_set,
            video_quality,
            image_quality,
            &self.items,
            &hashes,
            self.quote.as_ref(),
        )?;
        let key = self.key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let (path, mut saved) = receipt(config, r, &self.thread, "media_batch", &hash, &key, None)?;
        eprintln!("Submission receipt: {}", path.display());
        if saved["resourceId"].is_string() {
            let by_key = query(r.path("sends/by-idempotency-key")?, &[("key", Some(key))]);
            let mut value = r.get(&by_key).await?;
            value["receiptPath"] = json!(path);
            return Ok((value, true));
        }
        let mut source_ids: Vec<Option<String>> =
            serde_json::from_value(saved["sourceIds"].clone()).unwrap_or_default();
        source_ids.resize(count, None);
        for (index, ((kind, file), sha256)) in self.items.iter().zip(&hashes).enumerate() {
            if source_ids[index].is_some() {
                continue;
            }
            let (bytes, name) = read_send_source(kind_name(*kind), file)?;
            if format!("{:x}", Sha256::digest(&bytes)) != *sha256 {
                bail!("{} changed while it was being sent", file.display());
            }
            let source = r.upload(bytes, &name).await?;
            let id = source["id"].as_str().context("upload identity missing")?;
            source_ids[index] = Some(id.to_owned());
            saved["sourceIds"] = json!(source_ids);
            write_replace(&path, &saved)?;
        }
        let request = MediaBatchSendRequest {
            kind: MediaBatchSendKind::MediaBatch,
            thread_id: self.thread,
            as_set: Some(self.as_set),
            quote: self.quote,
            items: self
                .items
                .iter()
                .zip(source_ids)
                .map(|((kind, _), source_id)| MediaBatchItem {
                    kind: *kind,
                    source_id: source_id.unwrap_or_default(),
                    standard_source_id: None,
                    thumbnail_source_id: None,
                    play_seconds: None,
                    video_quality: (*kind == MediaKind::Video).then_some(video_quality),
                    image_quality: image_quality.filter(|_| *kind == MediaKind::Image),
                })
                .collect(),
        };
        let result = r
            .request(
                reqwest::Method::POST,
                &r.path("sends")?,
                Some(serde_json::to_value(&request)?),
                Some(&key),
            )
            .await
            .with_context(|| {
                format!(
                    "submission response unavailable; inspect original receipt {}",
                    path.display()
                )
            })?;
        saved["resourceId"] = result["id"].clone();
        saved["state"] = json!("accepted_by_daemon");
        write_replace(&path, &saved)?;
        let wait = if detach { 0 } else { wait };
        let mut result = wait_resource(r, result, crate::wait::Polled::MediaJob, wait).await?;
        result["receiptPath"] = json!(path);
        Ok((result, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_identity_hash_preserves_unquoted_digest_and_binds_quote() {
        let items = vec![
            (MediaKind::Image, PathBuf::from("a.jpg")),
            (MediaKind::Video, PathBuf::from("b.mp4")),
        ];
        let hashes = vec!["aaa".to_owned(), "bbb".to_owned()];

        let legacy_identity = json!({
            "asSet": false,
            "videoQuality": VideoSendQuality::Normal,
            "imageQuality": Option::<wechat_core::ImageSendQuality>::None,
            "items": [["image", "aaa"], ["video", "bbb"]],
        });
        let expected_legacy = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&legacy_identity).unwrap())
        );

        let unquoted =
            batch_identity_hash(false, VideoSendQuality::Normal, None, &items, &hashes, None)
                .unwrap();
        assert_eq!(unquoted, expected_legacy);

        let q1 = wechat_core::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: Some("1001".into()),
            partial: None,
        };
        let q2 = wechat_core::QuoteSendReference {
            message_id: Some("msg_2".into()),
            server_id: Some("1002".into()),
            partial: None,
        };
        let q_msg_only = wechat_core::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: None,
            partial: None,
        };
        let q_srv_only = wechat_core::QuoteSendReference {
            message_id: None,
            server_id: Some("1001".into()),
            partial: None,
        };
        let quoted_1 = batch_identity_hash(
            false,
            VideoSendQuality::Normal,
            None,
            &items,
            &hashes,
            Some(&q1),
        )
        .unwrap();
        let legacy_quoted = json!({
            "asSet": false,
            "videoQuality": VideoSendQuality::Normal,
            "imageQuality": Option::<wechat_core::ImageSendQuality>::None,
            "items": [["image", "aaa"], ["video", "bbb"]],
            "quote": {"messageId": "msg_1", "serverId": "1001"},
        });
        let expected_quoted = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&legacy_quoted).unwrap())
        );
        assert_eq!(
            expected_quoted,
            "5aa99df3f7257028bafb4c55ffdbcd996aacf1e2f2ff8b51a76fc6115237b241"
        );
        assert_eq!(quoted_1, expected_quoted);

        let quoted_2 = batch_identity_hash(
            false,
            VideoSendQuality::Normal,
            None,
            &items,
            &hashes,
            Some(&q2),
        )
        .unwrap();
        let quoted_msg = batch_identity_hash(
            false,
            VideoSendQuality::Normal,
            None,
            &items,
            &hashes,
            Some(&q_msg_only),
        )
        .unwrap();
        let quoted_srv = batch_identity_hash(
            false,
            VideoSendQuality::Normal,
            None,
            &items,
            &hashes,
            Some(&q_srv_only),
        )
        .unwrap();
        let expected_msg = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "asSet": false,
                    "videoQuality": VideoSendQuality::Normal,
                    "imageQuality": Option::<wechat_core::ImageSendQuality>::None,
                    "items": [["image", "aaa"], ["video", "bbb"]],
                    "quote": {"messageId": "msg_1"},
                }))
                .unwrap()
            )
        );
        let expected_srv = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "asSet": false,
                    "videoQuality": VideoSendQuality::Normal,
                    "imageQuality": Option::<wechat_core::ImageSendQuality>::None,
                    "items": [["image", "aaa"], ["video", "bbb"]],
                    "quote": {"serverId": "1001"},
                }))
                .unwrap()
            )
        );
        assert_eq!(quoted_msg, expected_msg);
        assert_eq!(quoted_srv, expected_srv);
        assert_ne!(quoted_1, unquoted);
        assert_ne!(quoted_1, quoted_2);
        assert_ne!(quoted_msg, quoted_1);
        assert_ne!(quoted_srv, quoted_1);
        assert_ne!(quoted_msg, quoted_srv);
    }
}
