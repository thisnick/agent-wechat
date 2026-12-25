//! Filtering stored favorites by star state (`<startype>` in `fav_db_item.content`)
//! with opaque cursor pagination over [`wechat_profile::ProfileReader::favorite_items`].
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use wechat_profile::{FavoriteQuery, ProfileError, ProfileReader};

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const MAX_CURSOR: usize = 1024;
const BATCH_LIMIT: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StarredCursor {
    version: u8,
    query: String,
    batch_cursor: Option<String>,
    time: i64,
    local_id: i64,
}

fn query_hash(item_type: Option<i32>, tag: Option<u32>, starred: bool) -> String {
    // Prefix with "starred|" so hashes never collide with wechat-profile's unfiltered cursors.
    let filters = format!("starred|{item_type:?}|{tag:?}|{starred}");
    let digest = Sha256::digest(filters.as_bytes());
    format!("{digest:x}")[..32].to_owned()
}

fn decode_cursor(cursor: &str, expected_query: &str) -> Result<(Option<String>, i64, i64)> {
    if cursor.len() > MAX_CURSOR {
        return Err(ProfileError::InvalidCursor.into());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| ProfileError::InvalidCursor)?;
    let parsed: StarredCursor =
        serde_json::from_slice(&bytes).map_err(|_| ProfileError::InvalidCursor)?;
    if parsed.version != 1 || parsed.query != expected_query {
        return Err(ProfileError::InvalidCursor.into());
    }
    Ok((parsed.batch_cursor, parsed.time, parsed.local_id))
}

fn encode_cursor(
    query: String,
    batch_cursor: Option<String>,
    time: i64,
    local_id: i64,
) -> Result<String> {
    let cursor = StarredCursor {
        version: 1,
        query,
        batch_cursor,
        time,
        local_id,
    };
    let bytes = serde_json::to_vec(&cursor).map_err(|_| ProfileError::InvalidCursor)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Validated query parameters for filtering stored favorites by star state.
pub(super) struct StarredQuery {
    item_type: Option<i32>,
    tag: Option<u32>,
    want_starred: bool,
    limit: usize,
    hash: String,
    batch_cursor: Option<String>,
    after_time: i64,
    after_local_id: i64,
}

/// Validates limit and cursor before opening the profile database.
pub(super) fn parse_starred_query(
    item_type: Option<i32>,
    tag: Option<u32>,
    want_starred: bool,
    limit: Option<usize>,
    cursor: Option<&str>,
) -> Result<StarredQuery> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ProfileError::InvalidQuery.into());
    }
    let hash = query_hash(item_type, tag, want_starred);
    let (batch_cursor, after_time, after_local_id) = match cursor {
        Some(raw) => decode_cursor(raw, &hash)?,
        None => (None, i64::MAX, i64::MAX),
    };
    Ok(StarredQuery {
        item_type,
        tag,
        want_starred,
        limit,
        hash,
        batch_cursor,
        after_time,
        after_local_id,
    })
}

/// One page of stored favorites matching `query.want_starred`, newest change first.
/// Items whose `<favitem>` XML has no `<startype>` (or whose details are still
/// pending) have `starred: None` and are left out for both `true` and `false`.
pub(super) fn stored_favorites_by_star(
    reader: &ProfileReader,
    query: StarredQuery,
    tags: &BTreeMap<u32, String>,
) -> Result<(Vec<FavoriteSummary>, Option<String>)> {
    let StarredQuery {
        item_type,
        tag,
        want_starred,
        limit,
        hash,
        mut batch_cursor,
        after_time,
        after_local_id,
    } = query;

    let mut items = Vec::with_capacity(limit);
    let mut last_pos: Option<(Option<String>, i64, i64)> = None;
    let mut has_more = false;

    loop {
        let current_batch_cursor = batch_cursor.clone();
        let page = reader.favorite_items(&FavoriteQuery {
            item_type,
            tag,
            // Pending items have empty XML and therefore `starred: None`.
            include_without_details: false,
            limit: Some(BATCH_LIMIT),
            cursor: batch_cursor,
        })?;
        for item in &page.items {
            let time = i64::from(item.update_time);
            if time > after_time || (time == after_time && item.local_id >= after_local_id) {
                continue;
            }
            let summary = view::favorite(item, tags).summary;
            if summary.starred != Some(want_starred) {
                continue;
            }
            if items.len() == limit {
                has_more = true;
                break;
            }
            last_pos = Some((current_batch_cursor.clone(), time, item.local_id));
            items.push(summary);
        }
        if has_more {
            break;
        }
        match page.next_cursor {
            Some(next) => batch_cursor = Some(next),
            None => break,
        }
    }

    let next_cursor = match last_pos {
        Some((cursor_before_batch, time, local_id)) if has_more => {
            Some(encode_cursor(hash, cursor_before_batch, time, local_id)?)
        }
        _ => None,
    };
    Ok((items, next_cursor))
}
