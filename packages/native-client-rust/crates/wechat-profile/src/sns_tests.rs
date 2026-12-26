use super::*;
use crate::{initialize_profile, ProfileReader, ReadOptions, WriteOptions};

/// Official Linux 4.1.13.26 rows recorded on a test account (`SnsTimeLine.content`
/// of a text post, the same post with a like and two comments, a three-photo post
/// and a video post), with every account ID, name, post and media ID, key, token,
/// URL path, MD5 and time replaced by synthetic values. The shape is the
/// official client's; only the values are replaced.
#[path = "sns_fixtures.rs"]
pub(super) mod fixtures;

#[test]
fn official_rows_are_written_again_byte_for_byte() {
    for row in [
        fixtures::TEXT_POST,
        fixtures::TEXT_POST_WITH_LIKE,
        fixtures::PHOTO_POST,
        fixtures::VIDEO_POST,
    ] {
        assert_eq!(restage_stored(row).unwrap(), row);
    }
}

#[test]
fn stored_rows_read_into_posts() {
    let post = MomentPost::parse(fixtures::PHOTO_POST).unwrap();
    assert_eq!(post.id, 14_200_000_000_000_000_202);
    assert_eq!(post.username, "wxid_sample_self");
    assert_eq!(
        (post.content_type, post.content_desc.as_str()),
        (1, "Sample photo post")
    );
    assert_eq!(post.media.len(), 3);
    let first = &post.media[0];
    assert_eq!((first.id.as_str(), first.kind), ("14200000000000000211", 2));
    assert_eq!(
        (first.width, first.height, first.total_size),
        (1280, 960, 137_609)
    );
    let url = first.url.as_ref().unwrap();
    assert_eq!((url.key, url.enc_idx), (1_111_111_111_111_111_111, 1));
    assert!(url.url.ends_with("/0") && first.thumbs[0].url.ends_with("/150"));
    assert!(post.location.is_none());
    assert_eq!(post.extra.ext_flag, 513);
    let video = MomentPost::parse(fixtures::VIDEO_POST).unwrap();
    assert_eq!(video.content_type, 15);
    assert_eq!(
        (video.media[0].enc, video.media[0].enc_key),
        (1, 2_222_222_222)
    );
    assert_eq!(
        video.media[0].url.as_ref().unwrap().md5,
        "0123456789abcdef0123456789abcdef"
    );
    let liked = MomentPost::parse(fixtures::TEXT_POST_WITH_LIKE).unwrap();
    assert_eq!(liked.extra.likes.len(), 1);
    assert_eq!(liked.extra.likes[0].username, "wxid_sample_self");
    assert_eq!(liked.extra.comments.len(), 2);
    assert_eq!(liked.extra.comments[1].comment_id, 41);
    // The like flag stays set after unliking; the like list is what changes.
    let unliked = MomentPost::parse(fixtures::TEXT_POST).unwrap();
    assert!(unliked.extra.like_flag && unliked.extra.likes.is_empty());
}

fn comment(username: &str, kind: u32) -> MomentObjectComment {
    MomentObjectComment {
        username: username.into(),
        kind,
        ..Default::default()
    }
}

/// A server post XML with unknown elements, escaping, a location, a video with
/// every address attribute, a Channels card and the actionInfo quirk.
const SERVER_XML: &str = concat!(
    r#"<TimelineObject><id>1</id><username>wxid_author</username><createTime>5</createTime>"#,
    r#"<contentDesc>a &amp; b &lt;c&gt; "q"</contentDesc><contentDescShowType>0</contentDescShowType>"#,
    r#"<private>0</private><unknownTag>dropped</unknownTag>"#,
    r#"<location poiName="Café &amp; Bar" latitude="22.543097" longitude="113.94" city="" poiClassifyType="1"/>"#,
    r#"<ContentObject><contentStyle>15</contentStyle><title>T</title>"#,
    r#"<contentUrl><![CDATA[https://example.invalid/a?b=1&c=2]]></contentUrl><mediaList><media><id>77</id>"#,
    r#"<type>6</type><subType>1</subType><thumb type="1" key="5" enc_idx="1" token="t">http://x/150</thumb>"#,
    r#"<url type="1" md5="abc" videomd5="def" key="0" enc_idx="0">http://x/v</url>"#,
    r#"<size width="1280.000000" height="720.0" totalSize="0"/><videoDuration>5.5</videoDuration>"#,
    r#"<enc key="99">1</enc><videosize attachTotalTime="3"/></media></mediaList>"#,
    r#"<finderFeed><nickname>N</nickname><desc>D</desc><authIconType>2</authIconType>"#,
    r#"<mediaList><media><mediaType>4</mediaType><url></url></media></mediaList></finderFeed></ContentObject>"#,
    r#"<actionInfo><appMsg><appid>x</appid></appMsg><scene>3</scene><type>4</type>"#,
    r#"<installedWording><zh-CN>a</zh-CN></installedWording></actionInfo><streamvideo/></TimelineObject>"#,
);

