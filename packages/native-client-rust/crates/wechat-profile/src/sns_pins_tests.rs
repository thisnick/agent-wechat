//! Pins and pinned lists in `sns.db`.
use super::tests::{fixtures::TEXT_POST, post, profile, reader};
use super::*;

const AUTHOR: &str = "wxid_a";
const BIG: u64 = 1 << 63;

/// `(ID above BIG, break flag)` of every pinned post listed, newest first.
fn pinned(location: &crate::ProfileLocation, keys: &crate::KeyFile) -> Vec<(u64, i64)> {
    reader(location, keys)
        .moments(&MomentTimeline::pinned(AUTHOR), None, 200)
        .unwrap()
        .into_iter()
        .map(|row| (row.tid - BIG, row.break_flag))
        .collect()
}

fn stored(location: &crate::ProfileLocation, keys: &crate::KeyFile, tid: u64) -> bool {
    reader(location, keys).moment(tid).unwrap().is_some()
}

#[test]
fn a_pin_changes_only_is_top_in_an_official_row() {
    let row = stage_moment_pin(TEXT_POST, true).unwrap().unwrap();
    let content = row.content.unwrap();
    assert_eq!(
        content,
        TEXT_POST.replace("<isTop>0</isTop>", "<isTop>1</isTop>")
    );
    assert!(pins::is_pinned(&content) && !pins::is_pinned(TEXT_POST));
    // Nothing to change, and back again.
    assert!(stage_moment_pin(&content, true).unwrap().is_none());
    let row = stage_moment_pin(&content, false).unwrap().unwrap();
    assert_eq!(row.content.as_deref(), Some(TEXT_POST));
}

#[test]
fn a_pinned_list_is_replaced_but_keeps_the_posts() {
    let (_temp, location, keys, options) = profile();
    let store = |tids: &[u64], complete: bool| {
        let rows: Vec<_> = tids.iter().map(|t| post(BIG + t, AUTHOR)).collect();
        apply_pinned_moments(&location, &keys, AUTHOR, &rows, complete, &options).unwrap();
    };
    let album = MomentTimeline::Album(AUTHOR.into());
    let rows: Vec<_> = (1..=5).map(|t| post(BIG + t, AUTHOR)).collect();
    apply_moments_page(&location, &keys, &album, 0, &rows, &options).unwrap();
    // The list is kept apart from the album, under the official name.
    store(&[5, 3, 1], true);
    assert_eq!(pinned(&location, &keys), [(5, 0), (3, 0), (1, 1)]);
    assert!(MomentTimeline::pinned(AUTHOR) == MomentTimeline::Album("wxid_a_user_top".into()));
    // An incomplete first page leaves what is older.
    store(&[5, 3], false);
    assert_eq!(pinned(&location, &keys), [(5, 0), (3, 0), (1, 1)]);
    // A complete one drops it; the post stays for the album.
    store(&[5, 3], true);
    assert_eq!(pinned(&location, &keys), [(5, 0), (3, 0)]);
    assert!(stored(&location, &keys, BIG + 1));
    // So does a newer one that is no longer pinned.
    store(&[5, 3, 1], true);
    store(&[4, 1], true);
    assert_eq!(pinned(&location, &keys), [(4, 0), (1, 1)]);
    assert!([5, 3].iter().all(|t| stored(&location, &keys, BIG + t)));
    let listed = reader(&location, &keys).moments(&album, None, 10).unwrap();
    assert_eq!(listed.len(), 5);
    store(&[5, 3], true);
    // An empty reply empties the list only when it is complete.
    store(&[], false);
    assert_eq!(pinned(&location, &keys).len(), 2);
    store(&[], true);
    assert!(pinned(&location, &keys).is_empty());
    assert!(stored(&location, &keys, BIG + 5));
    let listed = reader(&location, &keys).moments(&album, None, 10).unwrap();
    assert_eq!(listed.len(), 5);
}

