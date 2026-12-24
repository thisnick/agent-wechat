use super::*;
use wechat_error::codes;
impl Core {
    /// Save the results WeChat accepted earlier that are not in the profile
    /// yet. Local work only: nothing is sent.
    pub(super) fn save_accepted_results(&self, account: &str) {
        let _ = self.recover_outgoing_recall_projections(account);
        let _ = self.repair_group_mutations(account);
        let _ = self.repair_contact_mutations(account);
        let _ = self.repair_message_forwards(account);
        let _ = self.repair_sticker_sends(account, None);
    }
    /// Prepare the profile of an account that just signed in, then finish in
    /// the background the local saves that an earlier sign-out refused.
    pub(crate) async fn profile_after_sign_in(
        self: &Arc<Self>,
        account: &str,
        state: &AccountState,
    ) -> Result<Value> {
        let (core, owned, state) = (self.clone(), account.to_owned(), state.clone());
        let profile = blocking(move || core.ensure_managed_profile(&owned, &state)).await?;
        let (core, owned) = (self.clone(), account.to_owned());
        tokio::spawn(async move { core.finish_refused_saves(&owned).await });
        Ok(profile)
    }
    /// Finish the saves that `write_options` refused while the account was
    /// signed out and that no later pass of the worker picks up by itself.
    pub(crate) async fn finish_refused_saves(self: &Arc<Self>, account: &str) -> Result<()> {
        let replay = self.lock_sync_replay(account).await?;
        let guard = self.lock_account(account).await?;
        let (core, account) = (self.clone(), account.to_owned());
        blocking(move || {
            let _held = (replay, guard);
            // Sticker lists left pending would hold back the sync position.
            let _ = core.recover_metadata(&account);
            core.save_accepted_results(&account);
            Ok(())
        })
        .await
    }
    pub(super) async fn recover_read_projections(self: &Arc<Self>, account: &str) -> Result<usize> {
        let mut completed = 0;
        for (thread, intent) in self.store.pending_read_intents(account)? {
            let Some(expected) = intent["expectedVersion"].as_str() else {
                continue;
            };
            if let Some(cutoff) = intent["threadReadTime"].as_i64() {
                if self
                    .recover_thread_read_projection(account, &thread, cutoff, expected)
                    .await
                    .is_ok()
                {
                    completed += 1;
                }
                continue;
            }
            // Finish already-durable read intents from older daemon versions.
            // New callers can only request whole-thread marking.
            let Ok(ids) = serde_json::from_value::<Vec<String>>(intent["messageIds"].clone())
            else {
                continue;
            };
            if self
                .mark_read_set(account, &thread, ids, expected)
                .await
                .is_ok()
            {
                completed += 1;
            }
        }
        Ok(completed)
    }
    /// Admission persists the receipt before the HTTP task can disconnect.
    /// Unfinished read/sync operations are reported as interrupted after restart;
    /// already-staged sync batches are independently recovered before checkpointing.
    pub(crate) fn start_operation<F, Fut>(
        self: &Arc<Self>,
        account: &str,
        kind: wechat_store::OperationKind,
        task: F,
    ) -> Result<Operation>
    where
        F: FnOnce(Arc<Core>, String) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<Value>> + Send + 'static,
    {
        self.store.account(account)?;
        let stamp = now();
        let op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: kind.as_str().into(),
            state: "queued".into(),
            result: json!({}),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        self.store.save_operation(&op)?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
            .insert(op.id.clone(), cancel.clone());
        let core = self.clone();
        let worker = op.clone();
        let account = account.into();
        tokio::spawn(async move {
            if cancel.load(Ordering::SeqCst) || core.stopping.load(Ordering::SeqCst) {
                let _ = core.progress(&worker, "cancelled", json!({}));
            } else {
                let _ = core.progress(&worker, "running", json!({}));
                let result = task(core.clone(), account).await;
                if !cancel.load(Ordering::SeqCst) {
                    match result {
                        Ok(value) => {
                            let _ = core.progress(&worker, "succeeded", value);
                        }
                        Err(error) => {
                            let code = if error.to_string().contains("auth_required") {
                                "auth_required"
                            } else if error.to_string().contains("identity_mismatch") {
                                "account_identity_mismatch"
                            } else {
                                "operation_failed"
                            };
                            let result = if let Some(failure) =
                                error.downcast_ref::<wechat_protocol::openim::OpenImServiceError>()
                            {
                                json!({"code":"openim_contact_failed","serviceCode":failure.service_code})
                            } else {
                                json!({"code":code})
                            };
                            let _ = core.progress(&worker, "failed", result);
                        }
                    }
                }
            }
            if let Ok(mut map) = core.cancels.lock() {
                map.remove(&worker.id);
            }
        });
        Ok(op)
    }
    pub fn sync_operation(self: &Arc<Self>, account: &str) -> Result<Operation> {
        self.start_operation(
            account,
            wechat_store::OperationKind::Sync,
            |core, account| async move { core.sync(&account).await },
        )
    }
    /// Reconcile already accepted/cached bytes into supported official files.
    /// This operation never submits a send or requests a network transfer.
    pub(crate) fn repair_media_writeback_operation(
        self: &Arc<Self>,
        account: &str,
        limit: usize,
    ) -> Result<Operation> {
        if !(1..=100).contains(&limit) {
            bail!(codes::INVALID_MEDIA_REPAIR_LIMIT);
        }
        self.start_operation(
            account,
            wechat_store::OperationKind::MediaWriteback,
            move |core, account| async move {
                let guard = core.lock_account(&account).await?;
                blocking(move || {
                    let _guard = guard;
                    core.repair_media_writeback(&account, limit)
                })
                .await
            },
        )
    }
    pub async fn connect(self: &Arc<Self>, account: &str) -> Result<Operation> {
        self.login(
            account,
            LoginRequest {
                allow_qr: false,
                ..Default::default()
            },
        )
        .await
    }
}