/// The row written by hand from the official serializer's rules for
/// `SERVER_XML` and the object in `a_server_object_is_stored_with_the_official_rules`.
const EXPECTED_ROW: &str = concat!(
    "<SnsDataItem><TimelineObject><id>14200000000000000999</id><username>wxid_author</username>",
    "<createTime>6</createTime><contentDesc>a &amp; b &lt;c&gt; \"q\"</contentDesc>",
    "<contentDescShowType>0</contentDescShowType><contentDescScene>0</contentDescScene>",
    "<sightFolded>0</sightFolded><showFlag>0</showFlag><private>0</private><publicUserName></publicUserName>",
    "<publicBrandContactType>0</publicBrandContactType><sourceUserName></sourceUserName><isTop>1</isTop>",
    "<guideTop>2</guideTop><sourceNickName></sourceNickName><statisticsData></statisticsData>",
    "<statExtStr></statExtStr><canvasInfoXml></canvasInfoXml><publicPhotoAccountUserName></publicPhotoAccountUserName>",
    "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
    "<location latitude=\"22.5430965\" longitude=\"113.940002\" poiName=\"Café &amp; Bar\" poiScale=\"0\" ",
    "poiClassifyType=\"1\" poiClickableStatus=\"0\"/>",
    "<ContentObject><title>T</title><contentUrl>https://example.invalid/a?b=1&amp;c=2</contentUrl><type>15</type>",
    "<contentSubStyle>0</contentSubStyle><mediaList><media><id>77</id><type>6</type><sub_type>1</sub_type>",
    "<thumb type=\"1\" key=\"5\" enc_idx=\"1\" token=\"t\">http://x/150</thumb>",
    "<url type=\"1\" md5=\"abc\" key=\"0\" enc_idx=\"0\" videomd5=\"def\">http://x/v</url>",
    "<size width=\"1280\" height=\"720\"/><videoDuration>5.5</videoDuration><enc key=\"99\">1</enc>",
    "<predownload_percent>30</predownload_percent><predown_net_type>1</predown_net_type>",
    "<no_pre_download_range>0-100</no_pre_download_range></media></mediaList>",
    "<finderFeed><nickname>N</nickname><desc>D</desc><authIconType>2</authIconType>",
    "<mediaList><media><mediaType>4</mediaType></media></mediaList></finderFeed></ContentObject>",
    "<actionInfo><scene>3</scene><type>4</type><installedWording/><uninstalledWording/></actionInfo>",
    "<streamvideo><streamvideototaltime>0</streamvideototaltime></streamvideo></TimelineObject>",
    "<LocalExtraInfo><tid>14200000000000000999</tid><nickname>Author</nickname>",
    "<like_user_list><user_comment><comment_id>0</comment_id><comment_64id>0</comment_64id>",
    "<username>wxid_liker</username><nickname>Liker</nickname><source>0</source><type>1</type>",
    "<create_time>7</create_time><is_local_added>0</is_local_added><ref_comment_id>0</ref_comment_id>",
    "<ref_comment_64id>0</ref_comment_64id><is_rich_text>1</is_rich_text><b_deleted>0</b_deleted>",
    "<comment_flag>0</comment_flag><comment_content_type>0</comment_content_type>",
    "<comment_imageinfo_count>0</comment_imageinfo_count><comment_emojiinfo_count>0</comment_emojiinfo_count>",
    "<imagelist/><emojilist/></user_comment></like_user_list>",
    "<comment_user_list><user_comment><comment_id>9</comment_id><comment_64id>10</comment_64id>",
    "<username>wxid_friend</username><nickname>Friend</nickname><content>hi &lt;3</content><source>0</source>",
    "<type>2</type><create_time>8</create_time><is_local_added>0</is_local_added><ref_comment_id>3</ref_comment_id>",
    "<ref_comment_64id>4</ref_comment_64id><ref_username>wxid_liker</ref_username><is_rich_text>0</is_rich_text>",
    "<b_deleted>0</b_deleted><comment_flag>0</comment_flag><comment_content_type>0</comment_content_type>",
    "<comment_imageinfo_count>1</comment_imageinfo_count><comment_emojiinfo_count>1</comment_emojiinfo_count>",
    "<imagelist><imageinfo><url>http://i/1</url><token></token><key></key><enc_idx></enc_idx><thumb_url></thumb_url>",
    "<thumb_url_token></thumb_url_token><thumb_key></thumb_key><thumb_enc_idx></thumb_enc_idx><width>640</width>",
    "<height>0</height><height_percentage>0</height_percentage><file_size>0</file_size><min_area>0</min_area>",
    "<media_id>m1</media_id><md5></md5></imageinfo></imagelist><emojilist><emojiinfo><md5>e1</md5>",
    "<width>120</width><height>-2</height><size>0</size><desc></desc><ret>0</ret><expired_time>0</expired_time>",
    "<sns_emoji_data><url>http://e/1</url><aes_key>k</aes_key></sns_emoji_data></emojiinfo></emojilist>",
    "</user_comment></comment_user_list><shared_group_id_list><group_id>42</group_id></shared_group_id_list>",
    "<is_bidirectional_fan>1</is_bidirectional_fan><is_rich_text>0</is_rich_text><like_flag>1</like_flag>",
    "<no_change>0</no_change><ext_flag>5</ext_flag><black_user_list><user>wxid_hidden</user></black_user_list>",
    "<visible_user_list><user>wxid_shown</user></visible_user_list><group_contact_tag_list><tag>9</tag>",
    "</group_contact_tag_list><black_contact_tag_list><tag>7</tag><tag>8</tag></black_contact_tag_list>",
    "</LocalExtraInfo></SnsDataItem>",
);

