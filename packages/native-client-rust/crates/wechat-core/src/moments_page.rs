//! One page of the feed or an album as the profile stores it: the posts in
//! list order, down to the first gap or to where WeChat said the list ends.
use super::*;

/// The stored page of `timeline` below `before`, at most `limit` posts,
/// ending where `end` says the list ends. With `past_gaps`, a gap ends
/// neither the page nor the list, as nothing is read there from the server.
pub(super) fn stored_page(
    core: &Core,
    account: &str,
    timeline: &MomentTimeline,
    before: Option<u64>,
    limit: usize,
    end: Option<ListEnd>,
    past_gaps: bool,
) -> Result<MomentPage> {
    let own = core.profile_username(account)?;
    let reader = core.profile_reader_owned(account)?;
    let rows = if past_gaps {
        reader.stored_moments(timeline, before, limit)?
    } else {
        reader.moments(timeline, before, limit)?
    };
    let tids: Vec<u64> = rows.iter().map(|r| r.tid).collect();
    let pinned = moments_view::pinned(&reader, own.as_deref(), &tids)?;
    let posts: Vec<_> = rows
        .iter()
        .filter_map(|r| Some((r.tid, r.post.as_ref()?)))
        .collect();
    let cards = moments_view::cards(&reader, posts.iter().copied())?;
    let channels = moments_view::channels_posts(&reader, posts.iter().copied())?;
    let places = moments_view::place_ids(&reader, posts.iter().copied())?;
    let files = moments_view::media_files(&reader, posts)?;
    let full = rows.len() == limit;
    let mut items = Vec::new();
    let mut last = None;
    let mut ended = false;
    for row in rows {
        // This account's post deleted within the last 30 days can
        // stay in its album until the album's next read drops it;
        // lists never show it.
        if let Some(post) = &row.post {
            let mine = own.as_deref() == Some(post.username.as_str());
            let deleted = (mine && core.has_deletion_receipt(account, row.tid)?)
                || core.has_deleted_listed(account, row.tid)?;
            if !deleted {
                let card = cards.get(&row.tid);
                let channels_post = channels.get(&row.tid);
                let offered = files.get(&row.tid);
                let mut moment = moments_view::moment(
                    post,
                    card,
                    channels_post,
                    offered,
                    places.get(&row.tid).map(String::as_str),
                    own.as_deref(),
                );
                moment.pinned = pinned.contains(&row.tid);
                items.push(moment);
            }
        }
        let gap = row.break_flag != 0 && !past_gaps;
        last = Some((row.tid, gap));
        // The server said the list ends at this post.
        ended = end.as_ref().is_some_and(|end| end.below == row.tid);
        if gap || ended {
            break;
        }
    }
    let next = match last {
        _ if ended => None,
        Some((tid, gap)) if gap || full => Some(tid.to_string()),
        _ => None,
    };
    let notice = end.filter(|_| ended).and_then(|end| end.notice);
    Ok(MomentPage {
        items,
        next,
        notice,
        scan_complete: None,
        saved_count: None,
        partial: None,
    })
}
