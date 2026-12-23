use super::*;
use crate::engine::tests::login;
use wechat_protocol::moments::{self as m, SnsActionGroup, SnsObject};

fn rpc(engine: &Engine, session: &Session, request: MomentsRpc) -> Vec<u8> {
    serde_json::from_value(
        engine
            .request(Request::Moments {
                session: session.clone(),
                request,
            })
            .unwrap(),
    )
    .unwrap()
}

fn poll(engine: &Engine, session: &Session) -> bool {
    let reply: PollReply = serde_json::from_value(
        engine
            .request(Request::Poll {
                session: session.clone(),
                after: u64::MAX,
            })
            .unwrap(),
    )
    .unwrap();
    reply.moments
}

fn publish(engine: &Engine, author: Option<&str>, notify: bool) -> u64 {
    let reply = engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: author.map(str::to_owned),
            text: "A <synthetic> post".into(),
            notify,
            location: None,
            media: Vec::new(),
            share: None,
            content_style: None,
        })
        .unwrap();
    reply["id"].as_str().unwrap().parse().unwrap()
}

fn act(
    engine: &Engine,
    post: u64,
    from: &str,
    kind: MomentActionKind,
    text: Option<&str>,
) -> Value {
    engine
        .control(Control::MomentAction {
            account: "personal".into(),
            post: post.to_string(),
            from: from.into(),
            kind,
            text: text.map(str::to_owned),
            comment: None,
            reply_to: None,
            image_count: 0,
            sticker_count: 0,
            notify: true,
        })
        .unwrap()
}

fn repeats(engine: &Engine) -> u64 {
    engine.snapshot().unwrap()["accounts"][0]["moments"]["repeats"]
        .as_u64()
        .unwrap()
}

#[test]
fn posts_and_contact_actions_come_back_through_the_moments_sync_under_its_own_key() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-sync-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let own_post = publish(&engine, None, false);
    assert!(
        own_post > 1 << 53,
        "post IDs need more than a JavaScript number"
    );
    assert!(
        !poll(&engine, &session),
        "a post published quietly raises no notice"
    );
    let comment = act(
        &engine,
        own_post,
        "sim_mei",
        MomentActionKind::Comment,
        Some("Nice"),
    );
    assert_eq!(comment["commentId"], 1);
    act(
        &engine,
        own_post,
        "sim_daniel",
        MomentActionKind::Like,
        None,
    );
    // One notice for both actions, taken by the first poll.
    assert!(poll(&engine, &session));
    assert!(!poll(&engine, &session));

    let reply = m::decode_sync(&rpc(&engine, &session, MomentsRpc::Sync { key: vec![] })).unwrap();
    let ids: Vec<i32> = reply.commands.iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        [
            m::SYNC_CMD_OBJECT,
            m::SYNC_CMD_ACTION_GROUP,
            m::SYNC_CMD_ACTION_GROUP
        ]
    );
    let post = SnsObject::decode(&reply.commands[0].payload).unwrap();
    assert_eq!(
        (post.id, post.username.as_str()),
        (own_post, "sim_personal")
    );
    assert!(String::from_utf8_lossy(&post.object_desc).contains("A &lt;synthetic&gt; post"));
    let commented = SnsActionGroup::decode(&reply.commands[1].payload).unwrap();
    assert_eq!(commented.id, own_post);
    assert_eq!(
        commented.current.action_kind(),
        Some(m::SnsActionKind::Comment)
    );
    assert_eq!(
        (
            commented.current.comment_id,
            commented.current.content.as_str()
        ),
        (1, "Nice")
    );
    assert_eq!(commented.current.from_username, "sim_mei");
    assert_eq!(commented.current.to_username, "sim_personal");
    let liked = SnsActionGroup::decode(&reply.commands[2].payload).unwrap();
    assert_eq!(liked.current.action_kind(), Some(m::SnsActionKind::Like));
    assert_ne!(liked.client_id, commented.client_id);
    assert_eq!(
        wechat_protocol::wire::decode_cursor(&reply.key).unwrap(),
        [(KEY_ID, 3)]
    );

    // Merged into a message key, as the hub keeps it: nothing new, and the
    // message stream still reads its own value.
    let merged =
        wechat_protocol::wire::apply_cursor(&encode_cursor(5).unwrap(), &reply.key, 0).unwrap();
    assert_eq!(decode_cursor(&merged).unwrap(), 5);
    let again = m::decode_sync(&rpc(&engine, &session, MomentsRpc::Sync { key: merged })).unwrap();
    assert!(again.commands.is_empty());
    assert_eq!(
        wechat_protocol::wire::decode_cursor(&again.key).unwrap(),
        [(KEY_ID, 3)]
    );
    assert_eq!(repeats(&engine), 0);
    // A key that lost the Moments stream's value is counted.
    let lost = m::decode_sync(&rpc(
        &engine,
        &session,
        MomentsRpc::Sync {
            key: encode_cursor(5).unwrap(),
        },
    ))
    .unwrap();
    assert_eq!(lost.commands.len(), 3);
    assert_eq!(repeats(&engine), 1);
    // A key with a stream it does not know is refused.
    let foreign =
        wechat_protocol::wire::apply_cursor(&encode_cursor(5).unwrap(), &encode_key(7, 1), 0)
            .unwrap();
    assert!(decode_cursor(&foreign).is_err());
}

