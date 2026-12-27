use super::*;

impl Core {
    pub(super) async fn prepare_favorite(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &mut ForwardPlan,
        idx: usize,
        receipts: &mut ForwardReceipts,
        cancel: &Arc<AtomicBool>,
    ) -> Result<RecordReady> {
        let fence = ForwardFence::of(plan);
        let ForwardStepPayload::AppMsg { favorite, .. } = &mut plan.steps[idx].payload else {
            bail!(codes::INVALID_FORWARD_OPERATION)
        };
        let note = favorite.take().context(codes::INVALID_FORWARD_OPERATION)?;
        match self
            .upload_note(account, &plan.request.destination, &fence, note, cancel)
            .await
        {
            Ok(wire) => self.save_card(account, id, plan, idx, wire).await,
            Err(_) if cancel.load(Ordering::SeqCst) => Ok(stop_record(
                receipts,
                idx,
                RecordStop::Cancelled,
                codes::CANCELLED.as_str(),
            )),
            Err(e)
                if self.stopping.load(Ordering::Acquire)
                    || codes::FORWARD_OPERATION_INTERRUPTED.is(&e) =>
            {
                Err(e)
            }
            Err(e) => Ok(stop_record(
                receipts,
                idx,
                RecordStop::Failed,
                ErrorCode::of(&e)
                    .unwrap_or(codes::FORWARD_MEDIA_UNAVAILABLE)
                    .as_str(),
            )),
        }
    }

    async fn upload_note(
        self: &Arc<Self>,
        account: &str,
        destination: &str,
        fence: &ForwardFence,
        mut note: favorite::NoteCard,
        cancel: &Arc<AtomicBool>,
    ) -> Result<String> {
        for part in &mut note.items {
            let Some(kind) = part.kind()? else { continue };
            self.check_forward_running(cancel)?;
            let core = self.clone();
            let (a, d, f) = (account.to_owned(), destination.to_owned(), fence.clone());
            let (id, hash, item, name) = (
                note.id,
                note.version_hash.clone(),
                part.data_id.clone(),
                part.name().to_owned(),
            );
            let flag = cancel.clone();
            let guard = self.lock_account(account).await?;
            let uploads = blocking(move || {
                core.forward_state(&a, &f)?;
                let row = core
                    .profile_reader_owned(&a)?
                    .favorite_item(id)?
                    .context(codes::FAVORITE_NOT_FOUND)?;
                ensure!(
                    digest(row.content.as_bytes()) == hash,
                    codes::MEDIA_SOURCE_CHANGED
                );
                let asset = core
                    .favorite_item_assets(&a, id, &item)?
                    .into_iter()
                    .find(|v| v.variant == MediaVariant::Original && v.state == "available")
                    .context(codes::FORWARD_MEDIA_UNAVAILABLE)?;
                let (bytes, wxgf) = read_record_original(&core, &a, &asset)?;
                drop(guard);
                core.check_forward_running(&flag)?;
                let preview = if wxgf && kind == MediaKind::Image {
                    Some(wechat_media::wxgf_preview(&bytes)?.bytes)
                } else {
                    None
                };
                let thumb = record_thumbnail(kind, preview.as_deref().unwrap_or(&bytes), || {
                    core.check_forward_running(&flag)
                })?;
                prepare_record_uploads(kind, &name, &d, &bytes, thumb.as_deref())
            })
            .await?;
            part.verify_digest(&uploads.data.md5)?;
            self.check_forward_running(cancel)?;
            let ItemCopy::Copied(copies) = self
                .upload_record_item(account, fence, uploads, cancel)
                .await?
            else {
                bail!(codes::FORWARD_MEDIA_UNAVAILABLE)
            };
            part.attach(&copies.0, copies.1.as_ref())?;
        }
        note.wire(&fence.own)
    }
}
