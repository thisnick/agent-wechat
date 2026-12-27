use crate::Core;
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{
    KeyFile, ListQuery, MessageQuery, ProfileLocation, ProfileReader, ReadOptions, SourceMessageId,
};

pub fn message_id(id: &SourceMessageId) -> Result<String> {
    Ok(format!(
        "msg_{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(id)?)
    ))
}
pub fn source_message_id(id: &str) -> Result<SourceMessageId> {
    if id.len() > 8192 {
        bail!("invalid message ID");
    }
    let raw = URL_SAFE_NO_PAD.decode(id.strip_prefix("msg_").context("invalid message ID")?)?;
    serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid message ID"))
}
pub fn mentions(source: Option<&str>, own: Option<&str>) -> Value {
    let unknown = || json!({"state":"unknown","userIds":[],"self":null,"all":null,"source":null});
    let Some(source) = source else {
        return unknown();
    };
    if source.len() > 256 * 1024
        || source.to_ascii_uppercase().contains("<!DOCTYPE")
        || source.to_ascii_uppercase().contains("<!ENTITY")
    {
        return unknown();
    }
    let Ok(doc) = roxmltree::Document::parse(source) else {
        return unknown();
    };
    let root = doc.root_element();
    if root.tag_name().name() != "msgsource"
        || root.tag_name().namespace().is_some()
        || doc.descendants().count() > 4096
    {
        return unknown();
    }
    let lists: Vec<_> = root
        .children()
        .filter(|n| {
            n.is_element()
                && n.tag_name().name() == "atuserlist"
                && n.tag_name().namespace().is_none()
        })
        .collect();
    if lists.len() > 1 {
        return unknown();
    }
    if lists
        .iter()
        .any(|n| n.children().any(|child| child.is_element()))
        || doc
            .descendants()
            .any(|n| n.ancestors().take(65).count() > 64)
    {
        return unknown();
    }
    let raw = lists.first().and_then(|n| n.text()).unwrap_or("");
    let ids: Vec<_> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if ids.len() > 128
        || ids
            .iter()
            .any(|s| s.len() > 256 || s.contains(['\0', '\n', '\r']))
    {
        return unknown();
    }
    let all = ids.contains(&"notify@all");
    let users: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| *id != "notify@all")
        .collect();
    json!({"state":"known","userIds":users,"self":own.map(|own|users.contains(&own)),"all":all,"source":"msgsource.atuserlist"})
}
/// The account's profile root and key file path, read from the store once
/// for one check. Nothing keeps them between calls, so the next check sees
/// a changed key file or a removed account (#979).
pub(crate) struct ProfileRecords {
    pub(crate) root: std::path::PathBuf,
    pub(crate) keys: Option<std::path::PathBuf>,
}

/// The error of opening a profile reader. A copy that changed while it was
/// read reports `profile_busy`: the profile is fine and the read can be tried
/// again, unlike a profile that is unavailable (#1137).
pub(crate) fn reader_error(error: wechat_profile::ProfileError) -> anyhow::Error {
    let busy = matches!(error, wechat_profile::ProfileError::SourceChanged);
    let error = anyhow::Error::new(error);
    if busy {
        error.context(codes::PROFILE_BUSY)
    } else {
        error
    }
}