#[test]
fn a_post_that_left_the_pinned_list_is_no_longer_marked() {
    let (_temp, location, keys, options) = profile();
    let marked = |tids: &[u64]| -> Vec<StagedMoment> {
        let pin = |tid: &u64| {
            let content = post(BIG + tid, AUTHOR).content.unwrap();
            stage_moment_pin(&content, true).unwrap().unwrap()
        };
        tids.iter().map(pin).collect()
    };
    let store = |tids: &[u64], complete: bool| {
        let rows = marked(tids);
        apply_pinned_moments(&location, &keys, AUTHOR, &rows, complete, &options).unwrap();
    };
    let own = || {
        let posts = [9, 7, 5, 3].map(|t| BIG + t);
        let read = reader(&location, &keys).pinned_moments(Some(AUTHOR), &posts);
        read.unwrap()
            .iter()
            .map(|tid| tid - BIG)
            .collect::<Vec<_>>()
    };
    // Post 7 was pinned from here and no list has it yet.
    store(&[9, 5, 3], true);
    let row = &marked(&[7])[0];
    apply_moment_pin(
        &location,
        &keys,
        (AUTHOR, BIG + 7),
        Some(row),
        true,
        &options,
    )
    .unwrap();
    assert_eq!(own(), [9, 7, 5, 3]);
    // An incomplete list says nothing about posts older than its last.
    store(&[9, 5], false);
    assert_eq!(own(), [9, 5, 3]);
    store(&[9], true);
    assert_eq!(own(), [9]);
    store(&[], true);
    assert!(own().is_empty());
    assert!([9, 7, 5, 3]
        .iter()
        .all(|t| stored(&location, &keys, BIG + t)));
}

#[test]
fn a_pinned_post_that_is_not_stored_hides_nothing_below_it() {
    let (_temp, location, keys, options) = profile();
    let rows: Vec<_> = [9, 6, 5, 1]
        .map(|t| {
            let mut row = post(BIG + t, AUTHOR);
            if matches!(t, 5 | 6) {
                row.content = None;
            }
            row
        })
        .into();
    apply_pinned_moments(&location, &keys, AUTHOR, &rows, true, &options).unwrap();
    let list = MomentTimeline::pinned(AUTHOR);
    let read = |before: Option<u64>, limit| -> Vec<u64> {
        let rows = reader(&location, &keys).stored_moments(&list, before, limit);
        rows.unwrap().iter().map(|row| row.tid - BIG).collect()
    };
    assert_eq!(read(None, 10), [9, 1]);
    assert_eq!(read(Some(BIG + 9), 1), [1]);
}

#[test]
fn an_unpin_removes_one_row_and_moves_its_gap() {
    let (_temp, location, keys, options) = profile();
    let rows: Vec<_> = [5, 3, 1].map(|t| post(BIG + t, AUTHOR)).into();
    apply_pinned_moments(&location, &keys, AUTHOR, &rows, false, &options).unwrap();
    let change = |tid: u64, pinned: bool| {
        let content = reader(&location, &keys)
            .moment_content(BIG + tid)
            .unwrap()
            .unwrap();
        let row = stage_moment_pin(&content, pinned).unwrap();
        let post = (AUTHOR, BIG + tid);
        apply_moment_pin(&location, &keys, post, row.as_ref(), pinned, &options).unwrap();
    };
    change(1, false);
    assert_eq!(pinned(&location, &keys), [(5, 0), (3, 1)]);
    assert!(stored(&location, &keys, BIG + 1));
    // Again: nothing is left to remove.
    change(1, false);
    change(5, false);
    assert_eq!(pinned(&location, &keys), [(3, 1)]);
    // A new pin marks the post and adds no row, as the official client.
    change(5, true);
    assert_eq!(pinned(&location, &keys), [(3, 1)]);
    let posts = [BIG + 1, BIG + 3, BIG + 5, BIG + 8];
    // An own post is pinned when it is marked. Anyone else's never is, so
    // their list counts too.
    let read = |own| {
        reader(&location, &keys)
            .pinned_moments(own, &posts)
            .unwrap()
    };
    assert_eq!(read(Some(AUTHOR)), [BIG + 5]);
    assert_eq!(read(Some("wxid_b")), [BIG + 3, BIG + 5]);
    assert_eq!(read(None), [BIG + 3, BIG + 5]);
    // An author whose list name could not be read back is refused.
    let long = "a".repeat(510);
    assert!(apply_pinned_moments(&location, &keys, &long, &[], true, &options).is_err());
    // The row must be the named post's.
    let other = post(BIG + 9, AUTHOR);
    let wrong = (AUTHOR, BIG + 5);
    assert!(apply_moment_pin(&location, &keys, wrong, Some(&other), true, &options).is_err());
}
