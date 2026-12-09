//! What a Moments sync reply and a like or comment change write in `sns.db`.
use super::*;
use crate::{initialize_profile, ProfileReader, ReadOptions, WriteOptions};

use super::tests::fixtures;

fn profile() -> (
    tempfile::TempDir,
    crate::ProfileLocation,
    crate::KeyFile,
    WriteOptions,
) {
    let temp = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(temp.path().join("profile"), &[7; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-sync-fixture".into(),
    };
    (temp, location, keys, options)
}

fn reader(location: &crate::ProfileLocation, keys: &crate::KeyFile) -> ProfileReader {
    ProfileReader::open(
        location.clone(),
        keys.clone(),
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap()
}

/// Run SQL against the profile's `sns.db`, as the official client would.
fn sql<T>(
    location: &crate::ProfileLocation,
    keys: &crate::KeyFile,
    run: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
) -> T {
    let relative = crate::writer::find_database(location, "sns.db").unwrap();
    let db = crate::writer::open_write(location, &relative, keys, false).unwrap();
    run(&db).unwrap()
}

const BIG: u64 = 1 << 63;
const OWN: &str = "wxid_sample_self";

fn notice(kind: u32, client_id: &str, flag: u32, refer: Option<&str>) -> StagedMomentNotice {
    stage_moment_notice(
        &MomentActionGroupInput {
            id: BIG + 1,
            client_id: client_id.into(),
            current: MomentActionInput {
                from_username: "wxid_friend".into(),
                to_username: OWN.into(),
                from_nickname: "Friend".into(),
                to_nickname: "Self".into(),
                kind,
                create_time: 1_790_000_500,
                content: "nice".into(),
                comment_id: 12,
                comment_id2: 0,
                comment_flag: flag,
            },
            // SnsAction {1 "wxid_friend", 5 Type 2, 9 ReplyCommentId 7}
            current_raw: b"\x0a\x0bwxid_friend\x28\x02\x48\x07".to_vec(),
            refer_from_username: refer.map(str::to_owned),
            // SnsAction {1 FromUsername <refer>}
            refer_raw: refer
                .map(|r| [&[0x0a, r.len() as u8][..], r.as_bytes()].concat())
                .unwrap_or_default(),
        },
        OWN,
    )
}

/// The notice with other action bytes: `SnsAction {1 "wxid_other", 5 Type 1}`.
fn other_action(mut notice: StagedMomentNotice) -> StagedMomentNotice {
    notice.comment_buf = b"\x0a\x0awxid_other\x28\x01".to_vec();
    notice
}

type Row = (
    i64,
    i64,
    i64,
    i64,
    String,
    String,
    Vec<u8>,
    Vec<u8>,
    i64,
    String,
    i64,
    i64,
    i64,
    i64,
);

fn notice_rows(location: &crate::ProfileLocation, keys: &crate::KeyFile) -> Vec<Row> {
    sql(location, keys, |db| {
        let mut query = db.prepare(
            "SELECT create_time,type,feed_id,is_unread,from_username,content,serialized_comment_buf,\
             serialized_ref_buf,comment_id,client_id,comment64_id,comment_flag,del_status,is_relative_me \
             FROM SnsMessage_tmp3 ORDER BY local_id",
        )?;
        let rows = query.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
                r.get(12)?,
                r.get(13)?,
            ))
        })?;
        rows.collect()
    })
}

