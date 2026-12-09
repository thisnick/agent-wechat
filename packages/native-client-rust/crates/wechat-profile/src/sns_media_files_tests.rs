//! Which files of a post's media are offered, read from rows in the stored
//! form. Server posts are written by [`stage_moment`] first; one row is
//! written by hand, following the element names the official Linux 4.1.13.26
//! client stores, with synthetic values.
use super::*;
use crate::{initialize_profile, ProfileReader, ReadOptions, WriteOptions};

const BIG: u64 = 1 << 63;

/// One media item with a thumbnail and a full file.
fn media(id: u32, size: &str) -> String {
    format!(
        "<media><id>{id}</id><type>2</type>\
         <url type=\"1\">https://mmbiz.qpic.cn/sample/{id}/0?wx_fmt=jpeg</url>\
         <thumb type=\"1\">https://mmsns.qpic.cn/sample/{id}/150</thumb>{size}</media>"
    )
}

const SIZED: &str = "<size width=\"1080\" height=\"720\" totalSize=\"52000\"/>";

/// The staged row of a server post of `kind` with `media` and `extra` in its
/// `<ContentObject>`.
fn staged(id: u64, kind: u32, media: &str, extra: &str) -> StagedMoment {
    let xml = format!(
        "<TimelineObject><id>{id}</id><username>wxid_author</username><createTime>5</createTime>\
         <ContentObject><contentStyle>{kind}</contentStyle><title>Shared</title>\
         <contentUrl>https://example.com/page</contentUrl>\
         <mediaList>{media}</mediaList>{extra}</ContentObject></TimelineObject>"
    );
    let object = MomentObject {
        id,
        create_time: 5,
        object_desc: xml.into_bytes(),
        ..Default::default()
    };
    stage_moment(&object, true).unwrap()
}

fn files(row: &StagedMoment) -> (MomentMediaFiles, Option<MomentMediaFiles>) {
    let content = row.content.as_deref().unwrap();
    assert!(content.contains("<type>"), "{content}");
    let post = MomentPost::parse(content).unwrap();
    (
        MomentMediaFiles::parse(content).unwrap(),
        MomentMediaFiles::of_post(&post),
    )
}

/// `<mmreadershare>` of an Official Account photo post.
fn reader_share(show: u32, pictures: u32) -> String {
    format!(
        "<mmreadershare><itemshowtype>{show}</itemshowtype><piccount>{pictures}</piccount></mmreadershare>"
    )
}

#[test]
fn share_cards_offer_only_thumbnails() {
    let one = media(1, SIZED);
    for kind in [3, 4, 5, 6, 26, 30, 41, 42] {
        let row = staged(BIG + 1, kind, &one, "");
        let thumbnail = MomentMediaFiles::ThumbnailOnly;
        assert_eq!(files(&row), (thumbnail, Some(thumbnail)), "type {kind}");
    }
    for kind in [1, 2, 15, 28, 34, 36, 47, 48, 54, 60] {
        let row = staged(BIG + 1, kind, &one, "");
        let all = MomentMediaFiles::All;
        assert_eq!(files(&row), (all, Some(all)), "type {kind}");
    }
}

#[test]
fn an_official_account_photo_post_offers_full_files() {
    let two = format!("{}{}", media(1, SIZED), media(2, SIZED));
    let row = staged(BIG + 1, 3, &two, &reader_share(8, 2));
    // The parsed post can't tell: the stored row decides.
    assert_eq!(files(&row), (MomentMediaFiles::All, None));
    // Each condition the official client checks.
    let no_size = format!("{}{}", media(1, SIZED), media(2, ""));
    for (media, share) in [
        (two.as_str(), reader_share(0, 2)),
        (two.as_str(), reader_share(8, 0)),
        (two.as_str(), String::new()),
        (no_size.as_str(), reader_share(8, 2)),
    ] {
        let row = staged(BIG + 1, 3, media, &share);
        assert_eq!(
            files(&row),
            (MomentMediaFiles::ThumbnailOnly, None),
            "{share}"
        );
    }
    // A row as the official client stores one, written by hand: `<type>`,
    // and the second item's size with all three attributes.
    let official = "<TimelineObject><id>9305357566071262703</id><username>wxid_author</username>\
        <createTime>5</createTime><ContentObject><type>3</type><contentSubStyle>0</contentSubStyle>\
        <mediaList><media><id>1</id><type>2</type><url type=\"1\">https://mmbiz.qpic.cn/a/0</url>\
        <thumb type=\"1\">https://mmsns.qpic.cn/a/150</thumb>\
        <size width=\"640\" height=\"480\" totalSize=\"1000\"></size></media>\
        <media><id>2</id><type>2</type><url type=\"1\">https://mmbiz.qpic.cn/b/0</url>\
        <thumb type=\"1\">https://mmsns.qpic.cn/b/150</thumb>\
        <size width=\"640\" height=\"480\" totalSize=\"1000\"></size></media></mediaList>\
        <mmreadershare><itemshowtype>8</itemshowtype><nativepage>0</nativepage>\
        <piccount>2</piccount></mmreadershare></ContentObject></TimelineObject>";
    assert_eq!(
        MomentMediaFiles::parse(official).unwrap(),
        MomentMediaFiles::All
    );
    let link = official.replace("<itemshowtype>8", "<itemshowtype>0");
    assert_eq!(
        MomentMediaFiles::parse(&link).unwrap(),
        MomentMediaFiles::ThumbnailOnly
    );
}

#[test]
fn the_reader_reads_the_stored_row_only_when_needed() {
    let temp = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(temp.path().join("profile"), &[7; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-media-files-fixture".into(),
    };
    let two = format!("{}{}", media(1, SIZED), media(2, SIZED));
    let photos = staged(BIG + 1, 3, &two, &reader_share(8, 2));
    let link = staged(BIG + 2, 3, &media(3, SIZED), "");
    let unstored = staged(BIG + 3, 3, &two, &reader_share(8, 2));
    apply_moment(&location, &keys, &photos, &options).unwrap();
    apply_moment(&location, &keys, &link, &options).unwrap();
    let reader = ProfileReader::open(
        location,
        keys,
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let parsed = |row: &StagedMoment| MomentPost::parse(row.content.as_deref().unwrap()).unwrap();
    let (photos_post, link_post, unstored_post) =
        (parsed(&photos), parsed(&link), parsed(&unstored));
    let found = reader
        .moment_media_files(&[
            (photos.tid, &photos_post),
            (link.tid, &link_post),
            (unstored.tid, &unstored_post),
        ])
        .unwrap();
    assert_eq!(
        found,
        [
            (photos.tid, MomentMediaFiles::All),
            (link.tid, MomentMediaFiles::ThumbnailOnly),
            // Not stored: taken as a share card.
            (unstored.tid, MomentMediaFiles::ThumbnailOnly),
        ]
    );
    let many = vec![(1, &link_post); MAX_MOMENT_ROWS + 1];
    assert!(matches!(
        reader.moment_media_files(&many),
        Err(ProfileError::InvalidQuery)
    ));
}
