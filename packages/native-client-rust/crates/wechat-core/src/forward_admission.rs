//! Validate forward sources and start one worker for each newly admitted operation.
use super::*;

pub(crate) enum ForwardInput {
    Messages(MessageForwardRequest),
    Favorite { id: u32, destination: String },
}
impl From<MessageForwardRequest> for ForwardInput {
    fn from(request: MessageForwardRequest) -> Self {
        Self::Messages(request)
    }
}

impl ForwardInput {
    pub(super) fn validate(&self, allow_media: bool) -> Result<()> {
        match self {
            Self::Messages(messages) => messages.validate(),
            Self::Favorite { id, destination } => {
                ensure!(allow_media, codes::FORBIDDEN);
                ensure!(
                    *id > 0 && valid_chat_id(destination),
                    codes::INVALID_FORWARD_REQUEST
                );
                Ok(())
            }
        }
    }

    // Preserve the existing request hash for message retries. A note uses a separate
    // namespace so its key cannot replay an unrelated chat forward.
    pub(super) fn prepare(self) -> Result<(MessageForwardRequest, Option<u32>, String)> {
        Ok(match self {
            ForwardInput::Messages(request) => {
                let hash = digest(&serde_json::to_vec(&request)?);
                (request, None, hash)
            }
            ForwardInput::Favorite { id, destination } => {
                let hash = digest(&serde_json::to_vec(&("favorite-note", id, &destination))?);
                (
                    MessageForwardRequest {
                        destination,
                        message_ids: vec![],
                        mode: MessageForwardMode::Separate,
                        source_thread_id: None,
                        title: None,
                        note: None,
                    },
                    Some(id),
                    hash,
                )
            }
        })
    }
}

impl Core {
    /// Look up an existing `message_forward` operation by its original `Idempotency-Key`.
    pub(crate) fn forward_by_key(&self, account: &str, key: &str) -> Result<Operation> {
        let Some(record) = self.store.message_forward_by_key(account, key, None)? else {
            bail!(codes::FORWARD_NOT_FOUND);
        };
        Ok(record.operation)
    }

    /// Forward through `ForwardAccount` as a caller holding `media` scope.
    #[cfg(test)]
    pub(crate) async fn forward_messages(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MessageForwardRequest,
    ) -> Result<Operation> {
        self.forwards(account).forward(key, request, true).await
    }

    /// Admit and execute a unified message-forward operation while enforcing whether the
    /// caller holds `media` scope for downloading and forwarding attachments or stickers.
    pub(crate) async fn forward_messages_with_scope(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: ForwardInput,
        allow_media: bool,
    ) -> Result<Operation> {
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        request.validate(allow_media)?;
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            codes::INVALID_IDEMPOTENCY_KEY
        );
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account_owned = account.to_owned();
        let key_owned = key.to_owned();
        let (op, created) = blocking(move || {
            let _guard = guard;
            core.admit_forward(&account_owned, &key_owned, request, allow_media)
        })
        .await?;
        if created {
            let cancel = Arc::new(AtomicBool::new(false));
            self.cancels
                .lock()
                .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
                .insert(op.id.clone(), cancel.clone());
            let core = self.clone();
            let account_id = op.account_id.clone();
            let op_id = op.id.clone();
            tokio::spawn(async move {
                let result = core.execute_forward(&account_id, &op_id, cancel).await;
                if let Ok(mut cancels) = core.cancels.lock() {
                    cancels.remove(&op_id);
                }
                if let Err(error) = result {
                    let code = error.to_string();
                    if let Ok(guard) = core.lock_account(&account_id).await {
                        let c = core.clone();
                        let a = account_id.clone();
                        let i = op_id.clone();
                        let _ = blocking(move || {
                            let _guard = guard;
                            c.hold_forward(&a, &i, Some(&code))
                        })
                        .await;
                    }
                }
            });
        }
        Ok(op)
    }

    /// Cancel an unsubmitted forward operation synchronously, or signal a running multi-item
    /// forward to cancel remaining unstarted items.
    pub(crate) fn cancel_message_forward(&self, account: &str, id: &str) -> Result<Operation> {
        let record = self.store.message_forward(account, id)?;
        if record.phase == "queued" && record.step == 0 {
            if let Ok(cancels) = self.cancels.lock() {
                if let Some(flag) = cancels.get(id) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            return self.store.cancel_message_forward(account, id);
        }
        if matches!(record.phase.as_str(), "queued" | "submitting" | "received") {
            let (plan, _) = self.load_forward_plan(&record)?;
            // In `queued`, `record.step` has not started submission yet; in `submitting`/`received`,
            // `record.step` is already in flight so only steps after it can be cancelled.
            let has_unstarted_step = if record.phase == "queued" {
                record.step < plan.steps.len()
            } else {
                record.step + 1 < plan.steps.len()
            };
            if has_unstarted_step {
                if let Ok(cancels) = self.cancels.lock() {
                    if let Some(flag) = cancels.get(id) {
                        flag.store(true, Ordering::SeqCst);
                        return Ok(record.operation);
                    }
                }
            }
        }
        bail!(codes::OPERATION_CANNOT_CANCEL)
    }
}
