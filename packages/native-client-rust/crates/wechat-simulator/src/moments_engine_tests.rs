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
