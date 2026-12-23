//! Pinning own posts and reading pinned lists.
use super::*;
use crate::moments_sync::tests::{fixture, post, MomentsLab, OWN};
use wechat_protocol::moments::{PinnedPage, UserPage};

const BIG: u64 = 1 << 63;
const FRIEND: &str = "wxid_friend";

fn top(n: u64, author: &str) -> SnsObject {
    SnsObject {
        is_top: 1,
        ..post(BIG + n, author)
    }
}

fn page(ids: &[u64], continue_id: u64, next: u64) -> PinnedPage {
    PinnedPage {
        objects: ids.iter().map(|n| top(*n, FRIEND)).collect(),
        continue_id,
        next,
        ..Default::default()
    }
}

fn id(n: u64) -> String {
    (BIG + n).to_string()
}

fn ids(page: &MomentPage) -> Vec<u64> {
    page.items
        .iter()
        .map(|m| m.id.parse::<u64>().unwrap() - BIG)
        .collect()
}

fn query(before: Option<u64>, limit: usize) -> MomentQuery {
    let before = before.map(id);
    MomentQuery::new(Some(FRIEND), before.as_deref(), Some(limit))
        .unwrap()
        .with_pinned(true)
        .unwrap()
}

/// The pinned posts the profile lists for `author`.
fn listed(core: &Core, author: &str) -> Vec<u64> {
    core.profile_reader_owned("one")
        .unwrap()
        .moments(&MomentTimeline::pinned(author), None, 100)
        .unwrap()
        .iter()
        .map(|row| row.tid - BIG)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_is_stored_once_wechat_accepts_it() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    // A refusal changes nothing.
    *lab.pin.lock().unwrap() = Some(-1);
    let error = core.pin_moment("one", &id(1), true).await.unwrap_err();
    assert!(codes::MOMENTS_REJECTED.is_in(&error), "{error:#}");
    assert!(!core.moment("one", &id(1), false).await.unwrap().pinned);
    *lab.pin.lock().unwrap() = None;
    core.remember_moments("one", |m| {
        m.albums.insert(OWN.into(), "hash".into());
    });
    assert!(core.pin_moment("one", &id(1), true).await.unwrap().pinned);
    // The own album is read in full next time.
    assert!(core.moments_memory("one").albums.is_empty());
    let stored = core.stored_moment("one", BIG + 1).await.unwrap().unwrap();
    assert!(stored.is_top);
    // Again, and taking it away, are sent as asked.
    assert!(core.pin_moment("one", &id(1), true).await.unwrap().pinned);
    assert!(!core.pin_moment("one", &id(1), false).await.unwrap().pinned);
    let sent: Vec<bool> = lab
        .asked()
        .iter()
        .filter_map(|r| match r {
            MomentsRequest::Pin(tid, pinned) if *tid == BIG + 1 => Some(*pinned),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [true, true, true, false]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_own_post_can_be_pinned() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, FRIEND));
    let error = core.pin_moment("one", &id(1), true).await.unwrap_err();
    assert!(codes::MOMENT_NOT_OWN.is(&error), "{error:#}");
    let error = core.pin_moment("one", "0", true).await.unwrap_err();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&error), "{error:#}");
    assert!(!lab
        .asked()
        .iter()
        .any(|r| matches!(r, MomentsRequest::Pin(..))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_list_is_read_whole_and_paged_from_the_profile() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.pinned
        .lock()
        .unwrap()
        .extend([page(&[9], 77, 55), page(&[7], 0, 66), page(&[4, 2], 0, 0)]);
    let first = core.moments_page("one", query(None, 3)).await.unwrap();
    assert_eq!(ids(&first), [9, 7, 4]);
    assert!(first.items.iter().all(|m| m.pinned));
    assert_eq!(first.next, Some(id(4)));
    // A page that goes on is read to its end before the next one.
    let cursors: Vec<u64> = lab
        .asked()
        .iter()
        .map(|r| match r {
            MomentsRequest::PinnedPosts(author, cursor) if author == FRIEND => *cursor,
            _ => panic!("only pinned posts are asked for"),
        })
        .collect();
    assert_eq!(cursors, [0, 77, 66]);
    // The rest comes from the profile, and the list ends.
    let last = core.moments_page("one", query(Some(4), 3)).await.unwrap();
    assert_eq!((ids(&last), last.next), (vec![2], None));
    assert_eq!(lab.asked().len(), 3);
    // The next read drops what is no longer pinned.
    lab.pinned.lock().unwrap().push_back(page(&[7], 0, 0));
    let read = core.moments_page("one", query(None, 3)).await.unwrap();
    assert_eq!((ids(&read), read.next), (vec![7], None));
    lab.pinned.lock().unwrap().push_back(PinnedPage::default());
    let read = core.moments_page("one", query(None, 3)).await.unwrap();
    assert_eq!((ids(&read), read.next), (vec![], None));
    // The feed has no pinned posts.
    let feed = MomentQuery::new(None, None, None).unwrap();
    let error = feed.with_pinned(true).err().unwrap();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_list_that_does_not_end_stops_at_the_request_limit() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    // The same cursor again ends the read at once.
    lab.pinned
        .lock()
        .unwrap()
        .extend([page(&[9], 0, 5), page(&[8], 0, 5)]);
    let read = core.moments_page("one", query(None, 10)).await.unwrap();
    assert_eq!(ids(&read), [9, 8]);
    assert_eq!(lab.asked().len(), 2);
    let endless = (1..=40).map(|n| page(&[100 - n], 0, n));
    lab.pinned.lock().unwrap().extend(endless);
    core.moments_page("one", query(None, 10)).await.unwrap();
    assert_eq!(lab.asked().len(), 2 + 20);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_first_page_stores_its_pinned_posts() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let album = |objects: &[u64], pinned: &[u64], next: u64| UserPage {
        objects: objects.iter().map(|n| post(BIG + n, FRIEND)).collect(),
        pinned: pinned.iter().map(|n| top(*n, FRIEND)).collect(),
        pinned_next: next,
        ..Default::default()
    };
    let read = |before: Option<u64>| {
        let before = before.map(id);
        let query = MomentQuery::new(Some(FRIEND), before.as_deref(), Some(10)).unwrap();
        core.moments_page("one", query)
    };
    lab.albums
        .lock()
        .unwrap()
        .push_back(album(&[9, 8], &[9, 3], 0));
    assert_eq!(ids(&read(None).await.unwrap()), [9, 8]);
    assert_eq!(listed(&core, FRIEND), [9, 3]);
    // A later page says nothing about pins.
    lab.albums.lock().unwrap().push_back(album(&[7, 3], &[], 0));
    assert_eq!(ids(&read(Some(8)).await.unwrap()), [7, 3]);
    assert_eq!(listed(&core, FRIEND), [9, 3]);
    // Post 9 is no longer pinned: it leaves the list and stays in the album.
    lab.albums
        .lock()
        .unwrap()
        .push_back(album(&[9, 8], &[3], 0));
    assert_eq!(ids(&read(None).await.unwrap())[..2], [9, 8]);
    assert_eq!(listed(&core, FRIEND), [3]);
    assert!(core.stored_moment("one", BIG + 9).await.unwrap().is_some());
}