fn encode_key(id: u64, value: u64) -> Vec<u8> {
    p::message(&[
        p::uint(1, 1),
        p::bytes(
            2,
            &p::message(&[p::uint(1, id), p::uint(2, value)]).unwrap(),
        ),
    ])
    .unwrap()
}

#[test]
fn the_accounts_likes_and_comments_change_the_post_the_replies_carry() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-react-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let id = publish(&engine, Some("sim_mei"), true);
    let comment = |client_id: &str, text: Option<&str>| {
        let raw = rpc(
            &engine,
            &session,
            MomentsRpc::Comment {
                id,
                client_id: client_id.into(),
                text: text.map(str::to_owned),
                reply_comment_id: None,
                reply_username: None,
            },
        );
        m::decode_comment(&raw, id).unwrap().unwrap()
    };
    let liked = comment("sns_comment:like", None);
    assert_eq!(liked.likes.len(), 1);
    assert_eq!(liked.likes[0].username, "sim_personal");
    let commented = comment("sns_comment:one", Some("Hello"));
    assert_eq!(commented.comments.len(), 1);
    let ours = &commented.comments[0];
    assert_eq!((ours.comment_id, ours.content.as_str()), (1, "Hello"));
    // The same client ID again changes nothing.
    assert_eq!(comment("sns_comment:one", Some("Hello")).comments.len(), 1);

    let op = |comment: Option<i32>| {
        m::decode_object_op(&rpc(
            &engine,
            &session,
            MomentsRpc::ObjectOp { id, comment },
        ))
        .unwrap()
    };
    op(None);
    op(Some(1));
    let read = m::decode_object_detail(&rpc(&engine, &session, MomentsRpc::Post { id }), id)
        .unwrap()
        .unwrap();
    assert!(read.likes.is_empty() && read.comments.is_empty());
    let missing = rpc(&engine, &session, MomentsRpc::Post { id: id + 1 });
    assert!(m::decode_object_detail(&missing, id + 1).unwrap().is_none());

    // A contact deletes their own comment; another's is refused.
    let theirs = act(
        &engine,
        id,
        "sim_daniel",
        MomentActionKind::Comment,
        Some("Hi"),
    );
    let delete = |from: &str| {
        engine.control(Control::MomentAction {
            account: "personal".into(),
            post: id.to_string(),
            from: from.into(),
            kind: MomentActionKind::DeleteComment,
            text: None,
            comment: theirs["commentId"].as_i64().map(|c| c as i32),
            reply_to: None,
            image_count: 0,
            sticker_count: 0,
            notify: true,
        })
    };
    assert!(delete("sim_mei").is_err());
    delete("sim_daniel").unwrap();
    let reply = m::decode_sync(&rpc(&engine, &session, MomentsRpc::Sync { key: vec![] })).unwrap();
    let deleted = SnsActionGroup::decode(&reply.commands.last().unwrap().payload).unwrap();
    assert_eq!(
        deleted.current.action_kind(),
        Some(m::SnsActionKind::DeleteComment)
    );
    assert_eq!(deleted.current.comment_id, 2);
}

fn xml(author: &str, text: &str) -> String {
    format!(
        "{UNASSIGNED}<username>{author}</username><createTime>1796700000</createTime>\
         <contentDesc>{text}</contentDesc></TimelineObject>"
    )
}

fn published(engine: &Engine, session: &Session, client_id: &str, text: &str) -> SnsObject {
    let request = MomentsRpc::Publish {
        client_id: client_id.into(),
        create_time: 1_796_700_000,
        xml: xml("sim_personal", text),
    };
    m::decode_post(&rpc(engine, session, request)).unwrap()
}

fn feed(engine: &Engine, session: &Session, max_id: u64) -> Vec<u64> {
    let page = m::decode_timeline(&rpc(engine, session, MomentsRpc::Feed { max_id })).unwrap();
    page.objects.iter().map(|o| o.id).collect()
}

fn album(engine: &Engine, session: &Session, username: &str) -> m::UserPage {
    let request = MomentsRpc::Album {
        username: username.into(),
        max_id: 0,
    };
    m::decode_user_page(&rpc(engine, session, request)).unwrap()
}

#[test]
fn own_posts_are_published_paged_and_deleted() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let first = published(&engine, &session, "client-1", "first");
    assert_eq!(first.id, FIRST_POST);
    assert_eq!(first.username, "sim_personal");
    let desc = String::from_utf8(first.object_desc.clone()).unwrap();
    assert!(desc.starts_with(&format!("<TimelineObject><id>{}</id><username>", first.id)));
    // A repeated client ID returns the post it published.
    let again = published(&engine, &session, "client-1", "changed");
    assert_eq!(
        (again.id, &again.object_desc),
        (first.id, &first.object_desc)
    );
    let posted: Vec<u64> = (2..=12)
        .map(|n| published(&engine, &session, &format!("client-{n}"), "more").id)
        .collect();
    // Newest first, a page at a time, older than `max_id`.
    let page = feed(&engine, &session, 0);
    assert_eq!(page.len(), 10);
    assert_eq!(page[0], *posted.last().unwrap());
    assert_eq!(
        feed(&engine, &session, page[9]),
        vec![first.id + 1, first.id]
    );
    let own = album(&engine, &session, "sim_personal");
    assert_eq!(own.objects.iter().map(|o| o.id).collect::<Vec<_>>(), page);
    assert_eq!(own.object_total_count, Some(12));
    assert!(album(&engine, &session, "sim_mei").objects.is_empty());
    let detail = m::decode_object_detail(
        &rpc(&engine, &session, MomentsRpc::Post { id: first.id }),
        first.id,
    )
    .unwrap()
    .unwrap();
    assert_eq!(detail.object_desc, first.object_desc);
    // Deleting it, or deleting it again, leaves it gone.
    for _ in 0..2 {
        m::decode_object_op(&rpc(
            &engine,
            &session,
            MomentsRpc::DeletePost { id: first.id },
        ))
        .unwrap();
    }
    let gone = rpc(&engine, &session, MomentsRpc::Post { id: first.id });
    assert!(m::decode_object_detail(&gone, first.id).unwrap().is_none());
    assert_eq!(feed(&engine, &session, page[9]), vec![first.id + 1]);
    // A deleted post's ID is never given again, not even the newest's.
    let newest = *posted.last().unwrap();
    m::decode_object_op(&rpc(
        &engine,
        &session,
        MomentsRpc::DeletePost { id: newest },
    ))
    .unwrap();
    let after = published(&engine, &session, "client-13", "after");
    assert_eq!(after.id, newest + 1);
    let requests = engine.requests.lock().unwrap();
    assert_eq!(requests.get("moments_publish"), Some(&14));
    assert_eq!(requests.get("moments_delete"), Some(&3));
}

