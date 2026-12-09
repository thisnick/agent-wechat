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
        account: "gh_example".into(),
        account_name: "Example account".into(),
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
        account: "gh_example".into(),
        account_name: "Example account".into(),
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
        account: "gh_x".into(),
        account_name: "X".into(),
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