fn server_object() -> MomentObject {
    let mut like = comment("wxid_liker", 1);
    like.nickname = "Liker".into();
    like.create_time = 7;
    let mut reply = comment("wxid_friend", 2);
    reply.nickname = "Friend".into();
    reply.content = "hi <3".into();
    reply.create_time = 8;
    (reply.comment_id, reply.comment_id2) = (9, 10);
    (reply.reply_comment_id, reply.reply_comment_id2) = (3, 4);
    reply.reply_username = "wxid_liker".into();
    reply.is_not_rich_text = 1;
    (reply.image_count, reply.emoji_count) = (1, 1);
    reply.images = vec![MomentCommentImage {
        url: "http://i/1".into(),
        width: 640,
        media_id: "m1".into(),
        ..Default::default()
    }];
    // Sticker details: field 2 "http://e/1", field 6 "k".
    reply.emojis = vec![MomentObjectEmoji {
        md5: "e1".into(),
        info: hex::decode("120a687474703a2f2f652f3132016b").unwrap(),
        width: 120,
        height: -2,
        ..Default::default()
    }];
    MomentObject {
        id: 14_200_000_000_000_000_999,
        nickname: "Author".into(),
        create_time: 6,
        object_desc: SERVER_XML.as_bytes().to_vec(),
        like_flag: 1,
        likes: vec![like],
        comments: vec![reply],
        ext_flag: 5,
        group_ids: vec![42],
        is_not_rich_text: 1,
        black_list: vec!["wxid_hidden".into()],
        group_users: vec!["wxid_shown".into()],
        predownload: Some((30, 1, "0-100".into())),
        black_contact_tags: vec![7, 8],
        group_contact_tags: vec![9],
        guide_top: 2,
        is_top: 1,
        ..Default::default()
    }
}

#[test]
fn a_server_object_is_stored_with_the_official_rules() {
    let staged = stage_moment(&server_object(), true).unwrap();
    assert_eq!(staged.tid, 14_200_000_000_000_000_999);
    assert_eq!(staged.user_name, "wxid_author");
    assert_eq!(staged.content.as_deref(), Some(EXPECTED_ROW));
    let mut unchanged = server_object();
    unchanged.no_change = 1;
    assert!(stage_moment(&unchanged, true).unwrap().content.is_none());
    let mut broken = server_object();
    broken.object_desc = b"<notTimeline/>".to_vec();
    assert!(stage_moment(&broken, true).is_err());
}

pub(super) fn profile() -> (
    tempfile::TempDir,
    crate::ProfileLocation,
    crate::KeyFile,
    WriteOptions,
) {
    let temp = tempfile::tempdir().unwrap();
    let (location, mut keys, _) =
        initialize_profile(temp.path().join("profile"), &[7; 32]).unwrap();
    keys.image_dat = Some(crate::ImageDatKey::derive(42, "wxid_sample_self").unwrap());
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-fixture".into(),
    };
    (temp, location, keys, options)
}

