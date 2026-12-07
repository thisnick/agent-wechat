use super::*;
use wechat_profile::MomentObject;
use wechat_store::Store;

const BIG: u64 = 1 << 63;

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    // An accepted login, as the media storage tests set one up.
    let mut state = crate::runtime::tests::state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
    state.cookie = vec![1; 15];
    state.auto_auth_key = wechat_protocol::protobuf::message(&[
        wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(b"synthetic-a")),
        wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    core.test_managed_profile("one", &state).unwrap();
    (temporary, core)
}

/// Store a first feed page of `tids` (newest first after sorting).
fn store_page(core: &Core, tids: &[u64]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    let rows: Vec<_> = tids
        .iter()
        .map(|tid| {
            let xml = format!(
                "<TimelineObject><username>wxid_friend</username><contentDesc>post {tid}</contentDesc>\
                 <ContentObject><type>2</type></ContentObject></TimelineObject>"
            );
            wechat_profile::stage_moment(
                &MomentObject {
                    id: *tid,
                    nickname: "Friend".into(),
                    create_time: 1_790_000_000,
                    object_desc: xml.into_bytes(),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
        })
        .collect();
    wechat_profile::apply_moments_page(&location, &keys, &MomentTimeline::Feed, 0, &rows, &options)
        .unwrap();
}

#[test]
fn page_requests_are_checked_before_any_read() {
    for (author, before, limit) in [
        (Some("bad id"), None, None),
        (None, Some("abc"), None),
        (None, Some("0"), None),
        (None, Some("18446744073709551616"), None),
        (None, None, Some(0)),
        (None, None, Some(101)),
    ] {
        let error = MomentQuery::new(author, before, limit).err().unwrap();
        assert!(
            codes::INVALID_MOMENTS_REQUEST.is(&error),
            "{author:?} {before:?} {limit:?}"
        );
    }
    assert!(MomentQuery::new(Some("wxid_friend"), Some("18446744073709551615"), Some(100)).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuous_stored_rows_are_served_without_the_server() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(5), t(4), t(3), t(2), t(1)]);
    let before = t(5).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(2)).unwrap(),
        )
        .await
        .unwrap();
    let ids: Vec<_> = page.items.iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, [t(4).to_string(), t(3).to_string()]);
    assert_eq!(page.next, Some(t(3).to_string()));
    assert_eq!(page.items[0].text, format!("post {}", t(4)));
    assert_eq!(page.items[0].author_name.as_deref(), Some("Friend"));
    // The last stored row marks a gap: the page stops there and points at it.
    let before = t(3).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next, Some(t(1).to_string()));
    // A stored post is read without the server.
    let post = core.moment("one", &t(2).to_string(), false).await.unwrap();
    assert_eq!(post.kind, crate::MomentKind::Text);
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&core
        .moment("one", "x", false)
        .await
        .err()
        .unwrap()));
    // A stored post without that media item has nothing to serve.
    let error = core
        .moment_media("one", &t(2).to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_MEDIA_UNAVAILABLE.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remembered_end_settles_the_last_page_until_it_is_forgotten() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(3), t(2), t(1)]);
    // As if a request below t1 had returned nothing.
    core.remember_moments("one", |m| {
        m.ends.insert(String::new(), t(1));
    });
    let before = t(3).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next, None);
    let before = t(1).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
    // Signing out (or binding the profile again) forgets it.
    core.clear_ephemeral_account_caches("one");
    assert!(core.moments_memory("one").ends.is_empty());
    let before = t(3).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.next, Some(t(1).to_string()));
}
