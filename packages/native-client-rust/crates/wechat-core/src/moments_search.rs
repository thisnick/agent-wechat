//! Strictly local-only text search over stored Moments in `sns/sns.db`.
//!
//! Scans `SnsTimeLine` newest-first by unsigned 64-bit `tid` with a
//! deterministic per-page row budget (never elapsed time), excludes locally
//! deleted own posts, never contacts WeChat, and builds no parallel index or
//! sidecar copy.
use super::*;
use crate::search_text::{
    all_terms_match_fields, push_opt_field, raw_xml_precheck_passes, ContactTermMatches,
};
use std::collections::HashMap;
use wechat_profile::{MomentCard, MomentCardKind, ProfileReader, StoredMomentRow};

/// Maximum `SnsTimeLine` rows scanned per search page before returning
/// `scanComplete: false` with `next` at the last scanned `tid`.
pub(crate) const MAX_MOMENT_SEARCH_SCAN_ROWS: usize = 2_000;
const BATCH_SIZE: usize = 250;

/// Deterministic scan counters returned alongside search results for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MomentSearchStats {
    pub(crate) scanned_rows: usize,
    pub(crate) batches: usize,
    pub(crate) xml_parsed: usize,
}

struct MatchedMoment {
    tid: u64,
    post: MomentPost,
    card: Option<MomentCard>,
}

/// Collect normalized searchable user fields of a parsed Moment post.
/// XML tag names, media CDN URLs, private query parameters and deleted
/// comments are never included.
fn moment_searchable_fields(post: &MomentPost, share: Option<&crate::MomentShare>) -> Vec<String> {
    let mut fields = Vec::new();
    push_opt_field(&mut fields, Some(post.content_desc.as_str()));
    push_opt_field(&mut fields, Some(post.username.as_str()));
    push_opt_field(&mut fields, Some(post.extra.nickname.as_str()));
    if let Some(share) = share {
        push_opt_field(&mut fields, Some(share.title.as_str()));
        push_opt_field(&mut fields, share.subtitle.as_deref());
        push_opt_field(&mut fields, share.source.as_deref());
        push_opt_field(&mut fields, share.album.as_deref());
        push_opt_field(&mut fields, share.url.as_deref());
    }
    if let Some(location) = &post.location {
        push_opt_field(&mut fields, Some(location.poi_name.as_str()));
        push_opt_field(&mut fields, Some(location.city.as_str()));
        push_opt_field(&mut fields, Some(location.poi_address.as_str()));
    }
    for comment in post.extra.comments.iter().filter(|c| !c.deleted) {
        push_opt_field(&mut fields, Some(comment.content.as_str()));
        push_opt_field(&mut fields, Some(comment.nickname.as_str()));
        push_opt_field(&mut fields, Some(comment.username.as_str()));
    }
    fields
}

/// Two-stage match for one stored `SnsTimeLine` row:
/// 1a. Skip own posts with a local deletion receipt; resolve author against
///     `contact.db` display names, remarks, aliases and pinyin.
/// 1b. Fast normalized raw-UTF8 pre-check on `SnsTimeLine.content` for
///     remaining terms (bypassed for XML-special chars or author-satisfied terms).
/// 2. Parse `MomentPost` (and optional `MomentCard`) and verify every remaining
///    term against user-visible post, share, location, author and comment fields.
fn match_moment_candidate(
    core: &Core,
    account: &str,
    own: Option<&str>,
    row: &StoredMomentRow,
    terms: &[String],
    contacts: &ContactTermMatches,
    stats: &mut MomentSearchStats,
) -> Result<Option<MatchedMoment>> {
    if own == Some(row.user_name.as_str()) && core.has_deletion_receipt(account, row.tid)? {
        return Ok(None);
    }
    let remaining: Vec<(usize, &str)> = terms
        .iter()
        .enumerate()
        .filter(|(idx, term)| !contacts.matches_user(*idx, term, &row.user_name))
        .map(|(idx, term)| (idx, term.as_str()))
        .collect();
    if row.content.is_empty() {
        return Ok(None);
    }
    if !remaining.is_empty() && !row.user_name.is_empty() {
        let remaining_strs: Vec<&str> = remaining.iter().map(|(_, t)| *t).collect();
        if !raw_xml_precheck_passes(&row.content, &remaining_strs) {
            return Ok(None);
        }
    }
    stats.xml_parsed += 1;
    let Ok(post) = MomentPost::parse(&row.content) else {
        return Ok(None);
    };
    if row.user_name.is_empty()
        && own == Some(post.username.as_str())
        && core.has_deletion_receipt(account, row.tid)?
    {
        return Ok(None);
    }
    let card = MomentCardKind::of_content_type(post.content_type)
        .and_then(|_| MomentCard::parse(&row.content).ok().flatten());
    if !remaining.is_empty() {
        let share = moments_view::share(&post, card.as_ref());
        let fields = moment_searchable_fields(&post, share.as_ref());
        let still_needed: Vec<&str> = remaining
            .iter()
            .filter(|(idx, term)| {
                !(row.user_name.is_empty() && contacts.matches_user(*idx, term, &post.username))
            })
            .map(|(_, term)| *term)
            .collect();
        if !all_terms_match_fields(&still_needed, &fields) {
            return Ok(None);
        }
    }
    Ok(Some(MatchedMoment {
        tid: row.tid,
        post,
        card,
    }))
}