impl Core {
    pub(crate) fn profile_records(&self, account: &str) -> Result<ProfileRecords> {
        Ok(ProfileRecords {
            root: self.store.account(account)?.profile_path,
            keys: self.store.keys_file(account)?,
        })
    }
    pub fn profile_location_keys(&self, account: &str) -> Result<(ProfileLocation, KeyFile)> {
        Self::profile_location_with(&self.profile_records(account)?)
    }
    /// The profile location and keys from records a check already read.
    pub(crate) fn profile_location_with(
        records: &ProfileRecords,
    ) -> Result<(ProfileLocation, KeyFile)> {
        let keys_path = records.keys.as_ref().context(codes::PROFILE_KEYS_MISSING)?;
        let keys = KeyFile::load(keys_path)?;
        let path = if records.root.join("db_storage").is_dir() {
            records.root.clone()
        } else {
            records
                .root
                .join("xwechat_files")
                .join(&keys.account_binding)
        };
        let location = ProfileLocation::new(path)?;
        Ok((location, keys))
    }
    pub fn profile_reader(&self, account: &str) -> Result<ProfileReader> {
        #[cfg(test)]
        self.profile_snapshot_opens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (location, keys) = self.profile_location_keys(account)?;
        ProfileReader::open(
            location,
            keys,
            ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .map_err(reader_error)
    }
    /// Use the request's pinned reader, or retain the account gate for an ordinary view.
    pub(crate) fn profile_reader_owned(
        &self,
        account: &str,
    ) -> Result<std::sync::Arc<ProfileReader>> {
        if let Some((bound, reader)) = &self.snapshot_reader {
            anyhow::ensure!(bound == account, "read snapshot account mismatch");
            return Ok(reader.clone());
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let owned = self.owns_profile(account)?;
        let options = ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        };
        if owned {
            let mut readers = self
                .profile_readers
                .lock()
                .map_err(|_| anyhow::anyhow!("profile reader unavailable"))?;
            // Bound idle descriptors across accounts as well as within a profile.
            if !readers.contains_key(account) && readers.len() >= 4 {
                if let Some(oldest) = readers
                    .iter()
                    .min_by_key(|(_, (used, _))| *used)
                    .map(|(account, _)| account.clone())
                {
                    readers.remove(&oldest);
                }
            }
            let (used, reader) = readers
                .entry(account.into())
                .or_insert_with(|| (std::time::Instant::now(), Default::default()));
            *used = std::time::Instant::now();
            let reader = reader.read(location, keys, options).map_err(reader_error)?;
            return Ok(std::sync::Arc::new(reader));
        }
        #[cfg(test)]
        self.profile_snapshot_opens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(std::sync::Arc::new(
            ProfileReader::open(location, keys, options).map_err(reader_error)?,
        ))
    }
    pub fn read_state_version(
        &self,
        account: &str,
        thread: &str,
        generation: &str,
    ) -> Result<String> {
        Self::read_state_hash(
            thread,
            generation,
            &self.store.read_version(account, thread)?,
        )
    }
    pub(crate) fn read_state_hash(thread: &str, generation: &str, version: &str) -> Result<String> {
        use sha2::{Digest, Sha256};
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(generation, thread, version))?)
        ))
    }
    pub fn profile_schema(&self, account: &str) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        Ok(
            json!({"accountId":account,"sourceGeneration":reader.generation(),"schemas":reader.schemas(),"coverage":reader.coverage()}),
        )
    }
    pub fn threads(&self, account: &str, q: &ListQuery) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let page = reader.threads(q)?;
        let kind = |id: &str| {
            if id.ends_with("@chatroom") {
                "group"
            } else {
                "direct"
            }
        };
        let mut items = self.thread_rows(account, &page.items, reader.generation(), kind)?;
        self.thread_summaries(
            account,
            &mut items,
            &reader,
            self.profile_username(account)?.as_deref(),
        )?;
        Ok(
            json!({"items":items,"nextCursor":page.next_cursor,"sourceGeneration":page.source_generation,"coverage":page.coverage}),
        )
    }
    pub fn contacts(&self, account: &str, q: &ListQuery) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let page = reader.contacts(q)?;
        let mut items:Vec<_>=page.items.into_iter().filter(|c|!c.is_group).map(|c|json!({"id":c.username,"username":c.username,"displayName":c.label,"nickname":c.nickname,"remark":c.remark,"alias":c.alias,"relation":"unknown"})).collect();
        self.classify_peers(account, &mut items, &reader)?;
        Ok(
            json!({"items":items,"nextCursor":page.next_cursor,"sourceGeneration":page.source_generation,"coverage":page.coverage}),
        )
    }
    #[cfg(test)]
    pub(crate) fn profile_groups(&self, account: &str, q: &ListQuery) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let page = reader.groups(q)?;
        let mut items:Vec<_>=page.items.into_iter().map(|g|json!({"id":g.username,"roomId":g.username,"displayName":g.label,"ownerId":g.owner,"announcement":g.announcement})).collect();
        self.classify_peers(account, &mut items, &reader)?;
        Ok(
            json!({"items":items,"nextCursor":page.next_cursor,"sourceGeneration":page.source_generation,"coverage":page.coverage}),
        )
    }
    #[cfg(test)]
    pub(crate) fn group_members(&self, account: &str, room: &str, q: &ListQuery) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let page = reader.group_members(room, q)?;
        let mut items:Vec<_>=page.items.into_iter().map(|m|json!({"id":m.username,"username":m.username,"displayName":m.label,"roomDisplayName":m.room_display_name,"nickname":m.contact.nickname,"alias":m.contact.alias,"mentionName":crate::mention_send::mention_name(&m)})).collect();
        self.classify_peers(account, &mut items, &reader)?;
        Ok(
            json!({"items":items,"nextCursor":page.next_cursor,"sourceGeneration":page.source_generation,"coverage":page.coverage}),
        )
    }
    pub fn messages(
        &self,
        account: &str,
        thread: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let page = reader.messages(&MessageQuery {
            chat: Some(thread.into()),
            own_username: own.clone(),
            limit,
            cursor,
            ..Default::default()
        })?;
        let items = self
            .normalize_recalled_batch(account, page.items, own.as_deref(), &reader)?
            .collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"items":items,"nextCursor":page.next_cursor,"sourceGeneration":page.source_generation,"coverage":page.coverage}),
        )
    }
    /// The saved message with this ID, or `message_not_found` when the profile
    /// has none.
    pub(crate) fn saved_message(
        reader: &ProfileReader,
        id: &str,
        own: Option<&str>,
    ) -> Result<wechat_profile::Message> {
        let id = source_message_id(id).context(codes::MESSAGE_NOT_FOUND)?;
        match reader.message(&id, own) {
            Err(
                wechat_profile::ProfileError::NotCached
                | wechat_profile::ProfileError::InvalidQuery,
            ) => bail!(codes::MESSAGE_NOT_FOUND),
            message => Ok(message?),
        }
    }
    pub fn message(&self, account: &str, id: &str) -> Result<Value> {
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        self.normalize_recalled(
            account,
            reader.message(&source_message_id(id)?, own.as_deref())?,
            own.as_deref(),
            &reader,
        )
    }
    pub(crate) fn image(
        &self,
        account: &str,
        id: &str,
        quality: wechat_profile::ImageQuality,
    ) -> Result<wechat_profile::CachedImage> {
        self.ensure_message_not_recalled(account, id)?;
        let result = self
            .profile_reader_owned(account)?
            .cached_image(&source_message_id(id)?, quality)?;
        self.ensure_message_not_recalled(account, id)?;
        Ok(result)
    }
    pub(crate) fn avatar(&self, account: &str, id: &str) -> Result<wechat_profile::CachedBytes> {
        Ok(self.profile_reader_owned(account)?.avatar(id)?)
    }

    /// Enrich a normalized contact-card message summary with local relationship match,
    /// avatar availability, and (on single-message reads) a session-bound `recipientRef`.
    pub(crate) fn enrich_contact_card_summary(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        msg: &wechat_profile::Message,
        own: Option<&str>,
        include_recipient_ref: bool,
        value: &mut Value,
    ) {
        let Some(raw_content) = msg.content.text.as_deref() else {
            return;
        };
        let stripped = crate::contact_cards::strip_card_sender_prefix(
            msg.peer.as_deref(),
            msg.sender.as_deref(),
            raw_content,
        );
        let Some(parsed) =
            crate::contact_cards::parse_contact_card_detail(msg.message_type, stripped)
        else {
            return;
        };
        let Some(summary) = value.get_mut("summary").and_then(Value::as_object_mut) else {
            return;
        };
        if summary.get("kind").and_then(Value::as_str) != Some("contact_card") {
            return;
        }

        let matched = reader
            .contact_for_request(&parsed.raw_username)
            .ok()
            .flatten();
        let is_self = own.is_some_and(|me| {
            parsed.raw_username == me || matched.as_ref().is_some_and(|c| c.username == me)
        });
        let saved_contact_id = if is_self {
            own.map(str::to_owned)
        } else {
            matched
                .as_ref()
                .filter(|c| crate::contact_requests::contact_relation(c) == "friend")
                .map(|c| c.username.clone())
        };

        if let Some(cid) = &saved_contact_id {
            summary.insert("contactId".into(), json!(cid));
        }
        if is_self {
            summary.insert("isSelf".into(), json!(true));
        }

        let has_avatar = parsed.small_head_url.is_some()
            || parsed.big_head_url.is_some()
            || saved_contact_id
                .as_deref()
                .is_some_and(|cid| reader.avatar(cid).is_ok());
        if has_avatar {
            summary.insert("avatarAvailable".into(), json!(true));
        }

        if include_recipient_ref && !is_self && saved_contact_id.is_none() {
            if let Some(reference) = self.contact_card_recipient_ref(account, &parsed, stripped) {
                summary.insert("recipientRef".into(), json!(reference));
            }
        }
    }

    /// Return the avatar image for a stored contact-card message, proxying and caching
    /// the card's advertised avatar URL server-side when not already cached locally.
    pub(crate) async fn message_card_avatar(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<wechat_profile::CachedBytes> {
        enum CardAvatarPlan {
            Ready(wechat_profile::CachedBytes),
            Download(Vec<String>),
        }

        let account_read = account.to_owned();
        let id_read = id.to_owned();
        let plan = self
            .read(account, move |core| {
                core.ensure_message_not_recalled(&account_read, &id_read)?;
                let reader = core.profile_reader_owned(&account_read)?;
                let own = core.profile_username(&account_read)?;
                let msg = reader.message(&source_message_id(&id_read)?, own.as_deref())?;
                let raw_content = msg
                    .content
                    .text
                    .as_deref()
                    .context(codes::CONTACT_CARD_AVATAR_UNAVAILABLE)?;
                let stripped = crate::contact_cards::strip_card_sender_prefix(
                    msg.peer.as_deref(),
                    msg.sender.as_deref(),
                    raw_content,
                );
                let parsed =
                    crate::contact_cards::parse_message_card_detail(msg.message_type, stripped)
                        .context(codes::CONTACT_CARD_AVATAR_UNAVAILABLE)?;

                // Prefer cached local avatar when the card matches a known local contact or self.
                if let Some(local_id) = own
                    .as_deref()
                    .filter(|me| parsed.raw_username == *me)
                    .map(str::to_owned)
                    .or_else(|| {
                        reader
                            .contact_for_request(&parsed.raw_username)
                            .ok()
                            .flatten()
                            .map(|c| c.username)
                    })
                {
                    if let Ok(cached) = reader.avatar(&local_id) {
                        core.ensure_message_not_recalled(&account_read, &id_read)?;
                        return Ok(CardAvatarPlan::Ready(cached));
                    }
                }

                let mut urls = Vec::new();
                for candidate in [parsed.small_head_url, parsed.big_head_url]
                    .into_iter()
                    .flatten()
                {
                    if !urls.contains(&candidate) {
                        urls.push(candidate);
                    }
                }
                if urls.is_empty() {
                    bail!(codes::CONTACT_CARD_AVATAR_UNAVAILABLE);
                }
                let cached = core
                    .card_avatars
                    .lock()
                    .ok()
                    .and_then(|cache| cache.get(&account_read, &urls));
                if let Some(cached) = cached {
                    core.ensure_message_not_recalled(&account_read, &id_read)?;
                    return Ok(CardAvatarPlan::Ready(cached));
                }
                Ok(CardAvatarPlan::Download(urls))
            })
            .await?;

        let urls = match plan {
            CardAvatarPlan::Ready(cached) => return Ok(cached),
            CardAvatarPlan::Download(urls) => urls,
        };

        let _permit = self.download_permit(account).await?;
        let core = self.clone();
        let account_owned = account.to_owned();
        let id_owned = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let (cached, cache_gen) = core
                .card_avatars
                .lock()
                .map(|cache| {
                    (
                        cache.get(&account_owned, &urls),
                        cache.generation(&account_owned),
                    )
                })
                .unwrap_or((None, 0));
            if let Some(cached) = cached {
                core.ensure_message_not_recalled(&account_owned, &id_owned)?;
                return Ok(cached);
            }

            let mut state = core.account_state(&account_owned)?;
            let mut fetched: Option<(String, Vec<u8>, &'static str)> = None;
            for url in &urls {
                match core.upstream.download_avatar(&mut state, url) {
                    Ok(bytes) => {
                        if let Some(media_type) = detect_image_media_type(&bytes) {
                            fetched = Some((url.clone(), bytes, media_type));
                            break;
                        }
                    }
                    Err(error) if crate::runtime::authentication_required(&error) => {
                        return Err(error);
                    }
                    Err(_) => continue,
                }
            }
            let (url, bytes, media_type) =
                fetched.context(codes::CONTACT_CARD_AVATAR_UNAVAILABLE)?;
            let sha256 = format!("{:x}", Sha256::digest(&bytes));
            let cached = wechat_profile::CachedBytes {
                media_type: media_type.to_owned(),
                sha256,
                bytes,
                source_database: "card-avatar-cache".into(),
                source_table: "contact_card".into(),
            };
            if let Ok(mut cache) = core.card_avatars.lock() {
                cache.insert(&account_owned, url, cache_gen, cached.clone());
            }
            core.ensure_message_not_recalled(&account_owned, &id_owned)?;
            Ok(cached)
        })
        .await
        .context("account worker stopped")?
    }
}