#[test]
fn a_post_must_name_this_account_and_a_contacts_post_cannot_be_deleted() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let call = |request| {
        engine.request(Request::Moments {
            session: session.clone(),
            request,
        })
    };
    let error = call(MomentsRpc::Publish {
        client_id: "client".into(),
        create_time: 1,
        xml: xml("sim_mei", "not mine"),
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "invalid_moment_post");
    let theirs = publish(&engine, Some("sim_mei"), false);
    let error = call(MomentsRpc::DeletePost { id: theirs }).unwrap_err();
    assert_eq!(error.to_string(), "invalid_moment_delete");
    let stale = Session {
        account: "personal".into(),
        generation: session.generation + 1,
    };
    let error = engine
        .request(Request::Moments {
            session: stale,
            request: MomentsRpc::Feed { max_id: 0 },
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "auth_required");
}

#[test]
fn own_posts_are_pinned_and_listed_first_in_the_album_reply() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-pins-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let first = published(&engine, &session, "client-1", "first").id;
    let second = published(&engine, &session, "client-2", "second").id;
    let theirs = publish(&engine, Some("sim_mei"), false);
    let pin = |id: u64, pinned: bool| {
        m::decode_pin(&rpc(&engine, &session, MomentsRpc::Pin { id, pinned })).unwrap();
    };
    let pinned = || {
        let request = MomentsRpc::PinnedPosts {
            username: "sim_personal".into(),
        };
        let page = m::decode_pinned(&rpc(&engine, &session, request)).unwrap();
        assert_eq!((page.continue_id, page.next), (0, 0));
        assert!(page.objects.iter().all(|post| post.is_top == 1));
        page.objects.iter().map(|post| post.id).collect::<Vec<_>>()
    };
    assert!(pinned().is_empty());
    for id in [first, second, second] {
        pin(id, true);
    }
    assert_eq!(pinned(), [second, first]);
    let request = MomentsRpc::Album {
        username: "sim_personal".into(),
        max_id: 0,
    };
    let own = m::decode_user_page_pinned(&rpc(&engine, &session, request)).unwrap();
    assert_eq!((own.objects.len(), own.next), (2, 0));
    pin(second, false);
    assert_eq!(pinned(), [first]);
    let request = Request::Moments {
        session: session.clone(),
        request: MomentsRpc::Pin {
            id: theirs,
            pinned: true,
        },
    };
    let error = engine.request(request).unwrap_err();
    assert_eq!(error.to_string(), "invalid_moment_pin");
}

