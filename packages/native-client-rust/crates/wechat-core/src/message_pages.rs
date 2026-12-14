//! Pages of messages in a retained view. A page of one chat whose last
//! message is a member of a group of photos and videos runs on to the end of
//! the group, as the official client's pages do, so a group is not split
//! between pages (`ProfileReader::media_group_extent`).
use super::{View, MAX_ITEMS};
use crate::Core;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use wechat_error::codes;
use wechat_profile::{ProfileReader, SourceMessageId, MAX_MEDIA_GROUP_TAIL};

/// `limit`, plus the messages after the page's last that belong to its
/// group. `window` holds the page's last message and up to
/// [`MAX_MEDIA_GROUP_TAIL`] messages that follow it.
fn page_size(reader: &ProfileReader, limit: usize, window: &[SourceMessageId]) -> Result<usize> {
    if window.len() < 2 {
        return Ok(limit);
    }
    Ok(limit + reader.media_group_extent(window)?)
}

impl Core {
    /// The first page of messages: every message's ID in order, with the
    /// page's own messages read in full. Returns the rows and the page size.
    pub(super) fn first_message_rows(
        &self,
        account: &str,
        subject: Option<&str>,
        reader: &ProfileReader,
        own: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<Value>, usize)> {
        let references = reader.message_references(subject, MAX_ITEMS).map_err(|e| {
            if matches!(e, wechat_profile::ProfileError::ResourceLimit) {
                anyhow::anyhow!(codes::PAGINATION_CAPACITY_EXCEEDED)
            } else {
                e.into()
            }
        })?;
        let size = if subject.is_some() {
            let window = references
                .iter()
                .skip(limit - 1)
                .take(MAX_MEDIA_GROUP_TAIL + 1)
                .map(|reference| reference.id.clone())
                .collect::<Vec<_>>();
            page_size(reader, limit, &window)?
        } else {
            limit
        };
        let ids = references
            .iter()
            .take(size)
            .map(|m| m.id.clone())
            .collect::<Vec<_>>();
        let peers: BTreeMap<_, _> = references
            .iter()
            .take(size)
            .map(|reference| Ok((crate::message_id(&reference.id)?, reference.peer.clone())))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut messages = reader.messages_by_ids(&ids, own)?;
        for message in &mut messages {
            message.peer = peers
                .get(&crate::message_id(&message.id)?)
                .context("history row missing from snapshot")?
                .clone();
        }
        let mut delivered = self
            .normalize_recalled_batch(account, messages, own, reader)?
            .map(|message| {
                let message = message?;
                Ok((
                    message["id"]
                        .as_str()
                        .context("invalid message ID")?
                        .to_owned(),
                    message,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut result = Vec::with_capacity(references.len());
        let mut encoded_bytes = 0usize;
        for (offset, reference) in references.into_iter().enumerate() {
            let id = crate::message_id(&reference.id)?;
            let item = if offset < size {
                delivered
                    .remove(&id)
                    .context("history row missing from snapshot")?
            } else {
                json!({"id":id,"threadId":reference.peer})
            };
            encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(&item)?.len());
            if encoded_bytes > 32 * 1024 * 1024 {
                bail!(codes::PAGINATION_CAPACITY_EXCEEDED);
            }
            result.push(item);
        }
        Ok((result, size))
    }

    /// The messages of a continued page of `view` from `start`, each with
    /// its chat. With `group_pages`, the page ends after the group its last
    /// message is in.
    pub(super) fn continued_message_ids(
        (view, start): (&View, usize),
        subject: Option<&str>,
        limit: usize,
        group_pages: bool,
        reader: &ProfileReader,
    ) -> Result<Vec<(String, String)>> {
        let size = if group_pages {
            let window = view
                .ids
                .iter()
                .skip((start + limit).saturating_sub(1))
                .take(MAX_MEDIA_GROUP_TAIL + 1)
                .map(|id| crate::source_message_id(id))
                .collect::<Result<Vec<_>>>()?;
            page_size(reader, limit, &window)?
        } else {
            limit
        };
        view.ids
            .iter()
            .skip(start)
            .take(size)
            .map(|id| {
                let peer = subject
                    .or_else(|| view.message_threads.get(id).map(String::as_str))
                    .context(codes::INVALID_CURSOR)?;
                Ok((id.clone(), peer.to_owned()))
            })
            .collect()
    }
}
