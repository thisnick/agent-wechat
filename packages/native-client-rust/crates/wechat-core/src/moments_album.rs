//! Album replies as the official Linux client handles them: it reads on while
//! a reply names a `ContinueId`, ends the album on the codes it accepts, and
//! after codes 202 and 207 drops stored posts older than the reply.
use anyhow::Result;
use wechat_protocol::moments::{UserPage, UserPageStatus};

/// Requests after which the continuation stops once any posts were merged.
const CONTINUE_WITH_POSTS: usize = 5;
/// Requests after which one final request ends a continuation without posts.
const CONTINUE_WITHOUT_POSTS: usize = 20;

/// Read on from `page` while each reply names a `ContinueId`, requesting
/// `next(continue_id)` and merging its posts, as the official client does
/// before it shows the page: once 5 requests have been made in all, it stops
/// as soon as the merged replies hold any posts, and after 20 requests with
/// none it makes one final request. The code,
/// footer text and status come from the last reply, the status counting the
/// merged posts; the first-page hash stays the first reply's.
pub(crate) fn collect(
    mut page: UserPage,
    mut next: impl FnMut(u64) -> Result<UserPage>,
) -> Result<UserPage> {
    let mut requests = 1;
    while page.continue_id != 0 {
        if requests >= CONTINUE_WITH_POSTS && !page.objects.is_empty() {
            break;
        }
        let last = requests >= CONTINUE_WITHOUT_POSTS;
        let reply = next(page.continue_id)?;
        requests += 1;
        page.objects.extend(reply.objects);
        page.skipped.extend(reply.skipped);
        page.continue_id = reply.continue_id;
        page.code = reply.code;
        page.ret_tips = reply.ret_tips;
        // The official client takes the pinned posts of the last reply too.
        page.pinned = reply.pinned;
        page.pinned_next = reply.pinned_next;
        page.pinned_skipped = reply.pinned_skipped;
        if last {
            break;
        }
    }
    page.status = UserPageStatus::from_code(page.code, page.objects.len()).unwrap_or_default();
    Ok(page)
}

/// The extra delete after an album page is written: below this post ID, or
/// the whole album for 0. Codes 202 and 207 drop what is older than the
/// reply's oldest post; an empty 202 or 207 reply drops the whole album when
/// nothing was stored below the anchor (otherwise the empty-page delete
/// already dropped what was).
pub(crate) fn extra_delete(
    prunes_older: bool,
    oldest: Option<u64>,
    anchor: u64,
    stored_below_anchor: bool,
) -> Option<u64> {
    if !prunes_older {
        return None;
    }
    match oldest {
        Some(oldest) => Some(oldest),
        None if anchor != 0 && !stored_below_anchor => Some(0),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::moments::SnsObject;

    fn reply(code: i32, ids: &[u64], continue_id: u64) -> UserPage {
        UserPage {
            objects: ids
                .iter()
                .map(|id| SnsObject {
                    id: *id,
                    ..Default::default()
                })
                .collect(),
            continue_id,
            code,
            status: UserPageStatus::from_code(code, ids.len()).unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn a_continuation_merges_posts_until_the_server_stops_naming_one() {
        let mut asked = Vec::new();
        let first = UserPage {
            first_page_md5: "first".into(),
            ..reply(0, &[], 90)
        };
        let page = collect(first, |max_id| {
            asked.push(max_id);
            Ok(match max_id {
                90 => reply(0, &[80, 70], 60),
                _ => UserPage {
                    ret_tips: "limited".into(),
                    ..reply(2003, &[50], 0)
                },
            })
        })
        .unwrap();
        assert_eq!(asked, [90, 60]);
        let ids: Vec<_> = page.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids, [80, 70, 50]);
        assert_eq!((page.code, page.status), (2003, UserPageStatus::Limited));
        assert_eq!(page.notice(), Some("limited"));
        assert_eq!(page.first_page_md5, "first");
    }

    #[test]
    fn continuations_stop_after_five_requests_with_posts_or_twenty_one_without() {
        let mut asked = 0;
        let page = collect(reply(0, &[100], 99), |id| {
            asked += 1;
            Ok(reply(0, &[id], id - 1))
        })
        .unwrap();
        assert_eq!((asked, page.objects.len()), (4, 5));
        assert_eq!(page.status, UserPageStatus::More);
        let mut asked = 0;
        let page = collect(reply(0, &[], 99), |id| {
            asked += 1;
            Ok(reply(0, &[], id - 1))
        })
        .unwrap();
        assert_eq!(asked, 20);
        assert_eq!(page.status, UserPageStatus::End);
    }

    #[test]
    fn codes_202_and_207_drop_older_posts() {
        assert_eq!(extra_delete(true, Some(40), 90, true), Some(40));
        assert_eq!(extra_delete(false, Some(40), 90, true), None);
        // An empty reply: the empty-page delete covers what was stored below
        // the anchor; with nothing there, the whole album goes.
        assert_eq!(extra_delete(true, None, 90, true), None);
        assert_eq!(extra_delete(true, None, 90, false), Some(0));
        assert_eq!(extra_delete(true, None, 0, false), None);
    }
}
