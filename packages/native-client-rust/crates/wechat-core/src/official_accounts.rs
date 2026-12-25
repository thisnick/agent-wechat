//! Official Accounts listing, profile detail, live attribute refresh (`bizattrsync`),
//! and aggregated multi-article feed over official profile storage.

use crate::account_network::AccountNetworkPermit;
use crate::message_summary::MessageSummary;
use crate::official_account_search::{
    filter_matching_articles, parse_feed_search_terms, parse_list_search_terms,
    raw_content_may_match, FeedScanOutcome, OaSearchFields, MAX_FEED_SEARCH_SCAN_PUSHES,
};
use crate::official_account_types::{
    build_attribute_update, official_account_from_row, official_account_with_update,
};
use crate::{blocking, Core};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::OfficialAccountMessageCursor;
use wechat_protocol::official_accounts::BizReplyInvalid;
use wechat_protocol::{Service, ServiceRejected};

pub use crate::official_account_types::{
    OfficialAccount, OfficialAccountFeed, OfficialAccountFeedItem, OfficialAccountFeedQuery,
    OfficialAccountKind, OfficialAccountList, OfficialAccountMenuItem, OfficialAccountMenuItemKind,
    OfficialAccountSubMenuItem, OfficialAccountsQuery,
};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const FEED_SCAN_BATCH: usize = 200;
const MAX_FEED_SCAN_PAGES: usize = 25;

pub(crate) fn validate_official_account_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 256
            && !id.contains('@')
            && !id.chars().any(|c| c.is_control() || c.is_whitespace()),
        codes::INVALID_OFFICIAL_ACCOUNT
    );
    Ok(())
}

fn checked_limit(limit: Option<u32>) -> Result<usize> {
    let n = limit.map(|v| v as usize).unwrap_or(DEFAULT_LIMIT);
    ensure!((1..=MAX_LIMIT).contains(&n), codes::INVALID_REQUEST);
    Ok(n)
}

#[derive(Serialize, Deserialize)]
struct OffsetCursor {
    offset: usize,
}

fn encode_offset_cursor(offset: usize) -> String {
    let bytes = serde_json::to_vec(&OffsetCursor { offset }).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(bytes)
}

fn decode_offset_cursor(cursor: Option<&str>) -> Result<usize> {
    let Some(raw) = cursor else {
        return Ok(0);
    };
    ensure!(raw.len() <= 512, codes::INVALID_CURSOR);
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .ok()
        .context(codes::INVALID_CURSOR)?;
    let parsed: OffsetCursor = serde_json::from_slice(&bytes)
        .ok()
        .context(codes::INVALID_CURSOR)?;
    Ok(parsed.offset)
}

fn encode_feed_cursor(cursor: &OfficialAccountMessageCursor) -> String {
    let bytes = serde_json::to_vec(cursor).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(bytes)
}

fn decode_feed_cursor(cursor: Option<&str>) -> Result<Option<OfficialAccountMessageCursor>> {
    let Some(raw) = cursor else {
        return Ok(None);
    };
    ensure!(raw.len() <= 2048, codes::INVALID_CURSOR);
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .ok()
        .context(codes::INVALID_CURSOR)?;
    let parsed: OfficialAccountMessageCursor = serde_json::from_slice(&bytes)
        .ok()
        .context(codes::INVALID_CURSOR)?;
    ensure!(parsed.local_id > 0, codes::INVALID_CURSOR);
    Ok(Some(parsed))
}

fn message_cursor(msg: &wechat_profile::Message) -> Option<OfficialAccountMessageCursor> {
    let local_id = msg.id.local_id.parse::<i64>().ok()?;
    (local_id > 0).then(|| OfficialAccountMessageCursor {
        create_time: msg.create_time,
        database: msg.id.database.clone(),
        table: msg.id.table.clone(),
        local_id,
    })
}