#[test]
fn notices_follow_the_official_column_mapping_and_are_added_once() {
    let (_temp, location, keys, options) = profile();
    let writes = [
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_COMMENT, "c1", 0, Some(OWN))),
        MomentSyncWrite::Notice(notice(
            MOMENT_ACTION_LIKE,
            "c2",
            MOMENT_COMMENT_FLAG_MUTED,
            None,
        )),
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_MENTION, "c3", 0, None)),
        MomentSyncWrite::Notice(notice(
            MOMENT_ACTION_LIKE,
            "c4",
            MOMENT_COMMENT_FLAG_RELATED,
            Some("wxid_other"),
        )),
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_COMMENT, "c1", 0, None)),
        // Two notices without a client ID are both kept when their actions
        // differ, and once when their action bytes are the same.
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_LIKE, "", 0, None)),
        MomentSyncWrite::Notice(other_action(notice(MOMENT_ACTION_LIKE, "", 0, None))),
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_LIKE, "", 0, None)),
    ];
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    // A replay adds nothing, also for the notices without a client ID.
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    let rows = notice_rows(&location, &keys);
    assert_eq!(rows.len(), 6);
    let rows: Vec<_> = rows.into_iter().filter(|r| !r.9.is_empty()).collect();
    assert_eq!(rows.len(), 4);
    let first = &rows[0];
    assert_eq!(
        (first.0, first.1, first.2),
        (1_790_000_500, 2, (BIG + 1) as i64)
    );
    // Unread unless muted; the action and answered comment bytes as received.
    assert_eq!(first.3, 1);
    assert_eq!(
        (first.4.as_str(), first.5.as_str()),
        ("wxid_friend", "nice")
    );
    assert_eq!(first.6, b"\x0a\x0bwxid_friend\x28\x02\x48\x07");
    assert_eq!(
        first.7,
        [&[0x0a, OWN.len() as u8][..], OWN.as_bytes()].concat()
    );
    assert_eq!(
        (first.8, first.9.as_str(), first.10, first.12),
        (12, "c1", 0, 0)
    );
    // Related to me: a reply to one of my comments, a mention, or the flag.
    let related: Vec<_> = rows.iter().map(|r| r.13).collect();
    assert_eq!(related, [1, 0, 1, 1]);
    let unread: Vec<_> = rows.iter().map(|r| r.3).collect();
    assert_eq!(unread, [1, 0, 1, 1]);
    // A notice without an answered comment stores an empty buffer, not NULL.
    assert!(rows[1].7.is_empty());
}

#[test]
fn a_deleted_comment_marks_its_comment_and_mention_notices() {
    let (_temp, location, keys, options) = profile();
    let mut by64 = notice(MOMENT_ACTION_COMMENT, "a", 0, None);
    by64.comment64_id = 9_000;
    let like = notice(MOMENT_ACTION_LIKE, "b", 0, None);
    let by32 = notice(MOMENT_ACTION_MENTION, "c", 0, None);
    let mut other_post = notice(MOMENT_ACTION_COMMENT, "d", 0, None);
    other_post.feed_id = BIG + 2;
    let writes = [by64, like, by32, other_post]
        .into_iter()
        .map(MomentSyncWrite::Notice)
        .collect::<Vec<_>>();
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    let retract = |comment_id, comment64_id| MomentSyncWrite::RetractComment {
        feed_id: BIG + 1,
        comment_id,
        comment64_id,
    };
    // Neither ID: nothing changes.
    apply_moments_sync(&location, &keys, &[retract(0, 0)], &options).unwrap();
    let state = |rows: Vec<Row>| rows.iter().map(|r| (r.3, r.12)).collect::<Vec<_>>();
    assert_eq!(state(notice_rows(&location, &keys)), [(1, 0); 4]);
    // The 64-bit ID wins when nonzero.
    apply_moments_sync(&location, &keys, &[retract(12, 9_000)], &options).unwrap();
    assert_eq!(
        state(notice_rows(&location, &keys)),
        [(0, 1), (1, 0), (1, 0), (1, 0)]
    );
    // Otherwise a positive 32-bit ID, among comments and mentions of the post.
    apply_moments_sync(&location, &keys, &[retract(12, 0)], &options).unwrap();
    assert_eq!(
        state(notice_rows(&location, &keys)),
        [(0, 1), (1, 0), (0, 1), (1, 0)]
    );
    // Deleted notices are not read back.
    let read = reader(&location, &keys)
        .moment_notices(None, 10, false)
        .unwrap();
    let clients: Vec<_> = read.iter().map(|n| n.feed_id).collect();
    assert_eq!(clients, [BIG + 2, BIG + 1]);
}

#[test]
fn a_comment_and_its_deletion_in_one_reply_end_deleted_and_a_replay_changes_nothing() {
    let (_temp, location, keys, options) = profile();
    // The reply's writes in the order they are applied: notices, then the
    // deleted comment. The comment's notice has no client ID.
    let writes = [
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_COMMENT, "", 0, None)),
        MomentSyncWrite::Notice(notice(MOMENT_ACTION_LIKE, "l1", 0, None)),
        MomentSyncWrite::RetractComment {
            feed_id: BIG + 1,
            comment_id: 12,
            comment64_id: 0,
        },
    ];
    let state = |rows: Vec<Row>| rows.iter().map(|r| (r.1, r.3, r.12)).collect::<Vec<_>>();
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    let applied = state(notice_rows(&location, &keys));
    assert_eq!(applied, [(2, 0, 1), (1, 1, 0)]);
    // Applied again after a restart: no second comment notice, still deleted.
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    assert_eq!(state(notice_rows(&location, &keys)), applied);
}