const CARD_AVATAR_MAX_ENTRIES: usize = 128;
const CARD_AVATAR_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Bounded in-memory cache of proxied contact-card avatar images with per-account
/// logout/clear generations so an in-flight download cannot re-populate after sign-out.
pub(crate) struct CardAvatarCache {
    entries: std::collections::VecDeque<((String, String), wechat_profile::CachedBytes)>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    generations: std::collections::BTreeMap<String, u64>,
}

impl Default for CardAvatarCache {
    fn default() -> Self {
        Self::with_limits(CARD_AVATAR_MAX_ENTRIES, CARD_AVATAR_MAX_BYTES)
    }
}

impl CardAvatarCache {
    fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: std::collections::VecDeque::new(),
            total_bytes: 0,
            max_entries,
            max_bytes,
            generations: std::collections::BTreeMap::new(),
        }
    }

    pub(crate) fn generation(&self, account: &str) -> u64 {
        self.generations.get(account).copied().unwrap_or(0)
    }

    pub(crate) fn get(
        &self,
        account: &str,
        urls: &[String],
    ) -> Option<wechat_profile::CachedBytes> {
        urls.iter().find_map(|url| {
            self.entries
                .iter()
                .find(|((acct, cached_url), _)| acct == account && cached_url == url)
                .map(|(_, value)| value.clone())
        })
    }

    pub(crate) fn insert(
        &mut self,
        account: &str,
        url: String,
        expected_generation: u64,
        value: wechat_profile::CachedBytes,
    ) {
        if self.generation(account) != expected_generation {
            return;
        }
        let entry_bytes = value.bytes.len();
        if entry_bytes > self.max_bytes || self.max_entries == 0 {
            return;
        }
        if self
            .entries
            .iter()
            .any(|((acct, cached_url), _)| acct == account && cached_url == &url)
        {
            return;
        }
        while self.entries.len() >= self.max_entries
            || self.total_bytes.saturating_add(entry_bytes) > self.max_bytes
        {
            let Some((_, evicted)) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        self.entries.push_back(((account.to_owned(), url), value));
    }

    pub(crate) fn clear_account(&mut self, account: &str) {
        let next = self.generation(account).wrapping_add(1);
        self.generations.insert(account.to_owned(), next);
        self.entries.retain(|((acct, _), _)| acct != account);
        self.total_bytes = self.entries.iter().map(|(_, v)| v.bytes.len()).sum();
    }
}