pub(super) fn reader(location: &crate::ProfileLocation, keys: &crate::KeyFile) -> ProfileReader {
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

pub(super) fn post(tid: u64, author: &str) -> StagedMoment {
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

/// `(tid, break flag, stored text)` of every listed row, newest first.
fn listed(
    location: &crate::ProfileLocation,
    keys: &crate::KeyFile,
    timeline: &MomentTimeline,
) -> Vec<(u64, i64, Option<String>)> {
    reader(location, keys)
        .moments(timeline, None, 200)
        .unwrap()
        .into_iter()
        .map(|r| (r.tid, r.break_flag, r.post.map(|p| p.content_desc)))
        .collect()
}

fn flags(rows: &[(u64, i64, Option<String>)]) -> Vec<(u64, i64)> {
    rows.iter().map(|(t, f, _)| (*t, *f)).collect()
}

const BIG: u64 = 1 << 63;

#[test]
fn pages_follow_the_official_window_rules() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let page = |anchor: u64, tids: &[u64]| {
        let rows: Vec<_> = tids.iter().map(|t| post(*t, "wxid_a")).collect();
        apply_moments_page(&location, &keys, &feed, anchor, &rows, &options).unwrap();
    };
    let t = |n: u64| BIG + n;
    // First page: the oldest row marks a gap below it.
    page(0, &[t(3), t(5), t(4)]);
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(t(5), 0), (t(4), 0), (t(3), 1)]
    );
    // The next page below t3 clears t3's flag and ends with its own gap.
    page(t(3), &[t(2), t(1)]);
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(t(5), 0), (t(4), 0), (t(3), 0), (t(2), 0), (t(1), 1)]
    );
    // A refreshed first page that reaches a continuous stored row joins it.
    page(0, &[t(6), t(5)]);
    assert_eq!(
        flags(&listed(&location, &keys, &feed))[..3],
        [(t(6), 0), (t(5), 0), (t(4), 0)]
    );
    // One that does not reach a stored row leaves a gap.
    page(0, &[t(9), t(8)]);
    assert_eq!(
        flags(&listed(&location, &keys, &feed))[..3],
        [(t(9), 0), (t(8), 1), (t(6), 0)]
    );
    // A page below t6 without t4 drops t4 and its post: deleted on the server.
    page(t(6), &[t(5), t(3)]);
    let rows = listed(&location, &keys, &feed);
    assert!(rows.iter().all(|(tid, _, _)| *tid != t(4)));
    assert!(reader(&location, &keys).moment(t(4)).unwrap().is_none());
    assert_eq!(
        reader(&location, &keys)
            .moment(t(5))
            .unwrap()
            .unwrap()
            .content_desc,
        format!("post {}", t(5))
    );
    // An empty page below t3 removes everything older.
    page(t(3), &[]);
    let rows = listed(&location, &keys, &feed);
    assert_eq!(rows.last().unwrap().0, t(3));
    assert!(reader(&location, &keys).moment(t(1)).unwrap().is_none());
    // An empty first page removes the whole feed.
    page(0, &[]);
    assert!(listed(&location, &keys, &feed).is_empty());
}

#[test]
fn ids_above_two_to_the_63_order_as_unsigned_and_split_into_halves() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let rows = [
        post(BIG - 1, "wxid_a"),
        post(BIG + 1, "wxid_a"),
        post(u64::MAX, "wxid_a"),
    ];
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(u64::MAX, 0), (BIG + 1, 0), (BIG - 1, 1)]
    );
    let page = reader(&location, &keys)
        .moments(&feed, Some(BIG + 1), 10)
        .unwrap();
    assert_eq!(page.iter().map(|r| r.tid).collect::<Vec<_>>(), [BIG - 1]);
    let relative = crate::writer::find_database(&location, "sns.db").unwrap();
    let db = crate::writer::open_write(&location, &relative, &keys, false).unwrap();
    let stored: (i64, i64, i64) = db
        .query_row(
            "SELECT tid,tid_heigh_bit,tid_low_bit FROM SnsMainTimeLineBreakFlag WHERE break_flag=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(stored, (i64::MAX, 0x7fff_ffff, 0xffff_ffff));
    let pack: (String, i64) = db
        .query_row(
            "SELECT typeof(pack_info_buf),length(CAST(pack_info_buf AS BLOB)) FROM SnsTimeLine LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(pack, ("text".into(), 2));
}

/// Break-flag rows the official Linux 4.1.13.26 client wrote on a test
/// account: `tid` is the post ID as a signed 64-bit integer, and
/// `tid_heigh_bit` and `tid_low_bit` are the high and low 32 bits of the
/// unsigned ID. The first two are from a three-row feed page, the second its
/// oldest row; the third is an album row, whose owner is replaced here.
#[test]
fn ids_split_into_the_halves_the_official_client_writes() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let (newer, oldest) = (
        -3_375_161_673_022_139_864_i64,
        -3_375_164_320_949_235_161_i64,
    );
    // The page's newest post is synthetic.
    let rows = [
        post(newer as u64 + 1_000, "wxid_a"),
        post(newer as u64, "wxid_a"),
        post(oldest as u64, "wxid_a"),
    ];
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    let album = MomentTimeline::Album("wxid_sample_owner".into());
    let album_tid = -3_724_402_934_956_453_353_i64;
    let rows = [post(album_tid as u64, "wxid_sample_owner")];
    apply_moments_page(&location, &keys, &album, 0, &rows, &options).unwrap();
    let relative = crate::writer::find_database(&location, "sns.db").unwrap();
    let db = crate::writer::open_write(&location, &relative, &keys, false).unwrap();
    let mut select = db
        .prepare(
            "SELECT tid,tid_heigh_bit,tid_low_bit,break_flag FROM SnsMainTimeLineBreakFlag \
             WHERE tid IN (?1,?2) ORDER BY tid DESC",
        )
        .unwrap();
    let stored: Vec<(i64, i64, i64, i64)> = select
        .query_map([newer, oldest], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .collect::<std::result::Result<_, _>>()
        .unwrap();
    assert_eq!(
        stored,
        [
            (newer, 3_509_126_231, 1_006_670_376, 0),
            (oldest, 3_509_125_614, 3_074_396_711, 1),
        ]
    );
    let stored: (i64, i64, i64, String) = db
        .query_row(
            "SELECT tid,tid_heigh_bit,tid_low_bit,user_name FROM SnsUserTimeLineBreakFlagV2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        (
            album_tid,
            3_427_812_163,
            1_837_077_015,
            "wxid_sample_owner".into()
        )
    );
    // The halves read back as the unsigned IDs.
    assert_eq!(
        flags(&listed(&location, &keys, &feed))[1..],
        [(newer as u64, 0), (oldest as u64, 1)]
    );
    assert_eq!(
        flags(&listed(&location, &keys, &album)),
        [(album_tid as u64, 1)]
    );
}