/// Build full API `Moment` payloads for the matched rows on this page.
fn hydrate_matched(
    reader: &ProfileReader,
    own: Option<&str>,
    matched: Vec<MatchedMoment>,
) -> Result<Vec<Moment>> {
    if matched.is_empty() {
        return Ok(Vec::new());
    }
    let tids: Vec<u64> = matched.iter().map(|m| m.tid).collect();
    let pinned = moments_view::pinned(reader, own, &tids)?;
    let posts: Vec<(u64, &MomentPost)> = matched.iter().map(|m| (m.tid, &m.post)).collect();
    let channels = moments_view::channels_posts(reader, posts.iter().copied())?;
    let places = moments_view::place_ids(reader, posts.iter().copied())?;
    let files = moments_view::media_files(reader, posts)?;
    let mut cards: HashMap<u64, MomentCard> = matched
        .iter()
        .filter_map(|m| Some((m.tid, m.card.clone()?)))
        .collect();
    let mut items = Vec::with_capacity(matched.len());
    for entry in matched {
        let card = cards.remove(&entry.tid);
        let mut moment = moments_view::moment(
            &entry.post,
            card.as_ref(),
            channels.get(&entry.tid),
            files.get(&entry.tid),
            places.get(&entry.tid).map(String::as_str),
            own,
        );
        moment.pinned = pinned.contains(&entry.tid);
        items.push(moment);
    }
    Ok(items)
}

impl Core {
    /// Strictly local-only Moments search over `sns/sns.db`. Never contacts
    /// WeChat or requires an active session.
    pub(super) async fn search_moments(
        self: &Arc<Self>,
        account: &str,
        query: MomentQuery,
    ) -> Result<MomentPage> {
        let MomentQuery {
            timeline,
            before,
            limit,
            search,
            ..
        } = query;
        let terms = search.context(codes::INVALID_MOMENTS_REQUEST)?;
        let owned = account.to_owned();
        self.read(account, move |core| {
            let (page, _) = core.search_moments_with_budget(
                &owned,
                &timeline,
                before,
                limit,
                &terms,
                MAX_MOMENT_SEARCH_SCAN_ROWS,
            )?;
            Ok(page)
        })
        .await
    }

    /// Execute one bounded Moments search page inside an already-opened read
    /// view, returning both the API page and deterministic scan counters.
    pub(crate) fn search_moments_with_budget(
        &self,
        account: &str,
        timeline: &MomentTimeline,
        before: Option<u64>,
        limit: usize,
        terms: &[String],
        max_scan_rows: usize,
    ) -> Result<(MomentPage, MomentSearchStats)> {
        ensure!(max_scan_rows > 0, codes::INVALID_MOMENTS_REQUEST);
        let author = match timeline {
            MomentTimeline::Feed => None,
            MomentTimeline::Album(user) => Some(user.as_str()),
        };
        let own = self.profile_username(account)?;
        let reader = self.profile_reader_owned(account)?;
        let album_end = self.album_end(account, timeline);
        let terminal_tid = album_end.as_ref().map(|end| end.below);
        let coverage = reader.stored_moments_coverage(author, terminal_tid)?;
        let partial = !coverage.has_database || coverage.has_gaps || album_end.is_none();
        if !coverage.has_database {
            return Ok((
                MomentPage {
                    items: Vec::new(),
                    next: None,
                    notice: None,
                    scan_complete: Some(true),
                    saved_count: Some(0),
                    partial: Some(true),
                },
                MomentSearchStats::default(),
            ));
        }
        let contacts = ContactTermMatches::build(&reader, terms)?;

        let mut stats = MomentSearchStats::default();
        let mut matched: Vec<MatchedMoment> = Vec::new();
        let mut batch_before = before;
        let mut last_scanned_tid: Option<u64> = None;
        let mut has_more_matches = false;
        let mut exhausted = false;

        while stats.scanned_rows < max_scan_rows {
            let take = (max_scan_rows - stats.scanned_rows).min(BATCH_SIZE);
            // Fetch one extra row to tell whether older rows remain at budget.
            let batch = reader.stored_timeline_rows(author, batch_before, take + 1)?;
            stats.batches += 1;
            let more_in_table = batch.len() > take;
            if batch.is_empty() {
                exhausted = true;
                break;
            }
            for row in batch.into_iter().take(take) {
                stats.scanned_rows += 1;
                last_scanned_tid = Some(row.tid);
                if let Some(hit) = match_moment_candidate(
                    self,
                    account,
                    own.as_deref(),
                    &row,
                    terms,
                    &contacts,
                    &mut stats,
                )? {
                    if matched.len() == limit {
                        has_more_matches = true;
                        break;
                    }
                    matched.push(hit);
                }
            }
            if has_more_matches {
                break;
            }
            if !more_in_table {
                exhausted = true;
                break;
            }
            batch_before = last_scanned_tid;
        }

        let (next, scan_complete) = if has_more_matches {
            (matched.last().map(|m| m.tid.to_string()), true)
        } else if exhausted {
            (None, true)
        } else {
            (last_scanned_tid.map(|tid| tid.to_string()), false)
        };
        let items = hydrate_matched(&reader, own.as_deref(), matched)?;
        Ok((
            MomentPage {
                items,
                next,
                notice: None,
                scan_complete: Some(scan_complete),
                saved_count: Some(coverage.saved_count),
                partial: Some(partial),
            },
            stats,
        ))
    }
}

#[cfg(test)]
#[path = "moments_search_tests.rs"]
mod tests;
