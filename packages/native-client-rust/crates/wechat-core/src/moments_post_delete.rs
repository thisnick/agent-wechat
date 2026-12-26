//! Deleting this account's own post (CGI 218 `OpType` 1, sent once) and
//! recording an accepted deletion: the receipt, the feed row removed as the
//! official client removes it, then the own album's first page read again.
use super::*;
use wechat_protocol::moments::ObjectOp;

impl Core {
    /// Delete this account's own post by its decimal ID. The post is read
    /// from the profile, or from WeChat when it is not stored, to check its
    /// author.
    pub async fn delete_moment(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MomentDeletion> {
        parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        self.delete_moment_uncoded(account, id).await.map_err(coded)
    }

    async fn delete_moment_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MomentDeletion> {
        let tid = parse_id(id)?;
        // Deleting it again leaves it deleted; nothing is sent.
        if self.moment_deleted(account, tid).await? {
            return Ok(MomentDeletion {
                id: tid.to_string(),
                profile_error: None,
            });
        }
        let read = self.moment_post(account, tid, false).await?;
        let (core, owned) = (self.clone(), account.to_owned());
        let own = work(move || Ok(core.account_state(&owned)?.own_username.clone())).await?;
        ensure!(read.post.username == own, codes::MOMENT_NOT_OWN);
        // CGI 218 is always sent for an own post this account has no deletion
        // receipt for, even when a read suggests it is gone (CGI 210 `-2` or
        // its DeleteFlag): only WeChat's acceptance is recorded as a
        // deletion, and a refusal is returned as it is.
        let created = read.post.create_time;
        let sent = Arc::new(AtomicBool::new(false));
        let marker = sent.clone();
        let result = self
            .session_request(account, "moments", |fence| {
                let (core, account) = (self.clone(), account.to_owned());
                async move {
                    let guard = core.lock_account(&account).await?;
                    let runtime = tokio::runtime::Handle::current();
                    work(move || {
                        let mut permit = AccountNetworkPermit {
                            guard: Some(guard),
                            runtime,
                        };
                        core.write_options(&account, POST_INTENT)?;
                        let mut state = core.session_state(&account, &fence)?;
                        let expected = core
                            .store
                            .runtime(&account, "account-state")?
                            .context(codes::AUTH_REQUIRED)?;
                        let desired = core.store.runtime(&account, "desired")?;
                        marker.store(true, Ordering::Release);
                        let reply = permit.transfer(&core, &account, || {
                            core.moments_read(
                                &account,
                                &mut state,
                                MomentsRequest::ObjectOp(tid, ObjectOp::Delete),
                            )
                            .and_then(MomentsReply::object_op)
                        });
                        if reply.is_ok() {
                            // WeChat deleted the post whatever happens to the
                            // saved credentials; a session that changed
                            // meanwhile keeps its own.
                            if let Err(error) = core.save_network_state(
                                &account,
                                &state,
                                &expected,
                                &fence,
                                desired.as_deref(),
                            ) {
                                eprintln!(
                                    "[wechat-moments] credentials after a deletion not saved: {error:#}"
                                );
                            }
                        }
                        reply.map(|()| fence.clone())
                    })
                    .await
                }
            })
            .await;
        let fence = match result {
            Ok(fence) => fence,
            Err(error) => {
                if !sent.load(Ordering::Acquire) || not_sent(&error) || session_refused(&error) {
                    return Err(error);
                }
                if let Some(service) = moments_refusal(&error) {
                    eprintln!("[wechat-moments] deletion refused with service code {service}");
                    return Err(error.context(codes::MOMENTS_REJECTED));
                }
                return Err(error.context(codes::MOMENT_DELETE_UNCERTAIN));
            }
        };
        let profile_error = self
            .record_moment_deletion(account, &fence, (tid, created), own)
            .await;
        Ok(MomentDeletion {
            id: tid.to_string(),
            profile_error,
        })
    }

    /// Record that WeChat no longer has this account's post: the receipt,
    /// the feed row removed as the official client removes it, then the own
    /// album's first page read again. Returns the code of a failed write.
    async fn record_moment_deletion(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        (tid, create_time): (u64, u32),
        own: String,
    ) -> Option<String> {
        let profile_error = self
            .moment_fenced_write(account, fence, move |core, account| {
                // The receipt first: the profile write below may fail. It
                // keeps the creation time for a read after the row is gone.
                let receipt = serde_json::to_vec(&super::super::read::DeletionReceipt {
                    deleted_at: chrono::Utc::now().timestamp(),
                    create_time,
                })?;
                let kept = core.store.put_runtime(
                    account,
                    &super::super::read::deleted_key(tid),
                    &receipt,
                );
                let written = (|| {
                    let (location, keys) = core.profile_location_keys(account)?;
                    let options = core.write_options(account, POST_INTENT)?;
                    wechat_profile::apply_moment_deleted(&location, &keys, tid, &options)
                        .map_err(anyhow::Error::from)
                })();
                kept.and(written)
            })
            .await
            .err()
            .map(|error| code_of(&error, codes::MOMENTS_REQUEST_FAILED));
        // As the official client, read the own album's first page again.
        if let Err(error) = self
            .refresh_moments(account, MomentTimeline::Album(own), 0, None)
            .await
        {
            eprintln!("[wechat-moments] album not read after a deletion: {error:#}");
        }
        // If the deletion receipt was recorded and an album (or feed) row still
        // remains in `sns.db` (e.g. older post below page 1, or album refresh
        // failed), keep a non-expiring operational tombstone until a later
        // album refresh drops that list row.
        if self.moment_deleted(account, tid).await.unwrap_or(false) {
            if let Err(error) = self.sync_deleted_listed(account, tid).await {
                eprintln!("[wechat-moments] stale-list deletion marker not saved: {error:#}");
            }
        }
        profile_error
    }
}
