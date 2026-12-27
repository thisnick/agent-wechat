//! Admission of single outgoing media sends, resolving any quoted message on a read view.
use super::*;
use wechat_protocol::media_send::{MediaGroup, MediaQuote};

enum PreparedMediaSend {
    Replay(MediaJob),
    Ready(CheckedMediaSend),
}

impl Core {
    fn prepare_media_send(
        &self,
        account: &str,
        key: &str,
        request: MediaSendRequest,
    ) -> Result<PreparedMediaSend> {
        ensure!(
            request.kind == MediaKind::Video || request.video_quality.is_none(),
            codes::INVALID_VIDEO_QUALITY
        );
        self.admit_send_key(account, key)?;
        let checked = self.check_media_send(account, request)?;
        let job_key = format!("send:{key}");
        if let Some(row) = self
            .store
            .find_media_job(account, &job_key, &checked.hash)?
        {
            return Ok(PreparedMediaSend::Replay(public_job(account, &row)));
        }
        Ok(PreparedMediaSend::Ready(checked))
    }

    fn commit_media_send(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        checked: CheckedMediaSend,
        media_group: Option<MediaGroup>,
        media_quote: Option<MediaQuote>,
    ) -> Result<MediaJob> {
        let CheckedMediaSend {
            request,
            primary_bytes,
            hash,
        } = checked;
        let job_key = format!("send:{key}");
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let mut plan = SendPlan {
            request: request.sealed(),
            client_id: format!("aw_{}", uuid::Uuid::new_v4().simple()),
            created_at: u32::try_from(self.now_unix())
                .map_err(|_| anyhow::anyhow!("clock out of range"))?,
            material: None,
            reservation: None,
            file_upload_progress_id: None,
            uploaded_file: None,
            uploaded_image: None,
            image_variant_sizing: ImageVariantSizing::default(),
            uploaded_video: None,
            prepared_video_thumbnail_source_id: None,
            prepared_video_source_id: None,
            original_video_material: None,
            voice: vec![],
            reuse_completed_upload: None,
            media_group,
            media_quote,
        };
        initialize_file_upload_ids(&mut plan, primary_bytes as usize)?;
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let (row, new) = self.store.create_media_job(
            account,
            &id,
            &job_key,
            &hash,
            "send",
            &json!({"threadId":request.thread_id,"sourceId":request.source_id,"completedBytes":0}),
            &payload,
        )?;
        if new {
            self.spawn_media_worker(account, &row.id);
        }
        Ok(public_job(account, &row))
    }

    /// Queue one outgoing media send. An identical idempotency key replays the
    /// original job before touching the profile; new quoted sends resolve their
    /// reference on a read view so concurrent profile writes do not conflict.
    pub async fn send_media(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MediaSendRequest,
    ) -> Result<MediaJob> {
        if request.quote.is_none() {
            let (core, owned_account, owned_key) =
                (self.clone(), account.to_owned(), key.to_owned());
            return crate::blocking(move || {
                core.send_media_in_group(&owned_account, &owned_key, request, None, None)
            })
            .await;
        }
        let (core, owned_account, owned_key) = (self.clone(), account.to_owned(), key.to_owned());
        let checked = match crate::blocking(move || {
            core.prepare_media_send(&owned_account, &owned_key, request)
        })
        .await?
        {
            PreparedMediaSend::Replay(job) => return Ok(job),
            PreparedMediaSend::Ready(checked) => checked,
        };
        let reference = checked
            .request
            .quote
            .clone()
            .context(codes::INVALID_QUOTE_REFERENCE)?;
        let owned_account = account.to_owned();
        let thread_id = checked.request.thread_id.clone();
        let allow_partial = checked.request.kind != MediaKind::Voice;
        let media_quote = self
            .read(account, move |view| {
                view.resolve_media_quote(&owned_account, &thread_id, &reference, allow_partial)
            })
            .await?;
        let (core, owned_account, owned_key) = (self.clone(), account.to_owned(), key.to_owned());
        crate::blocking(move || {
            core.admit_send_key(&owned_account, &owned_key)?;
            core.commit_media_send(&owned_account, &owned_key, checked, None, Some(media_quote))
        })
        .await
    }

    /// Queue one unquoted send synchronously while the caller already holds
    /// the account lock (used by forwards).
    pub(crate) fn send_media_unquoted(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MediaSendRequest,
    ) -> Result<MediaJob> {
        self.send_media_in_group(account, key, request, None, None)
    }

    /// Queue one send synchronously when no profile lookup is needed (unquoted
    /// forwards and child items of a batch carrying a pre-resolved quote).
    pub(crate) fn send_media_in_group(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MediaSendRequest,
        media_group: Option<MediaGroup>,
        pre_resolved_quote: Option<MediaQuote>,
    ) -> Result<MediaJob> {
        ensure!(request.quote.is_none(), codes::INVALID_QUOTE_REFERENCE);
        let checked = match self.prepare_media_send(account, key, request)? {
            PreparedMediaSend::Replay(job) => return Ok(job),
            PreparedMediaSend::Ready(checked) => checked,
        };
        self.commit_media_send(account, key, checked, media_group, pre_resolved_quote)
    }
}
