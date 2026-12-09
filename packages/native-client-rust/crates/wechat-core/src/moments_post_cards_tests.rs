//! Shared posts through the test upstream: covers uploaded as photos, the
//! post content and client ID each kind is sent with, and refused input.
use super::*;
use crate::moments_post_card_types::{MomentCover, MomentPhotoSet};

fn cover_source(core: &Core) -> MomentCover {
    let id = core
        .upload_source("one", "cover.png", "image/png", &png(300, 300))
        .unwrap()
        .id;
    MomentCover {
        source: Some(id),
        url: None,
    }
}

fn cover_url(url: &str) -> MomentCover {
    MomentCover {
        source: None,
        url: Some(url.into()),
    }
}

fn shared(content: MomentContent) -> MomentPostRequest {
    MomentPostRequest {
        content,
        visibility: Some(MomentVisibility::OnlyMe),
        mentions: vec![],
    }
}

fn link(cover: Option<MomentCover>) -> MomentContent {
    MomentContent::Link {
        text: "worth a read".into(),
        title: "Example page".into(),
        url: "https://example.com/post/1".into(),
        cover,
        app_id: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_uploads_its_cover_as_a_photo_and_is_sent_as_a_shared_link() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let cover = cover_source(&core);
    let job = post(&core, "link", shared(link(Some(cover)))).await;
    assert_eq!(
        job.result.phase,
        MomentPostPhase::Done,
        "{:?}",
        job.result.code
    );
    assert_eq!((job.result.uploaded, job.result.media), (1, 1));
    let sent = uploads(&server);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].kind, wechat_protocol::moments::SnsUploadKind::Photo);
    assert_eq!(&sent[0].data[..2], b"\xff\xd8");
    let request = posts(&server).remove(0);
    let PostContent::Link(link) = &request.object.content else {
        panic!("a link post expected");
    };
    assert_eq!(
        (link.title.as_str(), link.url.as_str()),
        ("Example page", "https://example.com/post/1")
    );
    assert_eq!(
        (link.source_username.as_str(), link.brand_contact_type),
        ("", 0)
    );
    let cover = link.cover.as_ref().expect("the uploaded cover");
    assert_eq!(cover.url, "http://mmsns.example.qpic.cn/mmsns/item1/0");
    assert_eq!((cover.width, cover.height), (300, 300));
    assert_eq!(request.object.text, "worth a read");
    // The link composer's type is 2.
    let expected = format!("publish_{}_2", request.object.create_time);
    assert_eq!(
        request.client_id,
        crate::media::hex_string(&wechat_protocol::crypto::md5(expected.as_bytes()))
    );
    assert!(server.covers.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_without_a_cover_uploads_nothing() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let job = post(&core, "bare", shared(link(None))).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    assert_eq!(job.result.media, 0);
    assert!(uploads(&server).is_empty());
    let request = posts(&server).remove(0);
    assert!(matches!(&request.object.content, PostContent::Link(l) if l.cover.is_none()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_photo_set_article_fetches_its_cover_over_https_and_uploads_both() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    *server.cover_bytes.lock().unwrap() = Some(png(200, 100));
    let photo_cover = cover_source(&core);
    let request = shared(MomentContent::Article {
        text: String::new(),
        title: "Photo set".into(),
        url: "https://mp.weixin.qq.com/s/example".into(),
        account: Some("gh_example".into()),
        account_name: Some("Example account".into()),
        brand_type: Some(6),
        // Fetched as https://.
        cover: Some(cover_url("http://mmbiz.example.com/cover.png")),
        photo_set: Some(MomentPhotoSet {
            count: 5,
            cover: photo_cover,
        }),
        app_id: None,
    });
    let job = post(&core, "article", request).await;
    assert_eq!(
        job.result.phase,
        MomentPostPhase::Done,
        "{:?}",
        job.result.code
    );
    assert_eq!(
        server.covers.lock().unwrap().as_slice(),
        ["https://mmbiz.example.com/cover.png"]
    );
    assert_eq!(uploads(&server).len(), 2);
    let request = posts(&server).remove(0);
    let PostContent::PhotoArticle(article) = &request.object.content else {
        panic!("a photo-set article expected");
    };
    assert_eq!(article.photo_count, 5);
    assert_eq!(article.link.source_username, "gh_example");
    assert_eq!(article.link.brand_contact_type, 6);
    // The article cover first, then the photo-set cover.
    let cover = article.link.cover.as_ref().unwrap();
    assert_eq!((cover.width, cover.height), (200, 100));
    assert_eq!(
        article.photo_cover.url,
        "http://mmsns.example.qpic.cn/mmsns/item2/0"
    );
    let expected = format!("publish_{}_5", request.object.create_time);
    assert_eq!(
        request.client_id,
        crate::media::hex_string(&wechat_protocol::crypto::md5(expected.as_bytes()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standard_article_names_its_account() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let request = shared(MomentContent::Article {
        text: "good read".into(),
        title: "An article".into(),
        url: "https://mp.weixin.qq.com/s/example".into(),
        account: Some("gh_example".into()),
        account_name: Some("Example account".into()),
        brand_type: None,
        cover: None,
        photo_set: None,
        app_id: None,
    });
    let job = post(&core, "standard", request).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    let request = posts(&server).remove(0);
    let PostContent::Link(link) = &request.object.content else {
        panic!("a link post expected");
    };
    assert_eq!(
        (link.source_username.as_str(), link.source_nickname.as_str()),
        ("gh_example", "Example account")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cover_that_cannot_be_fetched_fails_the_job_before_anything_is_sent() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let request = shared(link(Some(cover_url("https://example.com/cover.png"))));
    let job = post(&core, "no-cover", request).await;
    assert_eq!(job.result.phase, MomentPostPhase::Failed);
    assert_eq!(job.result.remote_outcome, MomentPostOutcome::NotAttempted);
    assert_eq!(job.result.code.as_deref(), Some("moment_cover_unavailable"));
    assert!(uploads(&server).is_empty());
    assert!(posts(&server).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_posts_with_invalid_parts_are_refused_at_admission() {
    let server = Arc::new(Server::default());
    let (_temporary, _core) = fixture(server.clone());
    let refused = |content: MomentContent| validate(&shared(content)).unwrap_err();
    let link_with = |title: &str, url: &str, cover: Option<MomentCover>| MomentContent::Link {
        text: String::new(),
        title: title.into(),
        url: url.into(),
        cover,
        app_id: None,
    };
    for content in [
        link_with("", "https://example.com/", None),
        link_with("Title", "ftp://example.com/", None),
        link_with("Title", "https://example.com/\n", None),
        link_with(
            "Title",
            "https://example.com/",
            Some(MomentCover {
                source: Some("a".into()),
                url: Some("https://example.com/c.png".into()),
            }),
        ),
        link_with(
            "Title",
            "https://example.com/",
            Some(MomentCover {
                source: None,
                url: None,
            }),
        ),
    ] {
        assert!(codes::INVALID_MOMENT_POST.is(&refused(content)));
    }
    for url in [
        "ftp://example.com/c.png",
        "https://127.0.0.1/c.png",
        "https://user:pass@example.com/c.png",
        "https://example.com:8443/c.png",
    ] {
        let error = refused(link_with(
            "Title",
            "https://example.com/",
            Some(cover_url(url)),
        ));
        assert!(
            codes::INVALID_MOMENT_COVER_URL.is(&error),
            "{url}: {error:#}"
        );
    }
    let photo_set = MomentContent::Article {
        text: String::new(),
        title: "T".into(),
        url: "https://mp.weixin.qq.com/s/x".into(),
        account: None,
        account_name: None,
        brand_type: None,
        cover: None,
        photo_set: Some(MomentPhotoSet {
            count: 0,
            cover: cover_url("https://example.com/c.png"),
        }),
        app_id: None,
    };
    assert!(codes::INVALID_MOMENT_POST.is(&refused(photo_set)));
    // Nothing reached the server.
    assert!(server.asked.lock().unwrap().is_empty());
}

fn composer_type(request: &PostRequest) -> String {
    let expected = |ui: u32| {
        crate::media::hex_string(&wechat_protocol::crypto::md5(
            format!("publish_{}_{ui}", request.object.create_time).as_bytes(),
        ))
    };
    (0..10)
        .find(|ui| expected(*ui) == request.client_id)
        .map(|ui| ui.to_string())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_posts_and_live_streams_upload_nothing_and_keep_their_addresses() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let video = shared(MomentContent::ChannelsVideo {
        text: "watch".into(),
        object_id: "14000000000000000001".into(),
        object_nonce_id: "123_0_0_0_0".into(),
        feed_type: Some(4),
        nickname: Some("Channel".into()),
        avatar: None,
        description: None,
        media_count: Some(1),
        live_id: None,
        username: Some("v2_example@finder".into()),
        biz_username: None,
        auth_icon_type: None,
        auth_icon_url: None,
        media: vec![crate::moments_post_card_types::MomentChannelsMedia {
            media_type: Some(4),
            url: Some("http://finder.video.qq.com/v".into()),
            duration: Some(15),
            ..Default::default()
        }],
    });
    let live = shared(MomentContent::ChannelsLive {
        text: String::new(),
        live_id: "9000000000000000001".into(),
        username: "v2_example@finder".into(),
        object_id: "14000000000000000002".into(),
        nonce_id: "987_0_0_0_0".into(),
        cover_url: Some("https://finder.video.qq.com/c".into()),
        nickname: None,
        head_url: None,
        description: Some("Live".into()),
        live_status: Some(1),
        auth_icon_url: None,
        width: Some(720),
        height: Some(1280),
    });
    for (key, request) in [("video", video), ("live", live)] {
        let job = post(&core, key, request).await;
        assert_eq!(
            job.result.phase,
            MomentPostPhase::Done,
            "{key}: {:?}",
            job.result.code
        );
        assert_eq!(job.result.media, 0);
    }
    assert!(uploads(&server).is_empty());
    let sent = posts(&server);
    let PostContent::ChannelsVideo(feed) = &sent[0].object.content else {
        panic!("a Channels post expected");
    };
    assert_eq!(
        (feed.feed_type.as_str(), feed.media[0].url.as_str()),
        ("4", "http://finder.video.qq.com/v")
    );
    assert_eq!(feed.media[0].video_play_duration, "15");
    assert_eq!(composer_type(&sent[0]), "3");
    let PostContent::ChannelsLive(stream) = &sent[1].object.content else {
        panic!("a Channels live stream expected");
    };
    assert_eq!((stream.width, stream.live_status.as_str()), (720, "1"));
    assert_eq!(composer_type(&sent[1]), "4");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lite_app_page_and_a_note_upload_their_covers() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let lite = shared(MomentContent::LiteApp {
        text: String::new(),
        title: "Lite".into(),
        url: None,
        lite_app_id: "wxalite123".into(),
        path: Some("pages/detail".into()),
        query: None,
        lite_app_source: None,
        min_version: None,
        app_id: Some("wx123".into()),
        cover: Some(cover_source(&core)),
    });
    let note = shared(MomentContent::Note {
        text: String::new(),
        title: "Trip".into(),
        favorite_id: 1024,
        items: vec![crate::moments_post_card_types::MomentNoteItem {
            data_type: 1,
            fields: [("datadesc".to_owned(), "Trip".to_owned())].into(),
            ..Default::default()
        }],
        author: None,
        editor: None,
        edit_time: Some(1_796_799_900),
        edit_user: None,
        cover: Some(cover_source(&core)),
    });
    for (key, request) in [("lite", lite), ("note", note)] {
        let job = post(&core, key, request).await;
        assert_eq!(
            job.result.phase,
            MomentPostPhase::Done,
            "{key}: {:?}",
            job.result.code
        );
        assert_eq!((job.result.uploaded, job.result.media), (1, 1));
    }
    let sent = posts(&server);
    let PostContent::LiteApp(lite) = &sent[0].object.content else {
        panic!("a LiteApp page expected");
    };
    assert_eq!(
        (
            lite.lite_app_id.as_str(),
            lite.path.as_str(),
            lite.app_id.as_str()
        ),
        ("wxalite123", "pages/detail", "wx123")
    );
    assert!(lite.cover.is_some());
    let PostContent::Note(note) = &sent[1].object.content else {
        panic!("a note expected");
    };
    assert_eq!((note.favorite_id, note.edit_time), (1024, 1_796_799_900));
    assert_eq!(note.items[0].fields, [("datadesc".into(), "Trip".into())]);
    assert!(note.cover.is_some());
    assert_eq!(composer_type(&sent[0]), "2");
    assert_eq!(composer_type(&sent[1]), "2");
}

#[test]
fn a_note_item_with_a_field_the_serializer_has_no_plain_element_for_is_refused() {
    let note = |name: &str| {
        shared(MomentContent::Note {
            text: String::new(),
            title: "T".into(),
            favorite_id: 1,
            items: vec![crate::moments_post_card_types::MomentNoteItem {
                data_type: 1,
                fields: [(name.to_owned(), "v".to_owned())].into(),
                ..Default::default()
            }],
            author: None,
            editor: None,
            edit_time: None,
            edit_user: None,
            cover: None,
        })
    };
    assert!(validate(&note("datadesc")).is_ok());
    for name in ["dataitemsource", "weburlitem", "x"] {
        assert!(codes::INVALID_MOMENT_POST.is(&validate(&note(name)).unwrap_err()));
    }
}

#[test]
fn a_channels_post_with_a_multi_line_description_is_admitted() {
    let request = shared(MomentContent::ChannelsVideo {
        text: String::new(),
        object_id: "1".into(),
        object_nonce_id: "n".into(),
        feed_type: None,
        nickname: None,
        avatar: None,
        description: Some("line one\nline two".into()),
        media_count: None,
        live_id: None,
        username: None,
        biz_username: None,
        auth_icon_type: None,
        auth_icon_url: None,
        media: vec![],
    });
    assert!(validate(&request).is_ok());
}
