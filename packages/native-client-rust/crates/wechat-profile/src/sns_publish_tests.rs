//! Rows written when this account publishes or deletes its own post.
use super::*;
use crate::{initialize_profile, ProfileReader, ReadOptions, WriteOptions};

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
        durable_intent_id: "moments-publish".into(),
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

fn text_post() -> MomentPublished {
    MomentPublished {
        tid: 14_200_000_000_000_000_301,
        content_style: 2,
        ui_type: 1,
        create_time: 1_700_000_000,
        client_id: "2d0df0bc285c6b14e50f328b5da80631".into(),
        text: "Sample & text".into(),
        media: vec![],
        privacy: MomentPrivacy::VisibleTo {
            users: vec!["wxid_sample_friend".into()],
            tags: vec![],
        },
        mentions: vec![],
    }
}

/// The shape of the official Linux 4.1.13.26 client's `<publish_data>` for a
/// text post visible to one friend, recorded on a test account, with every
/// value replaced by a synthetic one.
const TEXT_PUBLISH_DATA: &str = concat!(
    "<publish_data><type>2</type><ui_type>1</ui_type><create_time>1700000000</create_time>",
    "<client_id>2d0df0bc285c6b14e50f328b5da80631</client_id>",
    "<content_desc>Sample &amp; text</content_desc><content_desc_show_type>0</content_desc_show_type>",
    "<content_desc_scene>0</content_desc_scene><content_attribute_bitset_flag>0</content_attribute_bitset_flag>",
    "<source_username></source_username><source_nickname></source_nickname><title></title>",
    "<link_url></link_url><chatbot_source_path></chatbot_source_path><content_obj/>",
    "<app_msg_share_info/><upload_media_list/><privacyType>3</privacyType>",
    "<privacyUserNameList><id>wxid_sample_friend</id></privacyUserNameList><privacyTagList/>",
    "<withUserNameList/></publish_data>",
);

#[test]
fn publish_data_follows_the_official_element_order() {
    assert_eq!(stage_publish_data(&text_post()).unwrap(), TEXT_PUBLISH_DATA);
    // A photo post visible to a tag, with a mention. As in the official row,
    // the upload addresses carry type, key and index attributes; the local
    // staging paths, which the official client deletes after posting, are
    // empty here.
    let photo = MomentPublished {
        content_style: 1,
        ui_type: 0,
        media: vec![MomentPublishedMedia {
            kind: 2,
            client_id: "00112233445566778899aabbccddeeff_1700000000123".into(),
            width: 1280,
            height: 960,
            md5: "ffeeddccbbaa99887766554433221100".into(),
            buffer_url: "http://mmsns.example.wechat.com/mmsns/sample/0".into(),
            thumb_url: "http://mmsns.example.wechat.com/mmsns/sample/150".into(),
        }],
        privacy: MomentPrivacy::VisibleTo {
            users: vec![],
            tags: vec![1],
        },
        mentions: vec!["wxid_sample_friend".into()],
        text: String::new(),
        ..text_post()
    };
    let expected = concat!(
        "<publish_data><type>1</type><ui_type>0</ui_type><create_time>1700000000</create_time>",
        "<client_id>2d0df0bc285c6b14e50f328b5da80631</client_id>",
        "<content_desc></content_desc><content_desc_show_type>0</content_desc_show_type>",
        "<content_desc_scene>0</content_desc_scene><content_attribute_bitset_flag>0</content_attribute_bitset_flag>",
        "<source_username></source_username><source_nickname></source_nickname><title></title>",
        "<link_url></link_url><chatbot_source_path></chatbot_source_path><content_obj/>",
        "<app_msg_share_info/><upload_media_list><upload_media><type>2</type>",
        "<client_id>00112233445566778899aabbccddeeff_1700000000123</client_id>",
        "<local_data_url></local_data_url><local_thumb_url></local_thumb_url><local_src_url></local_src_url>",
        "<img_width>1280</img_width><img_height>960</img_height><duration>0</duration>",
        "<md5>ffeeddccbbaa99887766554433221100</md5>",
        "<buffer_url type=\"1\" key=\"0\" enc_idx=\"0\">http://mmsns.example.wechat.com/mmsns/sample/0</buffer_url>",
        "<thumb_url_list><thumb_url type=\"1\" key=\"0\" enc_idx=\"0\">",
        "http://mmsns.example.wechat.com/mmsns/sample/150</thumb_url></thumb_url_list>",
        "<is_finished>true</is_finished></upload_media></upload_media_list>",
        "<privacyType>3</privacyType><privacyUserNameList/><privacyTagList><id>1</id></privacyTagList>",
        "<withUserNameList><id>wxid_sample_friend</id></withUserNameList></publish_data>",
    );
    assert_eq!(stage_publish_data(&photo).unwrap(), expected);
    let only_me = MomentPublished {
        privacy: MomentPrivacy::OnlyMe,
        ..text_post()
    };
    assert!(stage_publish_data(&only_me)
        .unwrap()
        .contains("<privacyType>2</privacyType><privacyUserNameList/><privacyTagList/>"));
}

