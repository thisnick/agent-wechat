//! Explicit whole-conversation reads and one-attempt cross-device notification.
use super::*;
use wechat_error::codes;
use wechat_protocol::{SessionReadNotification, SessionReadReply};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadNotificationReceipt {
    notification: SessionReadNotification,
    through_message_id: String,
    logout_epoch: Option<Vec<u8>>,
    local_result: Value,
    state: String,
    service_code: Option<i32>,
    authorization_saved: bool,
    updated_at: String,
}

fn notification_key(account: &str, notification: &SessionReadNotification) -> Result<String> {
    Ok(format!(
        "thread-read-notification:{:x}",
        Sha256::digest(serde_json::to_vec(&(
            account,
            &notification.peer_username,
            &notification.last_message_server_id,
            notification.last_message_create_time,
        ))?)
    ))
}

/// The request identity of one attempt at a boundary. It names the read-state
/// version, so reading a chat again after it was marked unread is a new request
/// even when the last message is the same.
fn attempt_id(key: &str, version: &str) -> Result<String> {
    Ok(format!(
        "thread-read-notification:{:x}",
        Sha256::digest(serde_json::to_vec(&(key, version))?)
    ))
}

/// The newest message a chat can be reported read through, if it has one.
fn newest_read_boundary(
    reader: &wechat_profile::ProfileReader,
    own: &str,
    thread: &str,
) -> Result<Option<wechat_profile::Message>> {
    let page = reader.messages(&wechat_profile::MessageQuery {
        chat: Some(thread.to_owned()),
        own_username: Some(own.to_owned()),
        limit: Some(200),
        ..Default::default()
    })?;
    // Profile order is authoritative. Server IDs are opaque identities,
    // never an ordering key or a substitute for a message timestamp.
    let eligible = |message: &wechat_profile::Message| {
        message.peer.as_deref() == Some(thread)
            && message.server_message_id.as_deref().is_some_and(|id| {
                id.parse::<u64>()
                    .is_ok_and(|n| n != 0 && n.to_string() == id)
            })
            && u32::try_from(message.create_time).is_ok_and(|time| time != 0)
    };
    // A media group pushed past a newer message within two seconds sits
    // newest by `sort_seq` while keeping its older `create_time`. Pick
    // the newest eligible message by `create_time` (tie-breaking by
    // profile page order) so `SessionReadNotification` keeps a matching
    // server ID and timestamp from one row while covering that newer
    // message locally and on the phone.
    Ok(page
        .items
        .into_iter()
        .filter(eligible)
        .reduce(|best, message| {
            if best.create_time >= message.create_time {
                best
            } else {
                message
            }
        }))
}

/// The notification for a read through `latest`, without its attempt ID yet.
fn boundary_notification(
    thread: &str,
    latest: &wechat_profile::Message,
) -> Result<SessionReadNotification> {
    Ok(SessionReadNotification {
        peer_username: thread.to_owned(),
        last_message_server_id: latest
            .server_message_id
            .clone()
            .context(codes::READ_NOTIFICATION_BOUNDARY_UNAVAILABLE)?,
        last_message_create_time: u32::try_from(latest.create_time)?,
        client_message_id: String::new(),
    })
}

/// The recovery intent of one whole-chat read.
fn read_intent(through_time: i64, expected: &str) -> Value {
    json!({"threadReadTime":through_time,"expectedVersion":expected})
}

impl ReadNotificationReceipt {
    fn response(&self) -> Value {
        let mut value = self.local_result.clone();
        if !value.is_object() {
            value = json!({});
        }
        value["readScope"] = json!("thread");
        value["throughMessageId"] = json!(self.through_message_id);
        value["phoneReceiptSent"] = json!(self.state == "accepted");
        value["phoneNotification"] = json!({
            "state":self.state,
            "serviceCode":self.service_code,
            "authorizationSaved":self.authorization_saved,
            "retryable":false,
            "lastMessageServerId":self.notification.last_message_server_id,
            "lastMessageCreateTime":self.notification.last_message_create_time,
        });
        value
    }
}

impl Core {
    fn read_notification_receipt(
        &self,
        account: &str,
        notification: &SessionReadNotification,
    ) -> Result<Option<ReadNotificationReceipt>> {
        let key = notification_key(account, notification)?;
        let Some(cipher) = self.store.runtime(account, &key)? else {
            return Ok(None);
        };
        let mut receipt: ReadNotificationReceipt =
            serde_json::from_slice(&self.vault.open_record(account, &key, &cipher)?)?;
        // The request ID names an attempt, not the boundary.
        let requested = SessionReadNotification {
            client_message_id: receipt.notification.client_message_id.clone(),
            ..notification.clone()
        };
        if receipt.notification != requested {
            bail!(codes::READ_NOTIFICATION_IDENTITY_CONFLICT);
        }
        if receipt.state == "submitting" {
            // An admitted request can have reached the service before a crash.
            // Recovery records uncertainty; it never submits the request again.
            receipt.state = "needs_review".into();
            receipt.updated_at = now();
            self.save_read_notification(account, &key, &receipt)?;
        }
        if !matches!(
            receipt.state.as_str(),
            "accepted" | "rejected" | "needs_review"
        ) {
            bail!(codes::INVALID_READ_NOTIFICATION_STATE);
        }
        Ok(Some(receipt))
    }