#[test]
fn unchanged_posts_keep_their_rows_and_albums_are_kept_apart() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let album = MomentTimeline::Album("wxid_b".into());
    apply_moments_page(
        &location,
        &keys,
        &feed,
        0,
        &[post(BIG + 5, "wxid_a"), post(BIG + 4, "wxid_b")],
        &options,
    )
    .unwrap();
    let unchanged = StagedMoment {
        tid: BIG + 5,
        user_name: String::new(),
        content: None,
    };
    apply_moments_page(
        &location,
        &keys,
        &feed,
        0,
        &[unchanged, post(BIG + 4, "wxid_b")],
        &options,
    )
    .unwrap();
    let rows = listed(&location, &keys, &feed);
    assert_eq!(
        rows[0].2.as_deref(),
        Some(format!("post {}", BIG + 5).as_str())
    );
    // An album lists only its own rows; writing it leaves the feed alone.
    apply_moments_page(
        &location,
        &keys,
        &album,
        0,
        &[post(BIG + 4, "wxid_b"), post(BIG + 2, "wxid_b")],
        &options,
    )
    .unwrap();
    apply_moments_page(
        &location,
        &keys,
        &album,
        0,
        &[post(BIG + 4, "wxid_b"), post(BIG + 2, "wxid_b")],
        &options,
    )
    .unwrap();
    assert_eq!(
        flags(&listed(&location, &keys, &album)),
        [(BIG + 4, 0), (BIG + 2, 1)]
    );
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(BIG + 5, 0), (BIG + 4, 1)]
    );
    assert!(listed(&location, &keys, &MomentTimeline::Album("wxid_c".into())).is_empty());
    let r = reader(&location, &keys);
    assert_eq!(r.moment_break_flag(&album, BIG + 2).unwrap(), Some(1));
    assert_eq!(r.moment_break_flag(&feed, BIG + 2).unwrap(), None);
    // A post read on its own changes only its SnsTimeLine row.
    apply_moment(&location, &keys, &post(BIG + 9, "wxid_c"), &options).unwrap();
    assert!(reader(&location, &keys).moment(BIG + 9).unwrap().is_some());
    assert_eq!(listed(&location, &keys, &feed).len(), 2);
}