type PendingRow = (i64, i64, String, String, i64, String);

fn pending(location: &crate::ProfileLocation, keys: &crate::KeyFile) -> Vec<PendingRow> {
    let reader = reader(location, keys);
    let db = reader.snapshot.open("sns/sns.db").unwrap();
    let mut query = db
        .prepare("SELECT create_time,ui_type,content,client_id,status,tid FROM SnsPendingDraftDeletionTable ORDER BY local_id")
        .unwrap();
    let rows = query
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn a_published_post_keeps_its_publish_data_once() {
    let (_temp, location, keys, options) = profile();
    apply_moment_published(&location, &keys, &text_post(), &options).unwrap();
    // A repeat writes nothing more.
    apply_moment_published(&location, &keys, &text_post(), &options).unwrap();
    let rows = pending(&location, &keys);
    assert_eq!(
        rows,
        [(
            1_700_000_000,
            1,
            TEXT_PUBLISH_DATA.to_owned(),
            "2d0df0bc285c6b14e50f328b5da80631".to_owned(),
            3,
            // The post ID as unsigned decimal text.
            "14200000000000000301".to_owned(),
        )]
    );
    let mut missing = text_post();
    missing.tid = 0;
    assert!(apply_moment_published(&location, &keys, &missing, &options).is_err());
}

fn post(tid: u64) -> StagedMoment {
    let xml = format!(
        "<TimelineObject><username>wxid_sample_self</username><contentDesc>post {tid}</contentDesc></TimelineObject>"
    );
    stage_moment(
        &MomentObject {
            id: tid,
            create_time: 1_700_000_000,
            object_desc: xml.into_bytes(),
            ..Default::default()
        },
        true,
    )
    .unwrap()
}

fn flags(
    location: &crate::ProfileLocation,
    keys: &crate::KeyFile,
    timeline: &MomentTimeline,
) -> Vec<(u64, i64)> {
    reader(location, keys)
        .moments(timeline, None, 200)
        .unwrap()
        .into_iter()
        .map(|r| (r.tid, r.break_flag))
        .collect()
}

#[test]
fn deleting_an_own_post_removes_only_its_feed_row() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let album = MomentTimeline::Album("wxid_sample_self".into());
    // IDs above 2^63, so the halves matter.
    let t = |n: u64| (1u64 << 63) + (n << 32) + n;
    let rows: Vec<_> = [t(5), t(4), t(3), t(2)].map(post).to_vec();
    apply_moments_page(&location, &keys, &feed, 0, &rows[..3], &options).unwrap();
    apply_moments_page(&location, &keys, &album, 0, &rows, &options).unwrap();
    assert_eq!(
        flags(&location, &keys, &feed),
        [(t(5), 0), (t(4), 0), (t(3), 1)]
    );
    // The oldest row marks a gap: the next newer row takes the mark.
    apply_moment_deleted(&location, &keys, t(3), &options).unwrap();
    assert_eq!(flags(&location, &keys, &feed), [(t(5), 0), (t(4), 1)]);
    // A row without a mark just goes; a repeat changes nothing.
    apply_moment_deleted(&location, &keys, t(4), &options).unwrap();
    apply_moment_deleted(&location, &keys, t(4), &options).unwrap();
    assert_eq!(flags(&location, &keys, &feed), [(t(5), 1)]);
    // Their stored rows and album rows stay, as the official client leaves
    // them.
    for tid in [t(4), t(3)] {
        assert!(reader(&location, &keys).moment(tid).unwrap().is_some());
        // Still listed, in the album.
        assert!(reader(&location, &keys).moment_listed(tid).unwrap());
    }
    assert_eq!(
        flags(&location, &keys, &album),
        [(t(5), 0), (t(4), 0), (t(3), 0), (t(2), 1)]
    );
    // The album's first page read after the deletion omits them; its window
    // removes their album rows and stored rows.
    let page = [post(t(5)), post(t(2))];
    apply_moments_page(&location, &keys, &album, 0, &page, &options).unwrap();
    assert_eq!(flags(&location, &keys, &album), [(t(5), 0), (t(2), 1)]);
    for tid in [t(4), t(3)] {
        assert!(reader(&location, &keys).moment(tid).unwrap().is_none());
        assert!(!reader(&location, &keys).moment_listed(tid).unwrap());
    }
    assert!(reader(&location, &keys).moment_listed(t(5)).unwrap());
    // A post never listed keeps its stored row.
    let stray = t(9);
    apply_moment(&location, &keys, &post(stray), &options).unwrap();
    assert!(!reader(&location, &keys).moment_listed(stray).unwrap());
    apply_moment_deleted(&location, &keys, stray, &options).unwrap();
    assert!(reader(&location, &keys).moment(stray).unwrap().is_some());
    assert!(apply_moment_deleted(&location, &keys, 0, &options).is_err());
}
