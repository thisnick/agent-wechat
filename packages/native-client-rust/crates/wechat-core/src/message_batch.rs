use crate::{profile::message_id, profile::source_message_id, Core};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use wechat_error::codes;
use wechat_profile::{ProfileReader, SourceMessageId};

impl Core {
    /// Read up to 100 local message IDs from one profile snapshot without
    /// touching the network. Found messages keep the first-occurrence order of
    /// `ids`; IDs that are malformed or not readable in saved local history are
    /// returned once each in `missingIds`.
    pub fn messages_batch(&self, account: &str, ids: &[String]) -> Result<Value> {
        if ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| id.len() > 8192) {
            bail!(codes::INVALID_REQUEST);
        }
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut requested: Vec<(String, Option<SourceMessageId>)> = Vec::new();
        for id in ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            requested.push((id.clone(), self.saved_source_id(&reader, id)));
        }
        let valid: Vec<SourceMessageId> = requested
            .iter()
            .filter_map(|(_, source)| source.clone())
            .collect();
        let mut found: std::collections::BTreeMap<String, Value> =
            std::collections::BTreeMap::new();
        if !valid.is_empty() {
            for item in self.normalize_recalled_batch(
                account,
                reader.messages_by_ids(&valid, own.as_deref())?,
                own.as_deref(),
                &reader,
            )? {
                let item = item?;
                if item["threadId"].as_str().is_some_and(|t| !t.is_empty()) {
                    let key = item["id"]
                        .as_str()
                        .context("invalid normalized message ID")?
                        .to_owned();
                    found.insert(key, item);
                }
            }
        }
        let mut items = Vec::new();
        let mut missing = Vec::new();
        let mut bytes = 0usize;
        for (id, source) in requested {
            let value = source
                .as_ref()
                .and_then(|source| message_id(source).ok())
                .and_then(|key| found.remove(&key));
            match value {
                Some(item) => {
                    bytes = bytes.saturating_add(serde_json::to_vec(&item)?.len());
                    if bytes > 32 * 1024 * 1024 {
                        bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
                    }
                    items.push(item);
                }
                None => missing.push(id),
            }
        }
        Ok(json!({
            "items": items,
            "missingIds": missing,
            "sourceGeneration": reader.generation(),
            "coverage": reader.coverage(),
        }))
    }

    /// Parse a message ID and verify it names a table and row shape present in
    /// a readable message shard, so one malformed ID never fails the batch.
    fn saved_source_id(&self, reader: &ProfileReader, id: &str) -> Option<SourceMessageId> {
        let source = source_message_id(id).ok()?;
        if source
            .local_id
            .parse::<i64>()
            .ok()
            .filter(|v| *v > 0)?
            .to_string()
            != source.local_id
        {
            return None;
        }
        let table_name = source.table.as_str();
        if table_name.len() != 36
            || !table_name.starts_with("Msg_")
            || !table_name.as_bytes()[4..].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let basename = source.database.rsplit('/').next().unwrap_or("");
        let stem = basename.strip_suffix(".db")?;
        let shard_stem = stem
            .strip_prefix("message_")
            .or_else(|| stem.strip_prefix("biz_message_"))?;
        if shard_stem.is_empty() || !shard_stem.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if !reader.inventory().iter().any(|d| {
            d.relative_path == source.database && d.state == wechat_profile::DatabaseState::Readable
        }) {
            return None;
        }
        if !reader.schemas().iter().any(|s| {
            s.database == source.database && s.tables.iter().any(|t| t.name == source.table)
        }) {
            return None;
        }
        Some(source)
    }
}