#[test]
fn media_files_use_the_official_cache_names_and_formats() {
    let (_temp, location, keys, options) = profile();
    let photo = MomentPost::parse(fixtures::PHOTO_POST).unwrap();
    let path = moment_media_path(&photo, 0, MomentMediaVariant::Full).unwrap();
    assert!(
        path.starts_with("cache/") && path.ends_with("/Sns/Img/59/d600cc96844b3a06ac5218614aa5cb")
    );
    assert!(moment_media_path(&photo, 0, MomentMediaVariant::Thumb)
        .unwrap()
        .ends_with("/Sns/Img/a9/444ea563941a5ce1b802d482cd2d94"));
    let video = MomentPost::parse(fixtures::VIDEO_POST).unwrap();
    assert!(moment_media_path(&video, 0, MomentMediaVariant::Video)
        .unwrap()
        .ends_with("/Sns/Video/46/519c017c6c242aaf7bcd0c63c065d6.mp4"));
    assert!(matches!(
        moment_media_path(&photo, 3, MomentMediaVariant::Full),
        Err(crate::ProfileError::NotCached)
    ));
    let png = hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082").unwrap();
    assert!(matches!(
        reader(&location, &keys).moment_media(&photo, 0, MomentMediaVariant::Full),
        Err(crate::ProfileError::NotCached)
    ));
    apply_moment_media(
        &location,
        &keys,
        &photo,
        0,
        MomentMediaVariant::Full,
        &png,
        &options,
    )
    .unwrap();
    let stored = std::fs::read(location.root.join(&path)).unwrap();
    assert_eq!(&stored[..6], b"\x07\x08V2\x08\x07");
    // A 67-byte image: the 15-byte header and all 67 bytes AES-encrypted into 80.
    assert_eq!(stored.len(), 95);
    let cached = reader(&location, &keys)
        .moment_media(&photo, 0, MomentMediaVariant::Full)
        .unwrap();
    assert_eq!(
        (cached.bytes, cached.media_type.as_str()),
        (png.clone(), "image/png")
    );
    let mp4 = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".to_vec();
    apply_moment_media(
        &location,
        &keys,
        &video,
        0,
        MomentMediaVariant::Video,
        &mp4,
        &options,
    )
    .unwrap();
    let cached = reader(&location, &keys)
        .moment_media(&video, 0, MomentMediaVariant::Video)
        .unwrap();
    assert_eq!(cached.bytes, mp4);
    let mut keyless = keys.clone();
    keyless.image_dat = None;
    assert!(apply_moment_media(
        &location,
        &keyless,
        &photo,
        1,
        MomentMediaVariant::Full,
        &png,
        &options
    )
    .is_err());
}

#[test]
fn control_characters_are_written_as_pugixml_does_and_read_back_as_replacements() {
    let (_temp, location, keys, options) = profile();
    let mut object = server_object();
    object.nickname = "Au\u{1}thor".into();
    object.comments[0].content = "hi\u{2}there".into();
    object.comments[0].nickname = "Fri\u{1f}end".into();
    let staged = stage_moment(&object, true).unwrap();
    let content = staged.content.clone().unwrap();
    assert!(content.contains("<nickname>Au&#01;thor</nickname>"));
    assert!(content.contains("<content>hi&#02;there</content>"));
    assert!(content.contains("<nickname>Fri&#31;end</nickname>"));
    apply_moment(&location, &keys, &staged, &options).unwrap();
    let post = reader(&location, &keys)
        .moment(staged.tid)
        .unwrap()
        .unwrap();
    assert_eq!(post.extra.nickname, "Au\u{FFFD}thor");
    assert_eq!(post.extra.comments[0].content, "hi\u{FFFD}there");
    assert_eq!(post.extra.comments[0].nickname, "Fri\u{FFFD}end");
    // Allowed references are left to the parser.
    let row = fixtures::TEXT_POST.replace("Sample text post", "a&#x26;b &#233;");
    assert_eq!(MomentPost::parse(&row).unwrap().content_desc, "a&b é");
}

#[test]
fn control_references_in_server_xml_are_stored_as_pugixml_writes_them() {
    let (_temp, location, keys, options) = profile();
    // pugixml reads `&#1;` and `&#x1f;` as control characters and writes them
    // back as `&#01;` and `&#31;`; an XML 1.0 parser refuses them.
    let mut object = server_object();
    object.object_desc = SERVER_XML
        .replace(
            r#"<contentDesc>a &amp; b &lt;c&gt; "q"</contentDesc>"#,
            "<contentDesc>a&#1;b</contentDesc>",
        )
        .replace(r#"poiName="Café &amp; Bar""#, r#"poiName="C&#x1f;afé""#)
        .replace(
            "<username>wxid_author</username>",
            "<username>wxid_au&#2;thor</username>",
        )
        .into_bytes();
    let staged = stage_moment(&object, true).unwrap();
    let content = staged.content.clone().unwrap();
    let expected = EXPECTED_ROW
        .replace(
            "<contentDesc>a &amp; b &lt;c&gt; \"q\"</contentDesc>",
            "<contentDesc>a&#01;b</contentDesc>",
        )
        .replace("poiName=\"Café &amp; Bar\"", "poiName=\"C&#31;afé\"")
        .replace(
            "<username>wxid_author</username>",
            "<username>wxid_au&#02;thor</username>",
        );
    assert_eq!(content, expected);
    // The column holds the character itself, as the official client's does.
    assert_eq!(staged.user_name, "wxid_au\u{2}thor");
    apply_moment(&location, &keys, &staged, &options).unwrap();
    let post = reader(&location, &keys)
        .moment(staged.tid)
        .unwrap()
        .unwrap();
    assert_eq!(post.content_desc, "a\u{FFFD}b");
    // A stored row with them is written again unchanged.
    assert_eq!(restage_stored(&content).unwrap(), content);
    // A reference to a character that is not a control character, and any
    // reference in XML that already holds a placeholder noncharacter, reads
    // as U+FFFD; the noncharacter itself is kept.
    let mut object = server_object();
    object.object_desc = SERVER_XML
        .replace(
            r#"<contentDesc>a &amp; b &lt;c&gt; "q"</contentDesc>"#,
            "<contentDesc>&#xFFFE;\u{FDD1}&#1;</contentDesc>",
        )
        .into_bytes();
    let content = stage_moment(&object, true).unwrap().content.unwrap();
    assert!(content.contains("<contentDesc>\u{FFFD}\u{FDD1}\u{FFFD}</contentDesc>"));
}

#[test]
fn a_page_written_without_its_window_delete_keeps_the_rows_it_does_not_list() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let rows = [
        post(BIG + 5, "wxid_a"),
        post(BIG + 4, "wxid_a"),
        post(BIG + 3, "wxid_a"),
    ];
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    // A first page without BIG + 4 (a post that could not be read and has
    // no ID): nothing in its window is removed.
    let rows = [
        post(BIG + 6, "wxid_a"),
        post(BIG + 5, "wxid_a"),
        post(BIG + 3, "wxid_a"),
    ];
    apply_moments_page_keeping_window(&location, &keys, &feed, 0, &rows, &options).unwrap();
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(BIG + 6, 0), (BIG + 5, 0), (BIG + 4, 0), (BIG + 3, 1)]
    );
    assert!(reader(&location, &keys).moment(BIG + 4).unwrap().is_some());
    // The same page with its window delete drops it.
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    assert!(reader(&location, &keys).moment(BIG + 4).unwrap().is_none());
    // An empty page removes nothing without its window delete.
    apply_moments_page_keeping_window(&location, &keys, &feed, 0, &[], &options).unwrap();
    assert_eq!(listed(&location, &keys, &feed).len(), 3);
}

