//! Transfers still waiting for their receiver, read from the official
//! client's `transferTable`. The table keeps a transfer while it is in play;
//! the official client drops a row once its deadline has passed, so this is a
//! list of pending transfers, not a history. Each item carries the transfer's
//! request message, which is what the transfer actions take.
use crate::Core;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use ts_rs::TS;

/// The most pending transfers one list returns.
const MAX_PENDING: usize = 200;

/// Which way a transfer goes for this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    /// This account sent it and the other side hasn't accepted it yet.
    Sent,
    /// Someone sent it to this account, which can accept or send it back.
    Received,
}

fn expires_at(invalid_time: i64) -> Value {
    if invalid_time <= 0 {
        return Value::Null;
    }
    chrono::DateTime::from_timestamp(invalid_time, 0)
        .map_or(Value::Null, |time| json!(time.to_rfc3339()))
}

impl Core {
    /// Transfers waiting for their receiver, newest first, optionally only one
    /// direction: `{"items": [{"direction", "expiresAt", "message"}]}`. A
    /// transfer whose request message isn't saved is left out. Reads only the
    /// profile; it asks WeChat nothing.
    pub fn pending_transfers(
        &self,
        account: &str,
        direction: Option<TransferDirection>,
    ) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let Some(own) = self.profile_username(account)? else {
            return Ok(json!({ "items": [] }));
        };
        let now = chrono::Utc::now().timestamp();
        let mut wanted = Vec::new();
        for record in reader.pending_transfers(now, MAX_PENDING)? {
            let side = if record.payer == own {
                TransferDirection::Sent
            } else if record.receiver == own {
                TransferDirection::Received
            } else {
                continue;
            };
            if direction.is_some_and(|only| only != side) || record.message_server_id == 0 {
                continue;
            }
            wanted.push((side, record));
        }
        let targets: Vec<_> = wanted
            .iter()
            .map(|(_, record)| (record.session.clone(), record.message_server_id.to_string()))
            .collect();
        let mut messages = Vec::new();
        reader.visit_messages_by_server_ids::<anyhow::Error>(&targets, Some(&own), |message| {
            messages.push(message);
            Ok(())
        })?;
        let keys: Vec<_> = messages
            .iter()
            .map(|message| (message.peer.clone(), message.server_message_id.clone()))
            .collect();
        let mut normalized = BTreeMap::new();
        for (key, value) in keys.into_iter().zip(self.normalize_recalled_batch(
            account,
            messages,
            Some(&own),
            &reader,
        )?) {
            if let (Some(thread), Some(server)) = key {
                normalized.insert((thread, server), value?);
            }
        }
        let items: Vec<Value> = wanted
            .into_iter()
            .filter_map(|(side, record)| {
                let key = (record.session, record.message_server_id.to_string());
                let message = normalized.remove(&key)?;
                Some(json!({
                    "direction": side,
                    "expiresAt": expires_at(record.invalid_time),
                    "message": message,
                }))
            })
            .collect();
        Ok(json!({ "items": items }))
    }
}