    fn save_read_notification(
        &self,
        account: &str,
        key: &str,
        receipt: &ReadNotificationReceipt,
    ) -> Result<()> {
        self.store.put_runtime(
            account,
            key,
            &self
                .vault
                .seal(account, key, &serde_json::to_vec(receipt)?)?,
        )
    }

    /// Explicitly read a whole thread through a frozen local-order boundary.
    /// Local profile projection and remote notification have separate receipts.
    pub async fn mark_thread_read(
        self: &Arc<Self>,
        account: &str,
        thread: &str,
        expected: &str,
    ) -> Result<Value> {
        if thread.is_empty() || thread.len() > 512 || expected.len() > 128 {
            bail!("invalid read request");
        }
        let core = self.clone();
        let account = account.to_owned();
        let thread = thread.to_owned();
        let expected = expected.to_owned();
        let guard = self.lock_account(&account).await?;
        blocking(move || {
            let _guard = guard;
            let state = core.account_state(&account)?;
            let reader = core.profile_reader_owned(&account)?;
            let latest = newest_read_boundary(&reader, &state.own_username, &thread)?;
            // Without a message to mark read through, the chat is not found when
            // the profile has no session row for it either, as for the other
            // thread routes. Messages decide first, so a chat whose session row
            // is missing (written after its messages) can still be marked read.
            // A chat without such a message can still carry an unread mark.
            let marked = reader.thread_unread_mark(&thread)?;
            let Some(latest) = latest else {
                if let Some(last_time) = marked {
                    drop(reader);
                    return core.read_marked_empty_thread(&account, &thread, &expected, last_time);
                }
                if reader.thread_exists(&thread)? {
                    bail!(codes::READ_NOTIFICATION_BOUNDARY_UNAVAILABLE);
                }
                bail!(codes::NOT_FOUND);
            };
            let through = crate::message_id(&latest.id)?;
            let mut notification = boundary_notification(&thread, &latest)?;
            let key = notification_key(&account, &notification)?;
            notification.client_message_id = attempt_id(&key, &expected)?;
            let epoch = core.store.runtime(&account, "logout-epoch")?;
            drop(reader);
            let through_time = i64::from(notification.last_message_create_time);
            if marked.is_some() {
                // A refused request must leave the earlier receipt alone.
                core.check_read_version(&account, &thread, through_time, &expected)?;
                // The mark came after any earlier read through this message, so
                // the other devices need to hear of this read too. Forget the
                // earlier notification while the mark is still set: a retry
                // after an interruption then finds the mark or no receipt, and
                // sends the read either way.
                core.store.forget_read_notification(&account, &key)?;
            }
            // The same account guard spans the frozen boundary, local CAS and
            // remote admission. Later sync arrivals cannot widen this request.
            let local = core.project_thread_read(&account, &thread, through_time, &expected)?;
            core.submit_read_notification(
                &account,
                notification,
                through,
                epoch,
                local,
                |state, request| core.account_upstream(&account)?.notify_read(state, request),
            )
        })
        .await
    }

    /// Recovery completes only an already-durable local projection. It never
    /// reconstructs or retries a native notification after an interrupted task.
    pub(super) async fn recover_thread_read_projection(
        self: &Arc<Self>,
        account: &str,
        thread: &str,
        through_time: i64,
        expected: &str,
    ) -> Result<Value> {
        let core = self.clone();
        let account = account.to_owned();
        let thread = thread.to_owned();
        let expected = expected.to_owned();
        let guard = self.lock_account(&account).await?;
        blocking(move || {
            let _guard = guard;
            core.project_thread_read(&account, &thread, through_time, &expected)
        })
        .await
    }