impl Core {
    /// List followed Official Accounts from the account's official profile (`contact.db`).
    pub fn official_accounts(
        &self,
        account: &str,
        query: &OfficialAccountsQuery,
    ) -> Result<OfficialAccountList> {
        let limit = checked_limit(query.limit)?;
        let offset = decode_offset_cursor(query.cursor.as_deref())?;
        let terms = parse_list_search_terms(query.q.as_deref())?;
        let reader = self.profile_reader_owned(account)?;
        let rows = reader.official_accounts()?;
        let pinyin_map = if terms.is_empty() {
            BTreeMap::new()
        } else {
            reader.contact_pinyin()?
        };
        let mut items: Vec<OfficialAccount> = rows
            .iter()
            .filter_map(|row| {
                let oa = official_account_from_row(row);
                if query.kind.is_some_and(|kind| oa.kind != kind)
                    || query.starred.is_some_and(|starred| oa.starred != starred)
                {
                    return None;
                }
                if !terms.is_empty() {
                    let fields = OaSearchFields::for_list(&oa, row, pinyin_map.get(&row.username));
                    if !fields.matches_all(&terms) {
                        return None;
                    }
                }
                Some(oa)
            })
            .collect();
        items.sort_by(|a, b| {
            b.starred
                .cmp(&a.starred)
                .then_with(|| {
                    a.display_name
                        .to_lowercase()
                        .cmp(&b.display_name.to_lowercase())
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
        let page: Vec<OfficialAccount> = items.into_iter().skip(offset).take(limit).collect();
        let next_cursor = (offset.saturating_add(page.len()) < total as usize)
            .then(|| encode_offset_cursor(offset + page.len()));
        Ok(OfficialAccountList {
            items: page,
            next_cursor,
            total,
        })
    }

    /// Read one Official Account's profile from `contact.db`.
    pub fn official_account(&self, account: &str, id: &str) -> Result<OfficialAccount> {
        validate_official_account_id(id)?;
        let reader = self.profile_reader_owned(account)?;
        let row = reader
            .official_account(id)?
            .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
        Ok(official_account_from_row(&row))
    }

    /// Refresh a saved Official Account's profile attributes live via `bizattrsync`
    /// and persist the update to `contact.db` when profile writes are enabled.
    pub async fn refresh_official_account(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<OfficialAccount> {
        validate_official_account_id(id)?;
        let target = id.to_owned();
        let core_check = self.clone();
        let account_check = account.to_owned();
        let target_check = target.clone();
        blocking(move || {
            let exists = core_check
                .profile_reader_owned(&account_check)?
                .official_account(&target_check)?
                .is_some();
            ensure!(exists, codes::OFFICIAL_ACCOUNT_NOT_FOUND);
            Ok(())
        })
        .await?;

        self.session_request(account, "official_account_refresh", |fence| {
            let target = target.clone();
            async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                tokio::task::spawn_blocking(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let reply = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .sync_official_account_attributes(&mut state, &target, &[])
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    // Re-verify the logout fence before touching the profile.
                    core.session_state(&account, &fence)?;
                    let existing_row = core
                        .profile_reader_owned(&account)?
                        .official_account(&target)?
                        .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
                    let update = build_attribute_update(
                        &target,
                        existing_row.external_info.as_deref(),
                        &reply,
                    );
                    let options = match core
                        .write_options(&account, &format!("official-account-refresh:{target}"))
                    {
                        Ok(options) => options,
                        Err(error) if codes::PROFILE_WRITES_NOT_ENABLED.is(&error) => {
                            return Ok(official_account_with_update(&existing_row, &update));
                        }
                        Err(error) => return Err(error),
                    };
                    let (location, keys) = core.profile_location_keys(&account)?;
                    let wrote = wechat_profile::apply_official_account_attributes(
                        &location, &keys, &update, &options,
                    )?;
                    if wrote {
                        core.invalidate_profile_reader(&account);
                        let _ = core
                            .store
                            .append_event(&account, &crate::ContactUpdatedEvent::of(&target));
                    }
                    let refreshed = core
                        .profile_reader_owned(&account)?
                        .official_account(&target)?
                        .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
                    Ok(official_account_from_row(&refreshed))
                })
                .await
                .context("account worker stopped")?
            }
        })
        .await
        .map_err(|error| {
            let refused = ServiceRejected::find(&error).is_some_and(|rejected| {
                rejected.service == Service::Biz && !rejected.is_session_rejected()
            });
            if refused {
                error.context(codes::OFFICIAL_ACCOUNT_UPSTREAM_REJECTED)
            } else if error.chain().any(|cause| cause.is::<BizReplyInvalid>()) {
                anyhow::anyhow!(codes::OFFICIAL_ACCOUNT_REPLY_INVALID)
            } else {
                error
            }
        })
    }

    /// Chronological feed of Official Account article pushes across all followed
    /// Official Accounts, or restricted to one account when `account_id` is set.
    /// When `search` is provided, filters locally across saved pushes with a
    /// deterministic push-count scan bound.
    pub fn official_accounts_feed(
        &self,
        account: &str,
        query: &OfficialAccountFeedQuery,
    ) -> Result<OfficialAccountFeed> {
        Ok(self
            .official_accounts_feed_scan(
                account,
                query,
                MAX_FEED_SEARCH_SCAN_PUSHES,
                FEED_SCAN_BATCH,
            )?
            .feed)
    }

    pub(crate) fn official_accounts_feed_scan(
        &self,
        account: &str,
        query: &OfficialAccountFeedQuery,
        max_search_scan_pushes: usize,
        scan_batch_size: usize,
    ) -> Result<FeedScanOutcome> {
        let limit = checked_limit(query.limit)?;
        let search_terms = parse_feed_search_terms(query.search.as_deref())?;
        let searching = search_terms.is_some();
        let mut scan_cursor = decode_feed_cursor(query.cursor.as_deref())?;
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;

        let rows = if let Some(id) = query.account_id.as_deref() {
            validate_official_account_id(id)?;
            let row = reader
                .official_account(id)?
                .context(codes::OFFICIAL_ACCOUNT_NOT_FOUND)?;
            vec![row]
        } else {
            reader.official_accounts()?
        };

        if rows.is_empty() {
            return Ok(FeedScanOutcome {
                feed: OfficialAccountFeed {
                    items: Vec::new(),
                    next_cursor: None,
                    scan_complete: searching.then_some(true),
                },
                #[cfg(test)]
                scanned_pushes: 0,
                #[cfg(test)]
                batches: 0,
                #[cfg(test)]
                xml_parsed: 0,
            });
        }

        let pinyin_map = if searching {
            reader.contact_pinyin()?
        } else {
            BTreeMap::new()
        };
        let accounts: BTreeMap<String, (OfficialAccount, Option<OaSearchFields>)> = rows
            .iter()
            .map(|row| {
                let oa = official_account_from_row(row);
                let fields = searching
                    .then(|| OaSearchFields::for_feed(&oa, row, pinyin_map.get(&row.username)));
                (oa.id.clone(), (oa, fields))
            })
            .collect();

        let chat_ids: Vec<String> = accounts.keys().cloned().collect();
        let max_scan_pushes = if searching {
            max_search_scan_pushes
        } else {
            MAX_FEED_SCAN_PAGES.saturating_mul(scan_batch_size)
        };
        let mut items = Vec::with_capacity(limit);
        let mut last_returned_cursor: Option<OfficialAccountMessageCursor> = None;
        let mut scanned_pushes = 0usize;
        let mut batches = 0usize;
        let mut xml_parsed = 0usize;

        while scanned_pushes < max_scan_pushes {
            let batch_limit = scan_batch_size.min(max_scan_pushes - scanned_pushes);
            let batch = reader.official_account_messages(
                &chat_ids,
                own.as_deref(),
                Some(crate::app_subtypes::MESSAGE_TYPE),
                scan_cursor.as_ref(),
                batch_limit,
            )?;
            batches += 1;
            let batch_len = batch.len();
            for msg in batch {
                scanned_pushes += 1;
                let prev_cursor = scan_cursor.clone();
                let cursor_here = message_cursor(&msg);
                let matched = self.evaluate_feed_message(
                    account,
                    &msg,
                    &accounts,
                    search_terms.as_deref(),
                    &mut xml_parsed,
                )?;
                if let Some(item) = matched {
                    if items.len() == limit {
                        let next_cursor = prev_cursor
                            .as_ref()
                            .or(last_returned_cursor.as_ref())
                            .map(encode_feed_cursor);
                        return Ok(FeedScanOutcome {
                            feed: OfficialAccountFeed {
                                items,
                                next_cursor,
                                scan_complete: searching.then_some(true),
                            },
                            #[cfg(test)]
                            scanned_pushes,
                            #[cfg(test)]
                            batches,
                            #[cfg(test)]
                            xml_parsed,
                        });
                    }
                    items.push(item);
                    last_returned_cursor = cursor_here.clone();
                }
                if cursor_here.is_some() {
                    scan_cursor = cursor_here;
                }
            }
            if batch_len < batch_limit {
                return Ok(FeedScanOutcome {
                    feed: OfficialAccountFeed {
                        items,
                        next_cursor: None,
                        scan_complete: searching.then_some(true),
                    },
                    #[cfg(test)]
                    scanned_pushes,
                    #[cfg(test)]
                    batches,
                    #[cfg(test)]
                    xml_parsed,
                });
            }
        }
        let scan_complete = searching.then_some(items.len() == limit);
        let next_cursor = scan_cursor
            .as_ref()
            .or(last_returned_cursor.as_ref())
            .map(encode_feed_cursor);
        let _ = (batches, xml_parsed);
        Ok(FeedScanOutcome {
            feed: OfficialAccountFeed {
                items,
                next_cursor,
                scan_complete,
            },
            #[cfg(test)]
            scanned_pushes,
            #[cfg(test)]
            batches,
            #[cfg(test)]
            xml_parsed,
        })
    }

    fn evaluate_feed_message(
        &self,
        account: &str,
        msg: &wechat_profile::Message,
        accounts: &BTreeMap<String, (OfficialAccount, Option<OaSearchFields>)>,
        search_terms: Option<&[String]>,
        xml_parsed: &mut usize,
    ) -> Result<Option<OfficialAccountFeedItem>> {
        let Some(peer) = msg.peer.as_deref() else {
            return Ok(None);
        };
        let Some((oa, oa_search)) = accounts.get(peer) else {
            return Ok(None);
        };
        if self.observe_profile_recall(account, msg)?.is_some() {
            return Ok(None);
        }
        let remaining_terms: Vec<&str> = match (search_terms, oa_search) {
            (Some(terms), Some(fields)) => fields.unmatched_terms(terms),
            _ => Vec::new(),
        };
        if search_terms.is_some() {
            let Some(raw) = msg.content.text.as_deref() else {
                return Ok(None);
            };
            if !raw_content_may_match(raw, &remaining_terms) {
                return Ok(None);
            }
        }
        *xml_parsed += 1;
        let Some(app) = crate::quotes::message_app(msg) else {
            return Ok(None);
        };
        let Some(MessageSummary::OfficialAccountArticles {
            account_name,
            items: articles,
            ..
        }) = app.summary
        else {
            return Ok(None);
        };
        let articles = if search_terms.is_some() {
            filter_matching_articles(articles, &remaining_terms, account_name.as_deref())
        } else {
            articles
        };
        if articles.is_empty() {
            return Ok(None);
        }
        let message_id = crate::message_id(&msg.id)?;
        let created_at = (msg.create_time > 0)
            .then(|| chrono::DateTime::from_timestamp(msg.create_time, 0))
            .flatten()
            .map(|dt| dt.to_rfc3339());
        Ok(Some(OfficialAccountFeedItem {
            message_id,
            account_id: oa.id.clone(),
            account_name: account_name.unwrap_or_else(|| oa.display_name.clone()),
            account_kind: oa.kind,
            created_at,
            articles,
        }))
    }
}

#[cfg(test)]
#[path = "official_accounts_tests.rs"]
mod tests;