#[test]
fn a_post_removed_by_another_list_reads_as_a_gap() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let album = MomentTimeline::Album("wxid_b".into());
    let rows = [
        post(BIG + 5, "wxid_a"),
        post(BIG + 4, "wxid_b"),
        post(BIG + 3, "wxid_a"),
    ];
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    apply_moments_page(
        &location,
        &keys,
        &album,
        0,
        &[post(BIG + 4, "wxid_b")],
        &options,
    )
    .unwrap();
    // The album's empty page removes its rows and their posts, as the
    // official writer does, though the feed still lists that post.
    apply_moments_page(&location, &keys, &album, 0, &[], &options).unwrap();
    let r = reader(&location, &keys);
    assert!(r.moment(BIG + 4).unwrap().is_none());
    assert_eq!(flags(&listed(&location, &keys, &feed)), [(BIG + 5, 1)]);
    assert_eq!(r.moment_break_flag(&feed, BIG + 5).unwrap(), Some(1));
    // Below the missing post the feed reads on as stored.
    let below = r.moments(&feed, Some(BIG + 4), 10).unwrap();
    assert_eq!(below.iter().map(|r| r.tid).collect::<Vec<_>>(), [BIG + 3]);
}

#[test]
fn a_null_break_flag_reads_as_joined() {
    let (_temp, location, keys, options) = profile();
    let feed = MomentTimeline::Feed;
    let rows = [post(BIG + 2, "wxid_a"), post(BIG + 1, "wxid_a")];
    apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    let relative = crate::writer::find_database(&location, "sns.db").unwrap();
    let db = crate::writer::open_write(&location, &relative, &keys, false).unwrap();
    db.execute("UPDATE SnsMainTimeLineBreakFlag SET break_flag=NULL", [])
        .unwrap();
    assert_eq!(
        flags(&listed(&location, &keys, &feed)),
        [(BIG + 2, 0), (BIG + 1, 0)]
    );
    assert_eq!(
        reader(&location, &keys)
            .moment_break_flag(&feed, BIG + 1)
            .unwrap(),
        Some(0)
    );
}