    /// Refuse a read whose version is no longer the chat's, unless it repeats
    /// the read that is already waiting to finish.
    fn check_read_version(
        &self,
        account: &str,
        thread: &str,
        through_time: i64,
        expected: &str,
    ) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        if self.read_state_version(account, thread, reader.generation())? != expected
            && self
                .store
                .runtime(account, &format!("read-pending:{thread}"))?
                .as_deref()
                != Some(serde_json::to_vec(&read_intent(through_time, expected))?.as_slice())
        {
            bail!(codes::READ_STATE_CONFLICT);
        }
        Ok(())
    }

    /// Finish the chat's interrupted read, if there is one, before a newer
    /// unread mark. Recovery would otherwise finish it later and clear that
    /// mark. The caller holds the account mutation guard.
    pub(crate) fn settle_pending_read(&self, account: &str, thread: &str) -> Result<()> {
        let pending = format!("read-pending:{thread}");
        let Some(bytes) = self.store.runtime(account, &pending)? else {
            return Ok(());
        };
        let intent: Value = serde_json::from_slice(&bytes)?;
        if let (Some(through_time), Some(expected)) = (
            intent["threadReadTime"].as_i64(),
            intent["expectedVersion"].as_str(),
        ) {
            self.project_thread_read(account, thread, through_time, expected)?;
        }
        Ok(())
    }

    /// Forget that the chat was already reported read through its newest
    /// message, so the next read is sent even if a late notice from another
    /// device removes the unread mark first.
    pub(crate) fn forget_newest_read(&self, account: &str, thread: &str) -> Result<()> {
        let state = self.account_state(account)?;
        let reader = self.profile_reader_owned(account)?;
        let Some(latest) = newest_read_boundary(&reader, &state.own_username, thread)? else {
            return Ok(());
        };
        let key = notification_key(account, &boundary_notification(thread, &latest)?)?;
        self.store.forget_read_notification(account, &key)
    }

    /// The caller holds the account mutation guard. Reuse the existing read
    /// journal so a crash between profile commit and event publication recovers.
    pub(crate) fn project_thread_read(
        &self,
        account: &str,
        thread: &str,
        through_time: i64,
        expected: &str,
    ) -> Result<Value> {
        self.check_read_version(account, thread, through_time, expected)?;
        let counter = self.store.read_version(account, thread)?;
        let intent = read_intent(through_time, expected);
        let durable = format!(
            "read-thread:{:x}",
            Sha256::digest(serde_json::to_vec(&intent)?)
        );
        let options = self.write_options(account, &durable)?;
        let next = self.store.begin_read(account, thread, &counter, &intent)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let projection =
            wechat_profile::mark_read_thread(&location, &keys, thread, through_time, &options)?;
        let reader = self.profile_reader_owned(account)?;
        let version = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(reader.generation(), thread, &next))?)
        );
        self.store.finish_read_projection(
            account,
            thread,
            &next,
            &durable,
            &wechat_store::ThreadReadStateEvent {
                complete_control: None,
                message_ids: None,
                origin: None,
                projection: None,
                read_scope: Some("thread".into()),
                through_time: Some(through_time),
                thread_id: thread.to_owned(),
                version: Some(version.clone()),
            },
        )?;
        Ok(
            json!({"threadId":thread,"version":version,"projection":projection,"readScope":"thread","phoneReceiptSent":false}),
        )
    }

    /// Caller owns the account guard. Admission and the logout fence share a
    /// transaction; the durable submitting record precedes the one native call.
    fn submit_read_notification<F>(
        &self,
        account: &str,
        notification: SessionReadNotification,
        through: String,
        epoch: Option<Vec<u8>>,
        local: Value,
        remote: F,
    ) -> Result<Value>
    where
        F: FnOnce(&mut AccountState, &SessionReadNotification) -> Result<SessionReadReply>,
    {
        if let Some(mut prior) = self.read_notification_receipt(account, &notification)? {
            // Repeating a read of the same server boundary doesn't send it
            // twice. A chat marked unread since has no receipt here.
            if local.get("version").is_some() {
                prior.local_result = local;
                prior.updated_at = now();
                self.save_read_notification(
                    account,
                    &notification_key(account, &notification)?,
                    &prior,
                )?;
            }
            return Ok(prior.response());
        }
        let key = notification_key(account, &notification)?;
        if self
            .store
            .is_retired_key(account, wechat_store::READ_NOTIFICATION, &key)?
        {
            // Retention removed this boundary's receipt after its window. The
            // notification is never sent twice; its old outcome is unknown.
            let expired = ReadNotificationReceipt {
                notification,
                through_message_id: through,
                logout_epoch: epoch,
                local_result: local,
                state: "expired".into(),
                service_code: None,
                authorization_saved: false,
                updated_at: now(),
            };
            return Ok(expired.response());
        }
        let mut state = self.account_state(account)?;
        let mut receipt = ReadNotificationReceipt {
            notification,
            through_message_id: through,
            logout_epoch: epoch.clone(),
            local_result: local,
            state: "submitting".into(),
            service_code: None,
            authorization_saved: false,
            updated_at: now(),
        };
        let cipher = self
            .vault
            .seal(account, &key, &serde_json::to_vec(&receipt)?)?;
        self.store
            .begin_read_notification(account, &key, &cipher, epoch.as_deref())?;
        let outcome = remote(&mut state, &receipt.notification);
        // A successful service response is still retained if a concurrent
        // logout forbids publishing the resulting authorization cookie.
        receipt.authorization_saved = match &outcome {
            Ok(reply) => self.persist_state(account, &state, reply.accepted).is_ok(),
            Err(_) => false,
        };
        match outcome {
            Ok(reply) => {
                receipt.state = if reply.accepted {
                    "accepted"
                } else {
                    "rejected"
                }
                .into();
                receipt.service_code = Some(reply.service_code);
            }
            Err(_) => receipt.state = "needs_review".into(),
        }
        receipt.updated_at = now();
        self.save_read_notification(account, &key, &receipt)?;
        Ok(receipt.response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn fixture() -> (tempfile::TempDir, Arc<Core>) {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
        store.create_account("a").unwrap();
        store.create_account("b").unwrap();
        let core = Core::new(store, None).unwrap();
        let state = AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: b"0123456789abcdef".to_vec(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 42,
            own_username: "synthetic_user".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![4; 16],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        core.store
            .save_active_authorization(
                "a",
                &core
                    .vault
                    .seal("a", "account-state", &serde_json::to_vec(&state).unwrap())
                    .unwrap(),
            )
            .unwrap();
        (directory, core)
    }

    fn notification() -> SessionReadNotification {
        SessionReadNotification {
            peer_username: "peer".into(),
            last_message_server_id: "18446744073709551614".into(),
            last_message_create_time: 100,
            client_message_id: "stable-id".into(),
        }
    }

    #[test]
    fn accepted_rejected_and_unknown_receipts_replay_without_another_submission() {
        for outcome in [Some(0), Some(-13), None] {
            let (_directory, core) = fixture();
            let calls = AtomicUsize::new(0);
            let first = core
                .submit_read_notification(
                    "a",
                    notification(),
                    "msg-fixture".into(),
                    None,
                    json!({"version":"local-read","projection":{"wholeThread":true}}),
                    |_state, _request| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        assert!(core
                            .store
                            .runtime("a", &notification_key("a", &notification()).unwrap())
                            .unwrap()
                            .is_some());
                        match outcome {
                            Some(code) => Ok(SessionReadReply {
                                service_code: code,
                                accepted: code == 0,
                            }),
                            None => bail!("lost reply"),
                        }
                    },
                )
                .unwrap();
            assert_eq!(
                first["phoneNotification"]["state"],
                match outcome {
                    Some(0) => "accepted",
                    Some(_) => "rejected",
                    None => "needs_review",
                }
            );
            let second = core
                .submit_read_notification(
                    "a",
                    notification(),
                    "msg-fixture".into(),
                    None,
                    json!({}),
                    |_, _| panic!("must not resubmit"),
                )
                .unwrap();
            assert_eq!(first, second);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(core
                .read_notification_receipt("b", &notification())
                .unwrap()
                .is_none());
            let mut changed = notification();
            changed.last_message_create_time += 1;
            assert!(core
                .read_notification_receipt("a", &changed)
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn interrupted_submission_becomes_uncertain_and_logout_fences_prevent_the_call() {
        let (_directory, core) = fixture();
        let key = notification_key("a", &notification()).unwrap();
        let receipt = ReadNotificationReceipt {
            notification: notification(),
            through_message_id: "msg-fixture".into(),
            logout_epoch: None,
            local_result: json!({}),
            state: "submitting".into(),
            service_code: None,
            authorization_saved: false,
            updated_at: now(),
        };
        core.save_read_notification("a", &key, &receipt).unwrap();
        let replay = core
            .submit_read_notification(
                "a",
                notification(),
                "msg-fixture".into(),
                None,
                json!({}),
                |_, _| panic!("must not retry interrupted request"),
            )
            .unwrap();
        assert_eq!(replay["phoneNotification"]["state"], "needs_review");
        let (_directory, core) = fixture();
        core.store
            .put_runtime("a", "logout-epoch", b"newer-epoch")
            .unwrap();
        assert!(core
            .submit_read_notification(
                "a",
                notification(),
                "msg-fixture".into(),
                None,
                json!({}),
                |_, _| panic!("epoch changed before submission")
            )
            .is_err());
        assert!(core.store.runtime("a", &key).unwrap().is_none());
        core.store
            .put_runtime("a", "logged-out", b"newer-epoch")
            .unwrap();
        assert!(core
            .submit_read_notification(
                "a",
                notification(),
                "msg-fixture".into(),
                Some(b"newer-epoch".to_vec()),
                json!({}),
                |_, _| panic!("logged out before submission")
            )
            .is_err());
    }
}
