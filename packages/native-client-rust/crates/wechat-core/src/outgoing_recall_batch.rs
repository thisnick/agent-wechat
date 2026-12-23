//! Recall several own messages of one chat with one request.
//!
//! Each message keeps its own durable recall, exactly as if it were recalled
//! alone, so a batch needs no state of its own: it only shares the submission.
use super::*;
use std::collections::HashSet;
use wechat_protocol::{BatchMessageRecall, BATCH_RECALL_MAX};

/// One message of a batch recall.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecallTarget {
    /// ID of the saved message.
    pub message_id: String,
    /// The message's `serverId`, copied as a string. The recall is refused if it does not match the
    /// saved message.
    pub server_id: String,
}

/// The stored key of one message of a batch. The position keeps the keys apart
/// and the request hash covers the whole batch, so a reused key with any other
/// list conflicts.
fn member_key(key: &str, position: usize) -> String {
    format!("batch:{:x}:{position}", Sha256::digest(key.as_bytes()))
}

fn check_targets(targets: &[RecallTarget], key: &str) -> Result<()> {
    if !(1..=BATCH_RECALL_MAX).contains(&targets.len()) || key.is_empty() || key.len() > 200 {
        bail!(codes::INVALID_RECALL_REQUEST);
    }
    let (mut messages, mut servers) = (HashSet::new(), HashSet::new());
    for target in targets {
        if !exact_server(&target.server_id)
            || !messages.insert(&target.message_id)
            || !servers.insert(&target.server_id)
        {
            bail!(codes::INVALID_RECALL_REQUEST);
        }
        crate::source_message_id(&target.message_id)?;
    }
    Ok(())
}

impl Core {
    /// Admit up to 100 own messages of one chat, return one operation per
    /// message in request order, and let the server own the single attempt.
    pub async fn recall_messages(
        self: &Arc<Self>,
        account: &str,
        targets: Vec<RecallTarget>,
        key: &str,
    ) -> Result<Vec<Operation>> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        check_targets(&targets, key)?;
        let operation_guard = self.lock_operation(account, "group_recall").await?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let (account, key) = (account.to_owned(), key.to_owned());
        let worker_account = account.clone();
        let (operations, created) = blocking(move || {
            let _guard = guard;
            core.admit_message_recalls(&account, &targets, &key)
        })
        .await?;
        if !created.is_empty() {
            let core = self.clone();
            tokio::spawn(async move {
                let _operation = operation_guard;
                let outcome = core.clone().run_recalls(&worker_account, &created).await;
                if outcome.is_err() {
                    for id in &created {
                        let _ = core.hold_interrupted_recall(&worker_account, id);
                    }
                }
            });
        }
        Ok(operations)
    }

    async fn run_recalls(self: Arc<Self>, account: &str, ids: &[String]) -> Result<()> {
        let guard = self.lock_account(account).await?;
        let (account, ids) = (account.to_owned(), ids.to_vec());
        blocking(move || {
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            self.execute_recalls(&account, &ids, |state, requests| {
                permit.transfer(&self, &account, || {
                    self.native_request(&account, state, async |operation| {
                        // One message left to send needs no batch.
                        if let [request] = requests {
                            return Ok(vec![Some(operation.recall_message(request).await?)]);
                        }
                        operation.recall_messages(&batch_request(requests)?).await
                    })
                })
            })
            .map(|_| ())
        })
        .await
    }

    /// Check every message before storing any recall, so a batch with one bad
    /// target recalls nothing. Returns the operations in request order and the
    /// IDs of those this call must submit.
    fn admit_message_recalls(
        &self,
        account: &str,
        targets: &[RecallTarget],
        key: &str,
    ) -> Result<(Vec<Operation>, Vec<String>)> {
        check_targets(targets, key)?;
        let batch = hash(&targets)?;
        let request_hash =
            |target: &RecallTarget| hash(&(account, &target.message_id, &target.server_id, &batch));
        let mut chat: Option<String> = None;
        let mut admitted = Vec::with_capacity(targets.len());
        for (position, target) in targets.iter().enumerate() {
            let (message, server) = (&target.message_id, &target.server_id);
            let member = member_key(key, position);
            let prior =
                self.prior_recall(account, message, server, &member, &request_hash(target)?)?;
            let next = match prior {
                Some(operation) => Err(operation),
                None => Ok(self.plan_recall(account, message, server)?),
            };
            let operation = next
                .as_ref()
                .map_or_else(|prior| prior, |planned| &planned.operation);
            let peer = operation.result["threadId"].as_str().unwrap_or_default();
            if chat.get_or_insert_with(|| peer.to_owned()) != peer {
                bail!(codes::RECALL_BATCH_MIXED_CHATS);
            }
            admitted.push(next);
        }
        let mut operations = Vec::with_capacity(targets.len());
        let mut created = Vec::new();
        for (position, (target, next)) in targets.iter().zip(admitted).enumerate() {
            operations.push(match next {
                Err(prior) => prior,
                Ok(planned) => {
                    let (operation, run) = self.create_planned_recall(
                        planned,
                        &member_key(key, position),
                        &request_hash(target)?,
                    )?;
                    if run {
                        created.push(operation.id.clone());
                    }
                    operation
                }
            });
        }
        Ok((operations, created))
    }
}

fn batch_request(requests: &[MessageRecall]) -> Result<BatchMessageRecall> {
    Ok(BatchMessageRecall {
        peer_username: requests
            .first()
            .context(codes::INVALID_RECALL_REQUEST)?
            .peer_username
            .clone(),
        server_ids: requests
            .iter()
            .map(|request| request.server_id.clone())
            .collect(),
        requested_at: u32::try_from(chrono::Utc::now().timestamp())?,
    })
}

#[cfg(test)]
#[path = "outgoing_recall_batch_tests.rs"]
mod tests;
