//! Pinning own posts and reading pinned lists.
use super::*;
use crate::moments_sync::tests::{
    fixture, post, sign_out, sign_out_after_request, MomentsLab, OWN,
};
use wechat_protocol::moments::{PinnedPage, UserPage};

const BIG: u64 = 1 << 63;
const FRIEND: &str = "wxid_friend";

/// A pinned post as WeChat sends it: marked only to its author.
fn top(n: u64, author: &str) -> SnsObject {
    SnsObject {
        is_top: (author == OWN).into(),
        ..post(BIG + n, author)
    }
}

fn page(ids: &[u64], continue_id: u64, next: u64) -> PinnedPage {
    let mut page = PinnedPage::default();
    page.objects = ids.iter().map(|n| top(*n, FRIEND)).collect();
    page.continue_id = continue_id;
    page.next = next;
    page
}

/// `page` with a post that could not be read, of this ID when it has one.
fn with_skipped(mut page: PinnedPage, id: Option<u64>) -> PinnedPage {
    page.skipped = vec![SkippedObject {
        index: 0,
        id: id.map(|n| BIG + n),
        error: "unreadable".into(),
    }];
    page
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
    let reader = core.profile_reader_owned("one").unwrap();
    assert_eq!(
        reader.pinned_moments(Some(OWN), &[BIG + 1]).unwrap(),
        [BIG + 1]
    );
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
    assert_eq!((ids(&read), read.next), (vec![9, 8], None));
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
    let album = |objects: &[u64], pinned: PinnedPage| {
        let page = UserPage {
            objects: objects.iter().map(|n| post(BIG + n, FRIEND)).collect(),
            first_page_md5: "hash".into(),
            ..Default::default()
        };
        (page, pinned)
    };
    let read = |before: Option<u64>| {
        let before = before.map(id);
        let query = MomentQuery::new(Some(FRIEND), before.as_deref(), Some(10)).unwrap();
        core.moments_page("one", query)
    };
    lab.albums
        .lock()
        .unwrap()
        .push_back(album(&[9, 8], page(&[9, 3], 0, 0)));
    let first = read(None).await.unwrap();
    assert_eq!(ids(&first), [9, 8]);
    assert_eq!(listed(&core, FRIEND), [9, 3]);
    // The list says which posts are pinned, in the album and on their own.
    let shown: Vec<bool> = first.items.iter().map(|m| m.pinned).collect();
    assert_eq!(shown, [true, false]);
    let one = |n| core.stored_moment_payload("one", BIG + n);
    assert!(one(9).await.unwrap().pinned && !one(8).await.unwrap().pinned);
    // A later page says nothing about pins.
    lab.albums
        .lock()
        .unwrap()
        .push_back(album(&[7, 3], page(&[], 0, 0)));
    assert_eq!(ids(&read(Some(8)).await.unwrap()), [7, 3]);
    assert_eq!(listed(&core, FRIEND), [9, 3]);
    // Post 9 is no longer pinned: it leaves the list and stays in the album.
    lab.albums
        .lock()
        .unwrap()
        .push_back(album(&[9, 8], page(&[3], 0, 0)));
    assert_eq!(ids(&read(None).await.unwrap())[..2], [9, 8]);
    assert_eq!(listed(&core, FRIEND), [3]);
    assert!(!one(9).await.unwrap().pinned);
    assert!(core.stored_moment("one", BIG + 9).await.unwrap().is_some());
    assert!(core.moments_memory("one").albums.contains_key(FRIEND));
    // A reply in parts: the last part's pinned posts count, as in the official
    // client, also when it has none.
    for last in [&[9u64][..], &[]] {
        let mut first = album(&[9], page(&[3], 0, 0));
        first.0.continue_id = 77;
        lab.albums.lock().unwrap().push_back(first);
        lab.albums
            .lock()
            .unwrap()
            .push_back(album(&[8], page(last, 0, 0)));
        assert_eq!(ids(&read(None).await.unwrap())[..2], [9, 8]);
        assert_eq!(listed(&core, FRIEND), last);
    }
    // A pinned post that could not be read is asked for again.
    core.remember_moments("one", |m| m.albums.clear());
    let unread = with_skipped(page(&[3], 0, 0), Some(5));
    lab.albums.lock().unwrap().push_back(album(&[9, 8], unread));
    read(None).await.unwrap();
    assert!(core.moments_memory("one").albums.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_post_that_cannot_be_read_removes_and_hides_nothing() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let read = |answer: PinnedPage| {
        lab.pinned.lock().unwrap().push_back(answer);
        core.moments_page("one", query(None, 10))
    };
    assert_eq!(ids(&read(page(&[9, 5], 0, 0)).await.unwrap()), [9, 5]);
    // Without an ID it may be post 5, which stays; the new post 1 is listed.
    let answer = with_skipped(page(&[9, 1], 0, 0), None);
    let list = read(answer).await.unwrap();
    assert_eq!((ids(&list), list.next), (vec![9, 5, 1], None));
    // With its ID, that post alone is kept.
    let answer = with_skipped(page(&[9], 0, 0), Some(5));
    let list = read(answer).await.unwrap();
    assert_eq!((ids(&list), list.next), (vec![9, 5], None));
    // Pages of exactly the list's length name no empty page after it.
    lab.pinned.lock().unwrap().push_back(page(&[9, 5], 0, 0));
    let list = core.moments_page("one", query(None, 2)).await.unwrap();
    assert_eq!((ids(&list), list.next), (vec![9, 5], None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_is_not_stored_after_a_sign_out() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    assert!(!core.moment("one", &id(1), false).await.unwrap().pinned);
    core.remember_moments("one", |m| {
        m.albums.insert(OWN.into(), "hash".into());
    });
    let content = |core: &Core| {
        let reader = core.profile_reader_owned("one").unwrap();
        reader.moment_content(BIG + 1).unwrap().unwrap()
    };
    let before = content(&core);
    // While the request is out.
    let account = core.clone();
    *lab.before_answer.lock().unwrap() = Some(Box::new(move || sign_out(&account)));
    let error = core.pin_moment("one", &id(1), true).await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    assert_eq!(content(&core), before);
    assert!(core.moments_memory("one").albums.contains_key(OWN));
    // As soon as the account is free again: the pin is already stored.
    let at_sign_out = sign_out_after_request(&core, &lab, content);
    let _ = core.pin_moment("one", &id(1), true).await;
    assert_eq!(content(&core), at_sign_out.await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pinned_list_stops_at_a_sign_out_and_stores_nothing() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.pinned
        .lock()
        .unwrap()
        .extend([page(&[9], 0, 55), page(&[7], 0, 0)]);
    let account = core.clone();
    *lab.before_answer.lock().unwrap() = Some(Box::new(move || sign_out(&account)));
    let error = core.moments_page("one", query(None, 3)).await.unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is_in(&error), "{error:#}");
    assert_eq!(lab.asked().len(), 1);
    assert!(listed(&core, FRIEND).is_empty());
    assert!(core.stored_moment("one", BIG + 9).await.unwrap().is_none());
}