#[test]
fn sync_notices_name_what_the_writes_stored_and_what_deleted_comments_marked() {
    let (_temp, location, keys, options) = profile();
    let comment = notice(MOMENT_ACTION_COMMENT, "", 0, None);
    let like = notice(MOMENT_ACTION_LIKE, "l1", 0, None);
    let mut kept = notice(MOMENT_ACTION_COMMENT, "c2", 0, None);
    kept.comment_id = 13;
    let first = [comment.clone(), like.clone(), kept.clone()].map(MomentSyncWrite::Notice);
    apply_moments_sync(&location, &keys, &first, &options).unwrap();
    let ids = |records: &[MomentNoticeRecord]| {
        records
            .iter()
            .map(|r| (r.kind, r.comment_id))
            .collect::<Vec<_>>()
    };
    let found = reader(&location, &keys)
        .moment_sync_notices(&first)
        .unwrap();
    assert_eq!(
        ids(&found.listed),
        [
            (MOMENT_ACTION_COMMENT, 12),
            (MOMENT_ACTION_LIKE, 12),
            (MOMENT_ACTION_COMMENT, 13)
        ]
    );
    assert!(found.removed.is_empty());
    let listed: Vec<_> = found.listed.iter().map(|r| r.local_id).collect();
    // Written again, each notice is found as the one already stored, with the
    // same row ID.
    apply_moments_sync(&location, &keys, &first, &options).unwrap();
    let again = reader(&location, &keys)
        .moment_sync_notices(&first)
        .unwrap();
    assert_eq!(
        again.listed.iter().map(|r| r.local_id).collect::<Vec<_>>(),
        listed
    );
    // Comment 12 is deleted: its notice is named as removed and no longer as
    // listed; the like (not a type a deletion marks) and comment 13 stay.
    let retract = MomentSyncWrite::RetractComment {
        feed_id: BIG + 1,
        comment_id: 12,
        comment64_id: 0,
    };
    let second = [MomentSyncWrite::Notice(comment), retract];
    apply_moments_sync(&location, &keys, &second, &options).unwrap();
    let found = reader(&location, &keys)
        .moment_sync_notices(&second)
        .unwrap();
    assert!(found.listed.is_empty());
    assert_eq!(
        found.removed.iter().map(|r| r.local_id).collect::<Vec<_>>(),
        [listed[0]]
    );
    // Other writes name no notices.
    let others = [MomentSyncWrite::Mute {
        tid: BIG + 1,
        muted: true,
    }];
    let found = reader(&location, &keys)
        .moment_sync_notices(&others)
        .unwrap();
    assert!(found.listed.is_empty() && found.removed.is_empty());
}

