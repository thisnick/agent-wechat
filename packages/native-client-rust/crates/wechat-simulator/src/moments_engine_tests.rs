use super::*;

fn xml(author: &str, text: &str) -> String {
    format!(
        "{UNASSIGNED}<username>{author}</username><createTime>1796700000</createTime>\
         <contentDesc>{text}</contentDesc></TimelineObject>"
    )
}

fn call(engine: &Engine, session: &Session, request: MomentsRpc) -> Result<Value> {
    engine.request(Request::Moments {
        session: session.clone(),
        request,
    })
}

fn post(engine: &Engine, session: &Session, client_id: &str, text: &str) -> SimMoment {
    let request = MomentsRpc::Post {
        client_id: client_id.into(),
        create_time: 1_796_700_000,
        xml: xml("sim_personal", text),
    };
    serde_json::from_value(call(engine, session, request).unwrap()).unwrap()
}

fn ids(value: Value) -> Vec<u64> {
    let page: Vec<SimMoment> = serde_json::from_value(value).unwrap();
    page.into_iter().map(|m| m.id).collect()
}

#[test]
fn own_posts_are_numbered_paged_and_deleted() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = super::super::tests::login(&engine, "personal");
    let first = post(&engine, &session, "client-1", "first");
    assert_eq!(first.id, FIRST_ID + 1);
    assert!(first.id > i64::MAX as u64);
    assert_eq!(first.username, "sim_personal");
    assert!(first
        .xml
        .starts_with(&format!("<TimelineObject><id>{}</id><username>", first.id)));
    // A repeated client ID returns the post it published.
    let again = post(&engine, &session, "client-1", "changed");
    assert_eq!(
        (again.id, again.xml.as_str()),
        (first.id, first.xml.as_str())
    );
    let posted: Vec<u64> = (2..=12)
        .map(|n| post(&engine, &session, &format!("client-{n}"), "more").id)
        .collect();
    let newest = *posted.last().unwrap();
    // Newest first, a page at a time, older than `max_id`.
    let feed = ids(call(&engine, &session, MomentsRpc::Feed { max_id: 0 }).unwrap());
    assert_eq!(feed.len(), 10);
    assert_eq!(feed[0], newest);
    let older = ids(call(&engine, &session, MomentsRpc::Feed { max_id: feed[9] }).unwrap());
    assert_eq!(older, vec![first.id + 1, first.id]);
    let album = MomentsRpc::Album {
        username: "sim_personal".into(),
        max_id: 0,
    };
    assert_eq!(ids(call(&engine, &session, album).unwrap()), feed);
    let other = MomentsRpc::Album {
        username: "sim_mei".into(),
        max_id: 0,
    };
    assert!(ids(call(&engine, &session, other).unwrap()).is_empty());
    let detail = call(&engine, &session, MomentsRpc::Detail { id: first.id }).unwrap();
    let detail: SimMoment = serde_json::from_value(detail).unwrap();
    assert_eq!(detail.xml, first.xml);
    // Deleting it, or deleting it again, leaves it gone.
    for _ in 0..2 {
        let deleted = call(&engine, &session, MomentsRpc::Delete { id: first.id }).unwrap();
        assert_eq!(deleted, Value::Null);
    }
    let detail = call(&engine, &session, MomentsRpc::Detail { id: first.id }).unwrap();
    assert_eq!(detail, Value::Null);
    let older = ids(call(&engine, &session, MomentsRpc::Feed { max_id: feed[9] }).unwrap());
    assert_eq!(older, vec![first.id + 1]);
    assert_eq!(engine.requests.lock().unwrap().get("moments"), Some(&22));
}

#[test]
fn a_post_must_name_this_account_and_a_live_session() {
    let scratch = wechat_platform::private_tempdir("simulator-moments-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = super::super::tests::login(&engine, "personal");
    let request = MomentsRpc::Post {
        client_id: "client".into(),
        create_time: 1,
        xml: xml("sim_mei", "not mine"),
    };
    let error = call(&engine, &session, request).unwrap_err();
    assert_eq!(error.to_string(), "invalid_moment_post");
    let stale = Session {
        account: "personal".into(),
        generation: session.generation + 1,
    };
    let error = call(&engine, &stale, MomentsRpc::Feed { max_id: 0 }).unwrap_err();
    assert_eq!(error.to_string(), "auth_required");
}