#[test]
fn rich_seeded_posts_and_synthetic_media_round_trip() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-rich-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    let photo_reply = engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some("sim_mei".into()),
            text: "Sunset over the headlands".into(),
            notify: false,
            location: Some(Box::new(MomentSeedLocation {
                name: Some("Marin Headlands".into()),
                city: Some("San Francisco".into()),
                address: None,
            })),
            media: vec![MomentSeedMedia {
                kind: "image".into(),
                art: "sunset".into(),
                width: Some(640),
                height: Some(400),
                duration_seconds: None,
            }],
            share: None,
            content_style: None,
        })
        .unwrap();
    let photo_id: u64 = photo_reply["id"].as_str().unwrap().parse().unwrap();

    let video_reply = engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some("sim_daniel".into()),
            text: "Last ferry".into(),
            notify: false,
            location: None,
            media: vec![MomentSeedMedia {
                kind: "video".into(),
                art: "harbor".into(),
                width: Some(640),
                height: Some(360),
                duration_seconds: Some(21),
            }],
            share: None,
            content_style: None,
        })
        .unwrap();
    let video_id: u64 = video_reply["id"].as_str().unwrap().parse().unwrap();

    let article_reply = engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some("sim_mei".into()),
            text: "Worth a read".into(),
            notify: false,
            location: None,
            media: Vec::new(),
            share: Some(Box::new(MomentSeedShare {
                kind: "article".into(),
                title: "Quiet Desktop Software".into(),
                source: Some("Design Weekly".into()),
                url: Some("https://mp.weixin.qq.com/s?__biz=sim&mid=1&idx=1&sn=quiet".into()),
                cover_art: Some("editorial".into()),
                ..Default::default()
            })),
            content_style: None,
        })
        .unwrap();
    let article_id: u64 = article_reply["id"].as_str().unwrap().parse().unwrap();

    let read_detail = |id: u64| {
        let raw = rpc(&engine, &session, MomentsRpc::Post { id });
        let obj = m::decode_object_detail(&raw, id).unwrap().unwrap();
        let xml = String::from_utf8(obj.object_desc).unwrap();
        wechat_profile::MomentPost::parse(&xml).unwrap()
    };
    let photo_post = read_detail(photo_id);
    assert_eq!(photo_post.content_type, 1);
    assert_eq!(photo_post.media.len(), 1);
    assert_eq!(
        photo_post.location.as_ref().unwrap().poi_name,
        "Marin Headlands"
    );
    let video_post = read_detail(video_id);
    assert_eq!(video_post.content_type, 15);
    assert!(video_post.media[0].is_video());
    assert_eq!(video_post.media[0].video_duration, 21.0);
    let article_post = read_detail(article_id);
    assert_eq!(article_post.content_type, 3);
    assert_eq!(article_post.title, "Quiet Desktop Software");

    let png_thumb_b64: String = serde_json::from_value(
        engine
            .request(Request::Moments {
                session: session.clone(),
                request: MomentsRpc::Media {
                    url: photo_post.media[0].thumbs[0].url.clone(),
                    thumb: true,
                    video: false,
                },
            })
            .unwrap(),
    )
    .unwrap();
    let png_bytes = STANDARD.decode(png_thumb_b64).unwrap();
    assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let mp4_b64: String = serde_json::from_value(
        engine
            .request(Request::Moments {
                session: session.clone(),
                request: MomentsRpc::Media {
                    url: video_post.media[0].url.as_ref().unwrap().url.clone(),
                    thumb: false,
                    video: true,
                },
            })
            .unwrap(),
    )
    .unwrap();
    assert!(!STANDARD.decode(mp4_b64).unwrap().is_empty());

    assert!(engine
        .request(Request::Moments {
            session,
            request: MomentsRpc::Media {
                url: "https://example.invalid/photo.png".into(),
                thumb: true,
                video: false,
            },
        })
        .is_err());
}

#[test]
fn threaded_comment_replies_and_album_notice_round_trip() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-reply-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let post_id = publish(&engine, Some("sim_mei"), false);

    let first = engine
        .control(Control::MomentAction {
            account: "personal".into(),
            post: post_id.to_string(),
            from: "sim_daniel".into(),
            kind: MomentActionKind::Comment,
            text: Some("Great light".into()),
            comment: None,
            reply_to: None,
            image_count: 1,
            sticker_count: 1,
            notify: false,
        })
        .unwrap();
    let first_id = first["commentId"].as_i64().unwrap() as i32;
    let reply_raw = rpc(
        &engine,
        &session,
        MomentsRpc::Comment {
            id: post_id,
            client_id: "sns_comment:reply-1".into(),
            text: Some("Thanks!".into()),
            reply_comment_id: Some(first_id),
            reply_username: Some("sim_daniel".into()),
        },
    );
    let updated = m::decode_comment(&reply_raw, post_id).unwrap().unwrap();
    assert_eq!(updated.comments.len(), 2);
    assert_eq!(updated.comments[0].image_count, 1);
    assert_eq!(updated.comments[0].emojis.len(), 1);
    assert_eq!(updated.comments[1].reply_comment_id, first_id);
    assert_eq!(updated.comments[1].reply_username, "sim_daniel");

    engine
        .control(Control::MomentAlbumNotice {
            account: "personal".into(),
            author: "sim_mei".into(),
            notice: Some("Only posts from the last 6 months are visible".into()),
        })
        .unwrap();
    let mei_album = album(&engine, &session, "sim_mei");
    assert_eq!(mei_album.code, 2003);
    assert_eq!(
        mei_album.notice(),
        Some("Only posts from the last 6 months are visible")
    );
}