fn detect_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The text of a notice that is stored as text, not XML. Names in it may hold any character but
/// the C0 controls other than tab and line breaks.
pub(crate) fn plain_system_notice(text: &str) -> Option<&str> {
    (!text.trim().is_empty()
        && text.len() <= 16 * 1024
        && !crate::system_notices::is_raw_markup(text)
        && !text
            .chars()
            .any(|c| c < ' ' && !matches!(c, '\n' | '\r' | '\t')))
    .then_some(text)
}

pub(crate) fn normalized_message(
    account: &str,
    msg: wechat_profile::Message,
    own: Option<&str>,
    generation: &str,
) -> Result<Value> {
    let thread = msg.peer.clone();
    let media_group = msg.media_group();
    let results = crate::runtime::message_results::saved_results(&msg)?;
    let system = matches!(msg.message_type, 10000 | 10002);
    let mut text = if msg.message_type == 1 {
        msg.content.text.clone()
    } else if msg.message_type == 10000 {
        msg.content.text.as_deref().and_then(|text| {
            plain_system_notice(text)
                .map(str::to_owned)
                .or_else(|| crate::system_notices::stored_notice(text, own))
        })
    } else {
        None
    };
    if !system && thread.as_ref().is_some_and(|s| s.ends_with("@chatroom")) {
        if let (Some(sender), Some(body)) = (&msg.sender, &text) {
            if !sender.is_empty() {
                if let Some(rest) = body.strip_prefix(&format!("{sender}:\n")) {
                    text = Some(rest.to_owned());
                }
            }
        }
    }
    let created = chrono::DateTime::from_timestamp(msg.create_time, 0).map(|d| d.to_rfc3339());
    let app = crate::quotes::message_app_for(&msg, own);
    let location = crate::locations::message_location(&msg);
    let mut summary = crate::message_summary::parse_non_app_message_summary(&msg, own);
    if let Some(item) = &summary {
        text = Some(item.fallback_body());
    }
    if let Some(location) = &location {
        text = Some(location.body());
    }
    let forwarded = crate::quotes::forwarded_message(&msg);
    let app_type = (msg.message_type == 49)
        .then(|| {
            let stored = msg.local_type.parse::<u64>().unwrap_or(0) >> 32;
            if stored > 0 {
                Some(stored)
            } else if let Some(app) = app.as_ref() {
                Some(app.subtype as u64)
            } else if let Some(forwarded) = forwarded.as_ref() {
                u64::try_from(forwarded.subtype).ok()
            } else {
                None
            }
        })
        .flatten();
    let quote = app
        .as_ref()
        .filter(|a| a.subtype == 57)
        .and_then(|a| crate::quotes::embedded_quote(a, own));
    let parsed_link = app.as_ref().and_then(|a| a.link.as_ref());
    let link = parsed_link.map(|l| &l.card);
    if let Some(parsed) = parsed_link {
        text = Some(parsed.body());
    }
    if let Some(app_summary) = app.as_ref().and_then(|a| a.summary.as_ref()) {
        summary = Some(app_summary.clone());
    }
    if let Some(body) = app.as_ref().and_then(|a| a.text.as_ref()) {
        text = Some(body.clone());
    }
    let chat_history = forwarded.map(|forwarded| {
        text = Some(crate::forwarded::body(&forwarded));
        forwarded.history
    });
    // System notices may carry a transport peer in the official row. That
    // peer is not the author of the notice. Recall normalization separately
    // restores an original author only when its own evidence establishes one.
    let sender = if system { None } else { msg.sender };
    let direction = if system {
        None
    } else {
        msg.outgoing
            .map(|out| if out { "outgoing" } else { "incoming" })
    };
    let mut value = json!({"id":message_id(&msg.id)?,"accountId":account,"threadId":thread,"peerId":thread,"serverId":msg.server_message_id,"senderId":sender,"direction":direction,"type":msg.message_type,"appMessageType":app_type,"quote":quote,"link":link,"body":text,"createdAt":created,"mentions":mentions(msg.source.text.as_deref(),own),"media":[],"version":generation,"projection":"official-profile"});
    if let Some(fields) = value.as_object_mut() {
        fields.extend(results);
    }
    if let Some(location) = location {
        value["location"] = serde_json::to_value(location)?;
    }
    if let Some(summary) = summary {
        value["summary"] = serde_json::to_value(summary)?;
    }
    if let Some(reminder) = app.as_ref().and_then(|a| a.reminder.as_ref()).filter(|r| {
        crate::due_reminders::allows_reminder_target(
            thread.as_deref(),
            msg.outgoing,
            msg.server_message_id.as_deref(),
            r,
        )
    }) {
        value["reminder"] = serde_json::to_value(reminder)?;
    }
    if let Some(history) = chat_history.flatten() {
        value["chatHistory"] = serde_json::to_value(history)?;
    }
    if let Some(group) = media_group {
        value["mediaGroup"] = json!({"id": group.id, "count": group.count, "type": group.kind});
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_system_notices_keep_their_text_without_attributing_a_transport_peer() {
        use wechat_profile::{DecodeState, DecodedField, Message};
        let field = |text| DecodedField {
            text,
            state: DecodeState::Utf8,
            compression_flag: None,
        };
        let mut message = Message {
            id: SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_example".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("42".into()),
            server_id_signed: Some("42".into()),
            peer: Some("peer".into()),
            sender: Some("peer".into()),
            outgoing: Some(false),
            message_type: 10000,
            local_type: "10000".into(),
            create_time: 100,
            sort_seq: None,
            content: field(Some("Location sharing has ended.".into())),
            source: field(None),
            raw_fields: Default::default(),
        };
        let value = normalized_message("example", message.clone(), Some("self"), "1").unwrap();
        assert_eq!(value["body"], "Location sharing has ended.");
        assert!(value["senderId"].is_null() && value["direction"].is_null());
        for plain in [
            "You changed the group name to \"Sprint -> Q2\"",
            "You changed the group name to \"Book <club>\"",
            "\"<Ada>\" joined the group chat",
        ] {
            message.content.text = Some(plain.into());
            let shown = normalized_message("example", message.clone(), Some("self"), "1").unwrap();
            assert_eq!(shown["body"], plain);
            assert!(shown["senderId"].is_null() && shown["direction"].is_null());
        }
        for text in [
            "<sysmsg><private>transport</private></sysmsg>".into(),
            "synthetic_room@chatroom:\n<sysmsg type=\"unknown\"><k>v</k></sysmsg>".into(),
            "<?xml version=\"1.0\"?><sysmsg/>".into(),
            "You recalled a message <a href=\"weixin://revoke_edit\">Edit</a>".into(),
            "You invited Ada <_wc_custom_link_ href=\"x\">Undo</_wc_custom_link_>".into(),
            "invalid\0notice".into(),
            "x".repeat(16385),
        ] {
            message.content.text = Some(text);
            assert!(
                normalized_message("example", message.clone(), Some("self"), "1").unwrap()["body"]
                    .is_null()
            );
        }
        message.content.text = Some("Ordinary text".into());
        message.message_type = 1;
        message.local_type = "1".into();
        let ordinary = normalized_message("example", message.clone(), Some("self"), "1").unwrap();
        assert_eq!(ordinary["senderId"], "peer");
        assert_eq!(ordinary["direction"], "incoming");
        message.message_type = 10002;
        message.local_type = "10002".into();
        let control = normalized_message("example", message, Some("self"), "1").unwrap();
        assert!(
            control["body"].is_null()
                && control["senderId"].is_null()
                && control["direction"].is_null()
        );
    }
    #[test]
    fn mentions_use_exact_direct_source_ids() {
        assert_eq!(
            mentions(
                Some("<msgsource><atuserlist><![CDATA[self,other]]></atuserlist></msgsource>"),
                Some("self")
            )["self"],
            true
        );
        assert_eq!(
            mentions(
                Some("<msgsource><atuserlist>self-more</atuserlist></msgsource>"),
                Some("self")
            )["self"],
            false
        );
        assert_eq!(
            mentions(
                Some("<msgsource><quote><atuserlist>self</atuserlist></quote></msgsource>"),
                Some("self")
            )["self"],
            false
        );
        assert_eq!(mentions(Some("@self"), Some("self"))["state"], "unknown");
        assert_eq!(
            mentions(Some("<!DOCTYPE x><msgsource/>"), Some("self"))["state"],
            "unknown"
        );
        assert_eq!(mentions(Some("<msgsource/>"), Some("self"))["all"], false);
        let all = mentions(
            Some("<msgsource><atuserlist>notify@all,other</atuserlist></msgsource>"),
            Some("self"),
        );
        assert_eq!(all["all"], true);
        assert_eq!(all["self"], false);
        assert_eq!(all["userIds"], json!(["other"]));
        for invalid in ["<msgsource><atuserlist>self<x/></atuserlist></msgsource>", "<msgsource><atuserlist>self</atuserlist><atuserlist>notify@all</atuserlist></msgsource>"] {
            assert_eq!(mentions(Some(invalid), Some("self"))["state"], "unknown");
        }
    }

    #[test]
    fn active_group_contact_cards_emit_summary_and_fallback_body() {
        use wechat_profile::{DecodeState, DecodedField, Message};
        for (peer, sender) in [
            ("room@chatroom", "wxid_sender"),
            ("room@im.chatroom", "sender@openim"),
        ] {
            let msg = Message {
                id: SourceMessageId {
                    database: "message/message_0.db".into(),
                    table: "Msg_synthetic".into(),
                    local_id: "1".into(),
                },
                server_message_id: Some("100".into()),
                server_id_signed: None,
                peer: Some(peer.into()),
                sender: Some(sender.into()),
                outgoing: Some(false),
                message_type: 42,
                local_type: "42".into(),
                create_time: 1_700_000_000,
                sort_seq: None,
                content: DecodedField {
                    text: Some(format!(
                        "{sender}:\n<msg username='wxid_card' nickname='Alice'/>"
                    )),
                    state: DecodeState::Utf8,
                    compression_flag: None,
                },
                source: DecodedField {
                    text: None,
                    state: DecodeState::Null,
                    compression_flag: None,
                },
                raw_fields: Default::default(),
            };
            let normalized =
                normalized_message("acct", msg.clone(), Some("wxid_self"), "gen1").unwrap();
            assert_eq!(normalized["body"], "[Shared contact]\nAlice");
            assert_eq!(normalized["summary"]["kind"], "contact_card");
            assert_eq!(normalized["summary"]["nickname"], "Alice");
            assert_eq!(normalized["summary"]["username"], "wxid_card");

            // Group contact cards still parse when sender metadata is absent in Name2Id.
            let mut without_sender = msg;
            without_sender.sender = None;
            let normalized_without_sender =
                normalized_message("acct", without_sender, Some("wxid_self"), "gen1").unwrap();
            assert_eq!(normalized_without_sender["summary"]["kind"], "contact_card");
            assert_eq!(normalized_without_sender["summary"]["nickname"], "Alice");
        }
    }

    #[test]
    fn card_avatar_cache_enforces_byte_budget_and_logout_generations() {
        let mut cache = CardAvatarCache::with_limits(8, 10);
        let blob = |len: usize| wechat_profile::CachedBytes {
            media_type: "image/jpeg".into(),
            sha256: "00".into(),
            bytes: vec![0xAA; len],
            source_database: "card-avatar-cache".into(),
            source_table: "contact_card".into(),
        };
        let gen0 = cache.generation("acct");
        cache.insert("acct", "https://example.test/1".into(), gen0, blob(6));
        cache.insert("acct", "https://example.test/2".into(), gen0, blob(6));
        // Second 6-byte insert evicts the first to stay within the 10-byte cap.
        assert!(cache
            .get("acct", &["https://example.test/1".into()])
            .is_none());
        assert!(cache
            .get("acct", &["https://example.test/2".into()])
            .is_some());

        // Clear bumps the account generation so an in-flight download captured at gen0 cannot re-insert.
        cache.clear_account("acct");
        assert!(cache
            .get("acct", &["https://example.test/2".into()])
            .is_none());
        cache.insert("acct", "https://example.test/stale".into(), gen0, blob(4));
        assert!(cache
            .get("acct", &["https://example.test/stale".into()])
            .is_none());

        let gen1 = cache.generation("acct");
        cache.insert("acct", "https://example.test/fresh".into(), gen1, blob(4));
        assert!(cache
            .get("acct", &["https://example.test/fresh".into()])
            .is_some());
    }

    /// #1137: a reader whose copy changed while it was read is busy and safe
    /// to retry; every other reader error keeps its own cause.
    #[test]
    fn a_reader_that_saw_the_profile_change_is_busy() {
        use wechat_profile::ProfileError;
        let busy = super::reader_error(ProfileError::SourceChanged);
        assert_eq!(
            wechat_error::ErrorCode::of(&busy),
            Some(codes::PROFILE_BUSY)
        );
        assert!(matches!(
            busy.downcast_ref::<ProfileError>(),
            Some(ProfileError::SourceChanged)
        ));
        let other = super::reader_error(ProfileError::InvalidProfile);
        assert_eq!(wechat_error::ErrorCode::of(&other), None);
    }
}