#[test]
fn the_top_item_keeps_its_read_time_and_is_read_only_after_it() {
    let (_temp, location, keys, options) = profile();
    let top = |tid, create_time| MomentSyncWrite::TopItem {
        tid,
        username: "wxid_friend".into(),
        create_time,
    };
    let rows = || -> Vec<(i64, String, String, i64, i64, i64)> {
        sql(&location, &keys, |db| {
            let mut q = db.prepare(
                "SELECT tid,username,summary,create_time,last_read_time,is_read FROM SnsTopItem_1",
            )?;
            let rows = q.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect()
        })
    };
    apply_moments_sync(&location, &keys, &[top(BIG + 5, 100)], &options).unwrap();
    assert_eq!(
        rows(),
        [(
            (BIG + 5) as i64,
            "wxid_friend".into(),
            String::new(),
            100,
            0,
            0
        )]
    );
    // The official client records reading the feed in the row.
    sql(&location, &keys, |db| {
        db.execute("UPDATE SnsTopItem_1 SET last_read_time=150,is_read=1", [])
    });
    apply_moments_sync(&location, &keys, &[top(BIG + 6, 150)], &options).unwrap();
    assert_eq!((rows()[0].4, rows()[0].5), (150, 1));
    apply_moments_sync(&location, &keys, &[top(BIG + 7, 151)], &options).unwrap();
    let after = rows();
    assert_eq!(after.len(), 1);
    assert_eq!(
        (after[0].0, after[0].4, after[0].5),
        ((BIG + 7) as i64, 150, 0)
    );
    // A NULL read time reads as never read.
    sql(&location, &keys, |db| {
        db.execute("UPDATE SnsTopItem_1 SET last_read_time=NULL", [])
    });
    apply_moments_sync(&location, &keys, &[top(BIG + 8, 1)], &options).unwrap();
    let read: (Option<i64>, i64) = sql(&location, &keys, |db| {
        db.query_row("SELECT last_read_time,is_read FROM SnsTopItem_1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
    });
    assert_eq!(read, (None, 0));
}

#[test]
fn muted_posts_are_listed_and_unlisted() {
    let (_temp, location, keys, options) = profile();
    let mute = |muted| MomentSyncWrite::Mute {
        tid: BIG + 3,
        muted,
    };
    let listed = || -> Vec<i64> {
        sql(&location, &keys, |db| {
            let mut q = db.prepare("SELECT tid FROM SnsIgnoredDataItem")?;
            let rows = q.query_map([], |r| r.get(0))?;
            rows.collect()
        })
    };
    apply_moments_sync(&location, &keys, &[mute(true), mute(true)], &options).unwrap();
    assert_eq!(listed(), [(BIG + 3) as i64]);
    apply_moments_sync(&location, &keys, &[mute(false)], &options).unwrap();
    assert!(listed().is_empty());
}

fn post(tid: u64, author: &str) -> StagedMoment {
    let xml = format!("<TimelineObject><username>{author}</username><contentDesc>post {tid}</contentDesc></TimelineObject>");
    stage_moment(
        &MomentObject {
            id: tid,
            create_time: 1_790_000_000,
            object_desc: xml.into_bytes(),
            ..Default::default()
        },
        true,
    )
    .unwrap()
}

#[test]
fn a_deleted_post_leaves_the_feed_list_and_passes_its_gap_up() {
    let (_temp, location, keys, options) = profile();
    let t = |n| BIG + n;
    let rows: Vec<_> = [t(5), t(4), t(3)]
        .iter()
        .map(|tid| post(*tid, "wxid_friend"))
        .collect();
    apply_moments_page(&location, &keys, &MomentTimeline::Feed, 0, &rows, &options).unwrap();
    let album = MomentTimeline::Album("wxid_friend".into());
    apply_moments_page(&location, &keys, &album, 0, &rows, &options).unwrap();
    let flags = |timeline: &MomentTimeline| {
        reader(&location, &keys)
            .moments(timeline, None, 10)
            .unwrap()
            .into_iter()
            .map(|r| (r.tid, r.break_flag))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        flags(&MomentTimeline::Feed),
        [(t(5), 0), (t(4), 0), (t(3), 1)]
    );
    // The oldest row marks the gap below it; deleting it moves the mark up.
    apply_moments_sync(
        &location,
        &keys,
        &[MomentSyncWrite::DeletePost { tid: t(3) }],
        &options,
    )
    .unwrap();
    assert_eq!(flags(&MomentTimeline::Feed), [(t(5), 0), (t(4), 1)]);
    // The album and the post's row stay, as the official client leaves them.
    assert_eq!(flags(&album), [(t(5), 0), (t(4), 0), (t(3), 1)]);
    assert!(reader(&location, &keys).moment(t(3)).unwrap().is_some());
    // A row without a gap leaves the others as they are; a repeat is harmless.
    let delete = [MomentSyncWrite::DeletePost { tid: t(5) }];
    apply_moments_sync(&location, &keys, &delete, &options).unwrap();
    apply_moments_sync(&location, &keys, &delete, &options).unwrap();
    assert_eq!(flags(&MomentTimeline::Feed), [(t(4), 1)]);
}

#[test]
fn an_unlike_and_a_comment_deletion_rewrite_the_row_as_the_official_client() {
    // The official rows before and after: a like and comments 9 and 41, then
    // the like taken back and comment 41 deleted. The like flag stays set.
    let unliked = stage_moment_edit(
        fixtures::TEXT_POST_WITH_LIKE,
        &MomentEdit::RemoveLike(OWN.into()),
    )
    .unwrap()
    .unwrap();
    let edited = stage_moment_edit(
        unliked.content.as_deref().unwrap(),
        &MomentEdit::RemoveComment {
            comment_id: 41,
            comment_64id: 0,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(edited.content.as_deref(), Some(fixtures::TEXT_POST));
    assert_eq!(
        (edited.tid, edited.user_name.as_str()),
        (14_200_000_000_000_000_101, OWN)
    );
    // Stored and read back.
    let (_temp, location, keys, options) = profile();
    apply_moment(&location, &keys, &edited, &options).unwrap();
    let stored = reader(&location, &keys).moment_content(edited.tid).unwrap();
    assert_eq!(stored.as_deref(), Some(fixtures::TEXT_POST));
    // Nothing to remove leaves the row alone, and so does a bare
    // `<TimelineObject>` row, which holds no likes or comments.
    assert!(
        stage_moment_edit(fixtures::TEXT_POST, &remove_comment(77, 0))
            .unwrap()
            .is_none()
    );
    // Comment 9 has no 64-bit ID: a 64-bit ID, or no ID at all, names
    // nothing, even with 9 as the 32-bit ID.
    for (id, id64) in [(9, 5), (0, 0)] {
        assert!(
            stage_moment_edit(fixtures::TEXT_POST, &remove_comment(id, id64))
                .unwrap()
                .is_none()
        );
    }
    let bare = "<TimelineObject><id>14200000000000000101</id><username>wxid_sample_self</username></TimelineObject>";
    assert!(stage_moment_edit(bare, &MomentEdit::RemoveLike(OWN.into()))
        .unwrap()
        .is_none());
    assert!(stage_moment_edit("<other/>", &remove_comment(9, 0)).is_err());
}

fn remove_comment(comment_id: i32, comment_64id: u64) -> MomentEdit {
    MomentEdit::RemoveComment {
        comment_id,
        comment_64id,
    }
}

#[test]
fn a_comment_deletion_removes_only_the_comment_with_the_named_ids() {
    // Two comments share 32-bit ID 9; one has a 64-bit ID.
    let second = fixtures::TEXT_POST.replace(
        "</comment_user_list>",
        "<user_comment><comment_id>9</comment_id><comment_64id>700</comment_64id>\
         <username>wxid_sample_friend</username><content>other</content><type>2</type>\
         </user_comment></comment_user_list>",
    );
    let left = |edit: MomentEdit| {
        let row = stage_moment_edit(&second, &edit).unwrap().unwrap();
        let content = row.content.unwrap();
        let doc = roxmltree::Document::parse(&content).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name("comment_64id"))
            .map(|n| n.text().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    // By its 64-bit ID: only that comment goes.
    assert_eq!(left(remove_comment(9, 700)), ["0"]);
    // By the 32-bit ID: only the comment without a 64-bit ID goes.
    assert_eq!(left(remove_comment(9, 0)), ["700"]);
}

#[test]
fn notices_read_newest_first_from_a_cursor() {
    let (_temp, location, keys, options) = profile();
    let at = |client: &str, time: u32, kind: u32, refer: Option<&str>| {
        let mut n = notice(kind, client, 0, refer);
        n.create_time = time;
        MomentSyncWrite::Notice(n)
    };
    let writes = [
        at("a", 10, MOMENT_ACTION_LIKE, None),
        at("b", 30, MOMENT_ACTION_COMMENT, Some(OWN)),
        at("c", 20, MOMENT_ACTION_MENTION, None),
        at("d", 30, MOMENT_ACTION_LIKE, None),
    ];
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    sql(&location, &keys, |db| {
        db.execute(
            "UPDATE SnsMessage_tmp3 SET is_unread=0 WHERE client_id='d'",
            [],
        )
    });
    let read = reader(&location, &keys);
    let all = read.moment_notices(None, 10, false).unwrap();
    let times: Vec<_> = all.iter().map(|n| (n.create_time, n.kind)).collect();
    // Same time: the later row first.
    assert_eq!(times, [(30, 1), (30, 2), (20, 4), (10, 1)]);
    let reply = &all[1];
    assert!(reply.is_reply() && reply.has_reference);
    assert_eq!(
        (reply.reply_comment_id, reply.reference_username.as_str()),
        (7, OWN)
    );
    assert!(!all[0].is_reply() && !all[2].is_reply());
    let next = read
        .moment_notices(Some(all[1].local_id), 10, false)
        .unwrap();
    assert_eq!(
        next.iter().map(|n| n.create_time).collect::<Vec<_>>(),
        [20, 10]
    );
    let unread = read.moment_notices(None, 10, true).unwrap();
    assert_eq!(unread.len(), 3);
    assert!(read
        .moment_notices(Some(999), 10, false)
        .unwrap()
        .is_empty());
    assert!(read.moment_notices(None, 0, false).is_err());
}

#[test]
fn a_failed_comment_is_recorded_as_the_official_client_records_it() {
    let (_temp, location, keys, options) = profile();
    assert_eq!(moment_error_type(false, Some(-1)), MOMENT_ERROR_LIKE);
    assert_eq!(
        moment_error_type(false, Some(208)),
        MOMENT_ERROR_LIKE_REFUSED
    );
    assert_eq!(moment_error_type(true, None), MOMENT_ERROR_COMMENT);
    assert_eq!(
        moment_error_type(true, Some(1)),
        MOMENT_ERROR_COMMENT_REFUSED
    );
    let row = stage_moment_error(
        MOMENT_ERROR_COMMENT,
        1_790_000_700,
        BIG + 1,
        "<SnsDataItem/>",
        Some((7, 0)),
        "hi",
    )
    .unwrap();
    // SnsErrorMessagePackedInfo, written by hand from the official field
    // table: 1 "<SnsDataItem/>", 3 7, 4 0, 5 SnsCommentContent {1 "hi"}.
    let mut expected = vec![0x0a, 14];
    expected.extend_from_slice(b"<SnsDataItem/>");
    expected.extend_from_slice(&[0x18, 7, 0x20, 0, 0x2a, 4, 0x0a, 2, b'h', b'i']);
    assert_eq!(row.packed_info, expected);
    // A like stores an empty text: 5 SnsCommentContent {1 ""}.
    let like = stage_moment_error(MOMENT_ERROR_LIKE, 1, BIG + 1, "", None, "").unwrap();
    assert_eq!(
        like.packed_info,
        [0x0a, 0, 0x18, 0, 0x20, 0, 0x2a, 2, 0x0a, 0]
    );
    // A negative comment ID is sign-extended as an int32.
    let negative =
        stage_moment_error(MOMENT_ERROR_COMMENT, 1, BIG + 1, "", Some((-2, 0)), "").unwrap();
    assert_eq!(
        &negative.packed_info[2..13],
        [0x18, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]
    );
    assert!(stage_moment_error(5, 1, BIG + 1, "", None, "").is_err());
    apply_moment_error(&location, &keys, &row, &options).unwrap();
    let stored: (i64, i64, i64, String, Vec<u8>) = sql(&location, &keys, |db| {
        db.query_row(
            "SELECT error_type,creat_time,tid,typeof(packed_info_data),CAST(packed_info_data AS BLOB) FROM SnsErrorMessage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
    });
    assert_eq!(
        stored,
        (3, 1_790_000_700, (BIG + 1) as i64, "text".into(), expected)
    );
}

#[test]
fn only_a_reference_that_names_a_comment_or_user_makes_a_reply() {
    let (_temp, location, keys, options) = profile();
    let with = |client: &str, comment_buf: Vec<u8>, ref_buf: Vec<u8>| {
        let mut n = notice(MOMENT_ACTION_COMMENT, client, 0, None);
        n.comment_buf = comment_buf;
        n.ref_buf = ref_buf;
        MomentSyncWrite::Notice(n)
    };
    // SnsAction {1 "wxid_friend", 5 Type 2, 10 CommentId 73}: a comment that
    // replies to nothing by its own fields.
    let plain = b"\x0a\x0bwxid_friend\x28\x02\x50\x49".to_vec();
    let writes = [
        // Sent with an answered-comment action that names nothing:
        // SnsAction {5 Type 0, 6 Source 0}.
        with("plain", plain.clone(), vec![0x28, 0x00, 0x30, 0x00]),
        // The answered comment named by its own author and ID only:
        // SnsAction {1 "synthetic_self", 10 CommentId 73}.
        with(
            "reply",
            plain.clone(),
            [&[0x0a, OWN.len() as u8][..], OWN.as_bytes(), &[0x50, 0x49]].concat(),
        ),
        // Named by the action's 64-bit reply comment ID only: 12 ReplyCommentId2 9000.
        with("reply64", [plain, vec![0x60, 0xa8, 0x46]].concat(), vec![]),
    ];
    apply_moments_sync(&location, &keys, &writes, &options).unwrap();
    let read = reader(&location, &keys)
        .moment_notices(None, 10, false)
        .unwrap();
    let [reply64, reply, plain] = read.as_slice() else {
        panic!("three notices expected");
    };
    assert!(!plain.is_reply() && plain.has_reference);
    assert_eq!(plain.replied_comment(), (0, 0));
    assert!(reply.is_reply());
    assert_eq!(
        (reply.replied_comment(), reply.reference_username.as_str()),
        ((73, 0), OWN)
    );
    assert!(reply64.is_reply() && reply64.reference_username.is_empty());
    assert_eq!(reply64.replied_comment(), (0, 9000));
}