#[test]
fn stored_timeline_rows_orders_unsigned_tids_keeps_notice_muted_and_reports_coverage() {
    let temp = tempfile::tempdir().unwrap();
    let (location, mut keys, _) =
        initialize_profile(temp.path().join("profile"), &[9; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "sns-search-test".into(),
    };
    // Profile without sns.db reports has_database=false and empty rows.
    std::fs::remove_file(location.root().join("db_storage/sns/sns.db")).unwrap();
    keys.databases.remove("sns/sns.db");
    let empty_reader = reader(&location, &keys);
    assert!(empty_reader
        .stored_timeline_rows(None, None, 10)
        .unwrap()
        .is_empty());
    let empty_cov = empty_reader.stored_moments_coverage(None, None).unwrap();
    assert!(!empty_cov.has_database);
    assert_eq!(empty_cov.saved_count, 0);
    assert!(!empty_cov.has_gaps);

    let feed = MomentTimeline::Feed;
    let make = |tid: u64, author: &str| {
        let xml = format!(
            "<TimelineObject><username>{author}</username><contentDesc>p {tid}</contentDesc>\
             <ContentObject><type>2</type></ContentObject></TimelineObject>"
        );
        crate::stage_moment(
            &MomentObject {
                id: tid,
                create_time: 100,
                object_desc: xml.into_bytes(),
                ..Default::default()
            },
            true,
        )
        .unwrap()
    };
    let rows = vec![
        make(u64::MAX, "wxid_a"),
        make(BIG + 5, "wxid_b"),
        make(BIG, "wxid_a"),
        make(BIG - 1, "wxid_a"),
        make(42, "wxid_b"),
    ];
    let key = crate::apply_initialize_moments(&location, &keys, &[9; 32], &options).unwrap();
    keys.databases.insert("sns/sns.db".into(), key);
    crate::apply_moments_page(&location, &keys, &feed, 0, &rows, &options).unwrap();
    // Muting notices on BIG+5 writes SnsIgnoredDataItem; the post stays visible in the feed.
    crate::apply_moments_sync(
        &location,
        &keys,
        &[crate::MomentSyncWrite::Mute {
            tid: BIG + 5,
            muted: true,
        }],
        &options,
    )
    .unwrap();

    let r = reader(&location, &keys);
    let all: Vec<u64> = r
        .stored_timeline_rows(None, None, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.tid)
        .collect();
    assert_eq!(all, [u64::MAX, BIG + 5, BIG, BIG - 1, 42]);

    // `before = Some(BIG)` crosses the signed i64 boundary cleanly.
    let below_big: Vec<u64> = r
        .stored_timeline_rows(None, Some(BIG), 10)
        .unwrap()
        .into_iter()
        .map(|row| row.tid)
        .collect();
    assert_eq!(below_big, [BIG - 1, 42]);

    // Author filter scopes both rows and coverage.
    let only_a: Vec<u64> = r
        .stored_timeline_rows(Some("wxid_a"), None, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.tid)
        .collect();
    assert_eq!(only_a, [u64::MAX, BIG, BIG - 1]);

    // Without terminal_tid, break_flag=1 on oldest row 42 reports has_gaps=true.
    let feed_cov = r.stored_moments_coverage(None, None).unwrap();
    assert!(feed_cov.has_database);
    assert_eq!(feed_cov.saved_count, 5);
    assert!(feed_cov.has_gaps);

    // With terminal_tid=Some(42) (the oldest row), has_gaps becomes false; an
    // earlier terminal_tid like BIG still reports has_gaps=true because older
    // rows exist below it.
    assert!(!r.stored_moments_coverage(None, Some(42)).unwrap().has_gaps);
    assert!(r.stored_moments_coverage(None, Some(BIG)).unwrap().has_gaps);

    // Album pages leave break_flag=1 on the oldest row; supplying its terminal_tid
    // reports has_gaps=false without mutating stored break flags.
    let album_a = MomentTimeline::Album("wxid_a".into());
    let album_rows = vec![
        make(u64::MAX, "wxid_a"),
        make(BIG, "wxid_a"),
        make(BIG - 1, "wxid_a"),
    ];
    crate::apply_moments_page(&location, &keys, &album_a, 0, &album_rows, &options).unwrap();
    let r2 = reader(&location, &keys);
    let author_gap = r2.stored_moments_coverage(Some("wxid_a"), None).unwrap();
    assert!(author_gap.has_database);
    assert_eq!(author_gap.saved_count, 3);
    assert!(author_gap.has_gaps);
    let author_done = r2
        .stored_moments_coverage(Some("wxid_a"), Some(BIG - 1))
        .unwrap();
    assert_eq!(author_done.saved_count, 3);
    assert!(!author_done.has_gaps);
    // An older row below terminal_tid=BIG still flags a gap.
    assert!(
        r2.stored_moments_coverage(Some("wxid_a"), Some(BIG))
            .unwrap()
            .has_gaps
    );

    // Deleting a feed-only post (BIG + 5, not in any album) removes it from
    // `stored_timeline_rows` and reduces `saved_count`.
    crate::apply_moments_sync(
        &location,
        &keys,
        &[crate::MomentSyncWrite::DeletePost { tid: BIG + 5 }],
        &options,
    )
    .unwrap();
    let r3 = reader(&location, &keys);
    let after_del: Vec<u64> = r3
        .stored_timeline_rows(None, None, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.tid)
        .collect();
    assert_eq!(after_del, [u64::MAX, BIG, BIG - 1, 42]);
    assert_eq!(
        r3.stored_moments_coverage(None, None).unwrap().saved_count,
        4
    );
}