#[test]
fn moment_notices_read_notifications_and_remote_controls_are_handled() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-read-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    let initial = engine.snapshot().unwrap();
    assert_eq!(initial["accounts"][0]["moments"]["lastReadCutoff"], 0);
    assert_eq!(initial["accounts"][0]["moments"]["readNotifications"], 0);

    let reply = engine
        .request(Request::MomentNoticesRead {
            session: session.clone(),
            notification: wechat_protocol::MomentNoticesReadNotification {
                max_create_time: 1_700_000_050,
                client_message_id: "moment-notices-read:1700000050:1".into(),
            },
        })
        .unwrap();
    assert_eq!(reply["accepted"], true);

    // A lower cutoff keeps the higher monotonic watermark while counting the call.
    engine
        .request(Request::MomentNoticesRead {
            session: session.clone(),
            notification: wechat_protocol::MomentNoticesReadNotification {
                max_create_time: 1_700_000_010,
                client_message_id: "moment-notices-read:1700000010:2".into(),
            },
        })
        .unwrap();
    let after = engine.snapshot().unwrap();
    assert_eq!(
        after["accounts"][0]["moments"]["lastReadCutoff"],
        1_700_000_050
    );
    assert_eq!(after["accounts"][0]["moments"]["readNotifications"], 2);
    assert_eq!(after["requests"]["moment_notices_read"], 2);

    // Invalid payloads and stale sessions are rejected.
    let zero_cutoff = engine
        .request(Request::MomentNoticesRead {
            session: session.clone(),
            notification: wechat_protocol::MomentNoticesReadNotification {
                max_create_time: 0,
                client_message_id: "moment-notices-read:0:1".into(),
            },
        })
        .unwrap_err();
    assert_eq!(
        zero_cutoff.to_string(),
        "invalid_moment_notices_read_notification"
    );
    let control_char = engine
        .request(Request::MomentNoticesRead {
            session: session.clone(),
            notification: wechat_protocol::MomentNoticesReadNotification {
                max_create_time: 1_700_000_050,
                client_message_id: "bad\nid".into(),
            },
        })
        .unwrap_err();
    assert_eq!(
        control_char.to_string(),
        "invalid_moment_notices_read_notification"
    );
    let stale = Session {
        account: "personal".into(),
        generation: session.generation + 1,
    };
    let stale_err = engine
        .request(Request::MomentNoticesRead {
            session: stale,
            notification: wechat_protocol::MomentNoticesReadNotification {
                max_create_time: 1_700_000_050,
                client_message_id: "stale".into(),
            },
        })
        .unwrap_err();
    assert_eq!(stale_err.to_string(), "auth_required");

    // Remote device read controls queue AddMsg type 51 opcode 7 packets.
    engine
        .control(Control::MomentNoticesRead {
            account: "personal".into(),
            up_to: Some(1_700_000_050),
            notify: true,
        })
        .unwrap();
    engine
        .control(Control::MomentNoticesRead {
            account: "personal".into(),
            up_to: None,
            notify: true,
        })
        .unwrap();
    let batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session: session.clone(),
                cursor: vec![],
            })
            .unwrap(),
    )
    .unwrap();
    let parsed: Vec<_> = batch
        .commands
        .iter()
        .filter(|cmd| cmd.id == 5)
        .map(|cmd| wechat_protocol::wire::decode_add_message(&cmd.payload, "sim_personal").unwrap())
        .filter_map(|msg| {
            wechat_protocol::read_control::parse_remote_moment_notices_read(&msg, "sim_personal")
        })
        .collect();
    assert_eq!(
        parsed,
        vec![
            wechat_protocol::read_control::RemoteMomentNoticesRead {
                up_to: Some(1_700_000_050),
            },
            wechat_protocol::read_control::RemoteMomentNoticesRead { up_to: None },
        ]
    );
}

fn seed_profile_notices(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    timestamps: &[u32],
) {
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "sim-moment-notices-seed".into(),
    };
    let writes: Vec<_> = timestamps
        .iter()
        .enumerate()
        .map(|(idx, &create_time)| {
            let mut staged = wechat_profile::stage_moment_notice(
                &wechat_profile::MomentActionGroupInput {
                    id: 9_000_000_000_000_000_001 + idx as u64,
                    client_id: format!("sim-notice-{create_time}-{idx}"),
                    current: wechat_profile::MomentActionInput {
                        from_username: "sim_mei".into(),
                        to_username: "sim_personal".into(),
                        from_nickname: "Mei".into(),
                        to_nickname: "Personal".into(),
                        kind: wechat_profile::MOMENT_ACTION_LIKE,
                        create_time,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                "sim_personal",
            );
            staged.create_time = create_time;
            wechat_profile::MomentSyncWrite::Notice(staged)
        })
        .collect();
    wechat_profile::apply_moments_sync(location, keys, &writes, &options).unwrap();
}

struct E2eHub {
    hub: crate::test_hub::TestHub,
    location: wechat_profile::ProfileLocation,
    keys: wechat_profile::KeyFile,
}

impl std::ops::Deref for E2eHub {
    type Target = crate::test_hub::TestHub;
    fn deref(&self) -> &Self::Target {
        &self.hub
    }
}

async fn setup_e2e_hub() -> E2eHub {
    let hub = crate::test_hub::TestHub::start("simulator-moments-read-e2e-", "personal").await;
    let (location, keys) = hub.profile_location_and_keys("personal");
    E2eHub {
        hub,
        location,
        keys,
    }
}

impl E2eHub {
    async fn sync(&self) {
        let op: Value = self
            .client
            .post(format!("{}/sync", self.base))
            .bearer_auth(self.token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let Some(id) = op["id"].as_str() else {
            return;
        };
        let started = std::time::Instant::now();
        let deadline = started + crate::test_hub::SETTLE_TIMEOUT;
        loop {
            let status: wechat_store::Operation = self
                .client
                .get(format!("{}/account-operations/{id}", self.base))
                .bearer_auth(self.token)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if status.state == "succeeded" {
                return;
            }
            assert_ne!(status.state, "failed", "sync failed: {status:?}");
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                panic!(
                    "sync operation {id} did not settle within {:?}; last status: {status:?}",
                    started.elapsed()
                );
            }
            tokio::time::sleep(remaining.min(std::time::Duration::from_millis(50))).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mark_moment_notices_read_syncs_through_http_api_and_simulator() {
    let hub = setup_e2e_hub().await;

    // Local mark-read: clears sns.db, emits moment_notice.read, and delivers opcode 7 to simulator.
    seed_profile_notices(&hub.location, &hub.keys, &[1_700_000_010, 1_700_000_050]);
    let resp = hub
        .client
        .post(format!("{}/moment-notices/read", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["updated"], 2);
    assert_eq!(body["upTo"], 1_700_000_050);
    assert_eq!(body["remoteSync"], "accepted");
    assert_eq!(body["serviceCode"], 0);

    let snap = hub.engine.snapshot().unwrap();
    assert_eq!(
        snap["accounts"][0]["moments"]["lastReadCutoff"],
        1_700_000_050
    );
    assert_eq!(snap["accounts"][0]["moments"]["readNotifications"], 1);

    let unread: Value = hub
        .client
        .get(format!("{}/moment-notices?unread=true", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unread["items"].as_array().unwrap().len(), 0);

    // Remote mark-read with a partial cutoff followed by clear-all via NewSync.
    seed_profile_notices(&hub.location, &hub.keys, &[1_700_000_100, 1_700_000_200]);
    hub.engine
        .control(Control::MomentNoticesRead {
            account: "personal".into(),
            up_to: Some(1_700_000_100),
            notify: false,
        })
        .unwrap();
    hub.sync().await;

    let unread_after_partial: Value = hub
        .client
        .get(format!("{}/moment-notices?unread=true", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unread_after_partial["items"].as_array().unwrap().len(), 1);
    assert_eq!(unread_after_partial["items"][0]["at"], 1_700_000_200);

    hub.engine
        .control(Control::MomentNoticesRead {
            account: "personal".into(),
            up_to: None,
            notify: false,
        })
        .unwrap();
    hub.sync().await;

    let unread_after_clear: Value = hub
        .client
        .get(format!("{}/moment-notices?unread=true", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unread_after_clear["items"].as_array().unwrap().len(), 0);

    let events: Value = hub
        .client
        .get(format!("{}/events", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let read_events: Vec<&Value> = events["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moment_notice.read")
        .collect();
    assert_eq!(read_events.len(), 3);
    assert_eq!(read_events[0]["data"]["origin"], "local");
    assert_eq!(read_events[0]["data"]["upTo"], 1_700_000_050);
    assert_eq!(read_events[0]["data"]["updated"], 2);
    assert_eq!(read_events[1]["data"]["origin"], "remote");
    assert_eq!(read_events[1]["data"]["upTo"], 1_700_000_100);
    assert_eq!(read_events[1]["data"]["updated"], 1);
    assert_eq!(read_events[2]["data"]["origin"], "remote");
    assert!(read_events[2]["data"]["upTo"].is_null());
    assert_eq!(read_events[2]["data"]["updated"], 1);
    hub.core.shutdown();
}

#[test]
fn opening_legacy_workspace_upgrades_moments_tables_in_place() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-upgrade-").unwrap();
    let db_path = scratch.path().join("upstream.sqlite");
    // Seed a database with the exact pre-PR `main` Moments schema (missing seed_xml and the 4 reaction columns).
    {
        wechat_platform::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .open(&db_path)
            .unwrap();
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute_batch(
            "CREATE TABLE moment_posts(account TEXT NOT NULL, id INTEGER NOT NULL,
                author TEXT NOT NULL, created INTEGER NOT NULL, text TEXT NOT NULL,
                comments INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account,id));
            CREATE TABLE moment_reactions(account TEXT NOT NULL, post INTEGER NOT NULL,
                kind INTEGER NOT NULL, comment INTEGER NOT NULL, username TEXT NOT NULL,
                text TEXT NOT NULL, created INTEGER NOT NULL, client_id TEXT NOT NULL,
                PRIMARY KEY(account,post,kind,comment,username));",
        )
        .unwrap();
        db.execute(
            "INSERT INTO moment_posts(account, id, author, created, text, comments)
             VALUES('personal', ?1, 'sim_mei', 1699999900, 'Legacy post', 1)",
            params![FIRST_POST as i64],
        )
        .unwrap();
        db.execute(
            "INSERT INTO moment_reactions(account, post, kind, comment, username, text, created, client_id)
             VALUES('personal', ?1, 2, 1, 'sim_daniel', 'Legacy comment', 1699999901, 'legacy-c1')",
            params![FIRST_POST as i64],
        )
        .unwrap();
    }

    let engine = Engine::open(&db_path).unwrap();
    let session = login(&engine, "personal");

    // Existing legacy post and comment decode cleanly.
    let detail = m::decode_object_detail(
        &rpc(&engine, &session, MomentsRpc::Post { id: FIRST_POST }),
        FIRST_POST,
    )
    .unwrap()
    .expect("legacy post readable after upgrade");
    assert!(String::from_utf8_lossy(&detail.object_desc).contains("Legacy post"));
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].content, "Legacy comment");

    // New posts and replies write cleanly into the upgraded columns.
    let new_post = publish(&engine, Some("sim_mei"), false);
    let reply_raw = rpc(
        &engine,
        &session,
        MomentsRpc::Comment {
            id: FIRST_POST,
            client_id: "upgrade-reply".into(),
            text: Some("Reply after upgrade".into()),
            reply_comment_id: Some(1),
            reply_username: Some("sim_daniel".into()),
        },
    );
    let updated = m::decode_comment(&reply_raw, FIRST_POST).unwrap().unwrap();
    assert_eq!(updated.comments.len(), 2);
    assert_eq!(updated.comments[1].reply_comment_id, 1);
    assert_eq!(updated.comments[1].reply_username, "sim_daniel");
    assert!(new_post > FIRST_POST);
}

fn seed_share_post(engine: &Engine, author: &str, text: &str, share: MomentSeedShare) -> String {
    engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some(author.into()),
            text: text.into(),
            notify: false,
            location: None,
            media: Vec::new(),
            share: Some(Box::new(share)),
            content_style: None,
        })
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulator_channels_video_and_live_posts_round_trip_through_hub() {
    let hub = setup_e2e_hub().await;

    let playable_id = seed_share_post(
        &hub.engine,
        "sim_daniel",
        "Fog lifting over the headlands.",
        MomentSeedShare {
            kind: "channels".into(),
            title: "Fog rolling across the Marin headlands".into(),
            source: Some("Coastal Trails".into()),
            cover_art: Some("autumn".into()),
            width: Some(1080),
            height: Some(1920),
            duration_seconds: Some(96),
            playable: Some(true),
            ..Default::default()
        },
    );
    let cover_only_id = seed_share_post(
        &hub.engine,
        "sim_mei",
        "Trail photo set.",
        MomentSeedShare {
            kind: "channels".into(),
            title: "Autumn ridge gallery".into(),
            source: Some("Coastal Trails".into()),
            cover_art: Some("forest".into()),
            playable: Some(false),
            ..Default::default()
        },
    );
    let live_id = seed_share_post(
        &hub.engine,
        "sim_daniel",
        "Tuning in tonight.",
        MomentSeedShare {
            kind: "channels_live".into(),
            title: "Late-night studio session".into(),
            source: Some("Studio Acoustic".into()),
            item_id: Some("9001".into()),
            live_status: Some("live".into()),
            ..Default::default()
        },
    );

    let page: Value = hub
        .client
        .get(format!("{}/moments?refresh=true", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = page["items"].as_array().unwrap();
    let find = |id: &str| items.iter().find(|item| item["id"] == id).unwrap();

    let playable = find(&playable_id);
    assert_eq!(playable["kind"], "channels");
    assert_eq!(playable["media"][0]["kind"], "video");
    assert_eq!(playable["media"][0]["full"], true);
    assert_eq!(playable["media"][0]["durationSeconds"], 96.0);
    assert_eq!(playable["media"][0]["width"], 1080);
    assert_eq!(playable["media"][0]["height"], 1920);

    let cover_only = find(&cover_only_id);
    assert_eq!(cover_only["kind"], "channels");
    assert_eq!(cover_only["media"][0]["kind"], "image");
    assert_eq!(cover_only["media"][0]["full"], false);

    let live = find(&live_id);
    assert_eq!(live["kind"], "channels_live");
    assert_eq!(live["share"]["liveStatus"], "live");
    assert_eq!(live["share"]["source"], "Studio Acoustic");

    // Thumb serves synthetic JPEG cover.
    let thumb_resp = hub
        .client
        .get(format!(
            "{}/moments/{playable_id}/media/0/content?variant=thumb",
            hub.base
        ))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(thumb_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(thumb_resp.headers()["content-type"], "image/jpeg");
    let thumb_bytes = thumb_resp.bytes().await.unwrap();
    assert!(thumb_bytes.starts_with(&[0xff, 0xd8, 0xff]));

    // Full serves synthetic MP4 for playable Channels post.
    let video_resp = hub
        .client
        .get(format!(
            "{}/moments/{playable_id}/media/0/content",
            hub.base
        ))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(video_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(video_resp.headers()["content-type"], "video/mp4");
    let video_bytes = video_resp.bytes().await.unwrap();
    assert!(!video_bytes.is_empty());

    // Cover-only Channels post refuses full content.
    let refused_resp = hub
        .client
        .get(format!(
            "{}/moments/{cover_only_id}/media/0/content",
            hub.base
        ))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap();
    assert_eq!(refused_resp.status(), reqwest::StatusCode::NOT_FOUND);
    let refused_body: Value = refused_resp.json().await.unwrap();
    assert_eq!(
        refused_body["error"]["code"],
        "moment_media_full_not_offered"
    );

    // No unknown files written into official `cache/Sns/`.
    assert!(!hub.location.root().join("cache").exists());
    hub.core.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_feed_status_and_remote_timeline_read_sync_through_http_and_simulator() {
    let hub = setup_e2e_hub().await;
    // Seed SnsTopItem_1 via profile sync write (mirroring a received CmdId 45).
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "sim-moment-feed-seed".into(),
    };
    wechat_profile::apply_moments_sync(
        &hub.location,
        &hub.keys,
        &[wechat_profile::MomentSyncWrite::TopItem {
            tid: 9_000_000_000_000_000_101,
            username: "sim_mei".into(),
            create_time: 1_700_000_500,
        }],
        &options,
    )
    .unwrap();

    // GET /moments/status reports unread feed indicator.
    let status: Value = hub
        .client
        .get(format!("{}/moments/status", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["feed"]["hasUnread"], true);
    assert_eq!(status["feed"]["latestMomentId"], "9000000000000000101");
    assert_eq!(status["feed"]["author"], "sim_mei");

    // Delayed older remote MomentsTimelineStatus (opcode 9) must NOT clear newer post.
    hub.engine
        .control(Control::MomentFeedRead {
            account: "personal".into(),
            up_to: Some(1_700_000_400),
            notify: false,
        })
        .unwrap();
    hub.sync().await;
    let status_after_older: Value = hub
        .client
        .get(format!("{}/moments/status", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_after_older["feed"]["hasUnread"], true);
    assert_eq!(status_after_older["feed"]["lastReadAt"], 1_700_000_400);

    // Remote MomentsTimelineStatus covering the post clears SnsTopItem_1 and emits moment_feed.read.
    hub.engine
        .control(Control::MomentFeedRead {
            account: "personal".into(),
            up_to: Some(1_700_000_500),
            notify: false,
        })
        .unwrap();
    hub.sync().await;
    let status_after_clear: Value = hub
        .client
        .get(format!("{}/moments/status", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_after_clear["feed"]["hasUnread"], false);
    assert_eq!(status_after_clear["feed"]["lastReadAt"], 1_700_000_500);

    let events: Value = hub
        .client
        .get(format!("{}/events", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let feed_read_events: Vec<&Value> = events["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moment_feed.read")
        .collect();
    assert_eq!(feed_read_events.len(), 2);
    assert_eq!(feed_read_events[0]["data"]["origin"], "remote");
    assert_eq!(feed_read_events[0]["data"]["upTo"], 1_700_000_400);
    assert_eq!(feed_read_events[0]["data"]["cleared"], false);
    assert_eq!(feed_read_events[1]["data"]["origin"], "remote");
    assert_eq!(feed_read_events[1]["data"]["upTo"], 1_700_000_500);
    assert_eq!(feed_read_events[1]["data"]["cleared"], true);
    hub.core.shutdown();
}

impl E2eHub {
    async fn events_items(&self) -> Vec<Value> {
        let body: Value = self
            .client
            .get(format!("{}/events", self.base))
            .bearer_auth(self.token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        body["items"].as_array().unwrap().clone()
    }

    async fn moments_status_json(&self) -> Value {
        self.client
            .get(format!("{}/moments/status", self.base))
            .bearer_auth(self.token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn settle_operation(&self, id: &str) -> wechat_store::Operation {
        let deadline = std::time::Instant::now() + crate::test_hub::SETTLE_TIMEOUT;
        loop {
            let status: wechat_store::Operation = self
                .client
                .get(format!("{}/account-operations/{id}", self.base))
                .bearer_auth(self.token)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if status.state == "succeeded" {
                return status;
            }
            assert_ne!(status.state, "failed", "operation {id} failed: {status:?}");
            assert!(
                std::time::Instant::now() < deadline,
                "operation {id} timed out"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moment_published_emits_for_local_and_remote_self_posts_while_feed_stays_friend_only() {
    let hub = setup_e2e_hub().await;

    // 1. Local publish through HTTP POST /moments.
    let posted_op: Value = hub
        .client
        .post(format!("{}/moments", hub.base))
        .bearer_auth(hub.token)
        .header("Idempotency-Key", "sim-local-publish-1")
        .json(&json!({
            "content": { "kind": "text", "text": "Published locally" },
            "visibility": { "kind": "everyone" }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let op_id = posted_op["id"].as_str().unwrap().to_owned();
    let settled = hub.settle_operation(&op_id).await;
    let local_moment_id = settled.result["momentId"].as_str().unwrap().to_owned();

    let items = hub.events_items().await;
    let published: Vec<&Value> = items
        .iter()
        .filter(|e| e["kind"] == "moment.published")
        .collect();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0]["data"]["momentId"], local_moment_id);
    assert_eq!(published[0]["data"]["author"], "sim_personal");
    assert_eq!(published[0]["data"]["origin"], "local");
    assert_eq!(published[0]["data"]["operationId"], op_id);
    assert!(items.iter().all(|e| e["kind"] != "moment_feed.updated"));
    assert!(hub.moments_status_json().await["feed"].is_null());

    // 2. Remote self-post, cover update (contentStyle 7), and friend post via CmdId 45.
    let seed = |author: Option<&str>, text: &str, style: Option<u32>, notify: bool| {
        hub.engine
            .control(Control::MomentPost {
                account: "personal".into(),
                author: author.map(str::to_owned),
                text: text.into(),
                notify,
                location: None,
                media: Vec::new(),
                share: None,
                content_style: style,
            })
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let remote_self_id = seed(None, "Published on phone", None, false);
    let _cover_id = seed(None, "", Some(7), false);
    let friend_id = seed(Some("sim_mei"), "Friend post", None, true);

    let deadline = std::time::Instant::now() + crate::test_hub::SETTLE_TIMEOUT;
    let items = loop {
        let items = hub.events_items().await;
        if items.iter().any(|e| e["kind"] == "moment_feed.updated")
            && !hub.store.has_pending_moments_sync("personal").unwrap()
        {
            // Re-read after observing the staged reply finished so events
            // emitted after `moment_feed.updated` in the same reply are included.
            break hub.events_items().await;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "moments sync timed out"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };

    let published: Vec<&Value> = items
        .iter()
        .filter(|e| e["kind"] == "moment.published")
        .collect();
    assert_eq!(published.len(), 2);
    assert_eq!(published[1]["data"]["momentId"], remote_self_id);
    assert_eq!(published[1]["data"]["author"], "sim_personal");
    assert_eq!(published[1]["data"]["origin"], "remote");
    assert!(!published[1]["data"]
        .as_object()
        .unwrap()
        .contains_key("operationId"));

    let feed_updated: Vec<&Value> = items
        .iter()
        .filter(|e| e["kind"] == "moment_feed.updated")
        .collect();
    assert_eq!(feed_updated.len(), 1);
    assert_eq!(feed_updated[0]["data"]["latestMomentId"], friend_id);
    assert_eq!(feed_updated[0]["data"]["author"], "sim_mei");

    let status_after = hub.moments_status_json().await;
    assert_eq!(status_after["feed"]["hasUnread"], true);
    assert_eq!(status_after["feed"]["latestMomentId"], friend_id);
    assert_eq!(status_after["feed"]["author"], "sim_mei");
    hub.core.shutdown();
}
