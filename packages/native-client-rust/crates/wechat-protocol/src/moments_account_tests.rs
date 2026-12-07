#![allow(clippy::too_many_lines)]

use super::tests::*;
use super::*;
use crate::{moments::TimelineCursor, protobuf as p};

fn first_cursor() -> TimelineCursor {
    TimelineCursor {
        md5: "synthetic-cache".into(),
        session: vec![0xff, 0, 0x80],
        secondary_session: vec![8, 1],
        ..Default::default()
    }
}

fn sns_key(pairs: &[(u64, u64)]) -> Vec<u8> {
    let mut fields = vec![p::uint(1, pairs.len() as u64)];
    fields.extend(pairs.iter().map(|&(key, value)| {
        p::bytes(
            2,
            &p::message(&[p::uint(1, key), p::uint(2, value)]).unwrap(),
        )
    }));
    p::message(&fields).unwrap()
}

fn sns_sync_reply(commands: &[(i32, Vec<u8>)], key: &[u8]) -> Vec<u8> {
    let mut list = vec![p::uint(1, commands.len() as u64)];
    list.extend(commands.iter().map(|(id, payload)| {
        p::bytes(
            2,
            &p::message(&[
                p::int32(1, *id),
                p::bytes(2, &p::buffer(payload)),
                p::uint(99, 8),
            ])
            .unwrap(),
        )
    }));
    p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, &p::message(&list).unwrap()),
        p::uint(3, u32::MAX.into()),
        p::bytes(4, &p::buffer(key)),
        p::bytes(99, b"retained extension"),
    ])
    .unwrap()
}

#[test]
fn moments_sync_builder_distinguishes_bootstrap_sentinel_and_owned_cursor() {
    let state = client().export_account_state().unwrap();
    for (key, expected) in [(vec![], vec![]), (sns_key(&[(7, 11)]), sns_key(&[(7, 11)]))] {
        let fields =
            p::decode(&crate::moments::moments_sync_request(&state, &key).unwrap()).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 0x100);
        assert_eq!(p::unbuffer(p::data(&fields, 3).unwrap()).unwrap(), expected);
        assert_eq!(
            p::data(&fields, 1).unwrap(),
            crate::wire::base_request(&state.device, state.uin, 0).unwrap()
        );
    }
    assert!(crate::moments::moments_sync_request(&state, &vec![0; 65537]).is_err());
}

#[test]
fn moments_sync_key_merge_keeps_untouched_pairs_unsigned_max_and_order() {
    use crate::moments::merge_moments_sync_key as merge;
    let old = sns_key(&[(9, u32::MAX.into()), (1, 8)]);
    let delta = sns_key(&[(9, 2), (4, 12), (1, 10)]);
    assert_eq!(
        merge(&old, &delta).unwrap(),
        sns_key(&[(1, 10), (4, 12), (9, u32::MAX.into())])
    );
    assert_eq!(merge(&old, &[]).unwrap(), old);
    assert_eq!(merge(&[], &delta).unwrap(), delta);
    assert!(merge(&[], &[]).unwrap().is_empty());
}

#[test]
fn moments_sync_key_merge_refuses_ambiguous_unsupported_or_overflowed_keys() {
    use crate::moments::merge_moments_sync_key as merge;
    for bad in [
        vec![0],
        sns_key(&[(1, 2), (1, 3)]),
        sns_key(&[(u32::MAX as u64 + 1, 2)]),
        sns_key(&[(1, u32::MAX as u64 + 1)]),
        [sns_key(&[(1, 2)]), p::uint(1, 1)].concat(),
        [sns_key(&[(1, 2)]), p::uint(99, 1)].concat(),
        p::message(&[
            p::uint(1, 2),
            p::bytes(2, &p::message(&[p::uint(1, 1), p::uint(2, 2)]).unwrap()),
        ])
        .unwrap(),
    ] {
        assert!(merge(&sns_key(&[(1, 4)]), &bad).is_err());
        assert!(merge(&bad, &sns_key(&[(1, 4)])).is_err());
    }
}

#[test]
fn moments_user_page_request_encodes_first_and_next_pages() {
    let state = client().export_account_state().unwrap();
    let first_req = crate::moments::user_page_request(
        &state,
        "friend_a",
        &crate::moments::UserPageCursor::default(),
    )
    .unwrap();
    let decoded_req = p::decode(&first_req).unwrap();
    assert_eq!(p::data(&decoded_req, 3).unwrap(), b"friend_a");
    assert_eq!(p::scalar(&decoded_req, 4).unwrap(), 0);
    assert_eq!(p::scalar(&decoded_req, 9).unwrap(), 0);

    let more_req = crate::moments::user_page_request(
        &state,
        "friend_a",
        &crate::moments::UserPageCursor {
            md5: "abc".into(),
            max_id: 900,
        },
    )
    .unwrap();
    let decoded_more = p::decode(&more_req).unwrap();
    assert_eq!(p::data(&decoded_more, 2).unwrap(), b"");
    assert_eq!(p::scalar(&decoded_more, 4).unwrap(), 900);
    assert_eq!(p::scalar(&decoded_more, 9).unwrap(), 0);
}

#[test]
fn moments_sync_receipt_preserves_unknown_duplicate_commands_and_action_references() {
    let reference = p::message(&[p::bytes(1, b"reference"), p::uint(5, 2)]).unwrap();
    for kind in [1, 2, 99] {
        let action = p::message(&[
            p::bytes(1, b"fixture_actor"),
            p::bytes(2, b"fixture_target"),
            p::bytes(3, b"ActorNick"),
            p::bytes(4, b"TargetNick"),
            p::uint(5, kind),
            p::uint(7, u32::MAX.into()),
            p::bytes(8, b"comment"),
            p::int32(9, 11),
            p::int32(10, 22),
            p::uint(23, 9),
        ])
        .unwrap();
        let group = p::message(&[
            p::uint(1, u64::MAX),
            p::bytes(3, &action),
            p::bytes(4, &reference),
            p::uint(99, 12),
        ])
        .unwrap();
        let raw = sns_sync_reply(
            &[
                (46, group.clone()),
                (-7, vec![0xff]),
                (46, group.clone()),
                (45, vec![0xff]),
            ],
            &sns_key(&[(2, 3)]),
        );
        let batch = crate::moments::decode_moments_sync(&raw, &[]).unwrap();
        assert_eq!(batch.raw, raw);
        assert_eq!(
            batch.commands.iter().map(|c| c.id).collect::<Vec<_>>(),
            [46, -7, 46, 45]
        );
        assert_eq!(batch.continuation_flags, Some(u32::MAX));
        let event = batch.commands[0].action_group().unwrap().unwrap();
        assert_eq!(event.object_id, u64::MAX.to_string());
        assert_eq!(event.action.kind, kind as u32);
        assert_eq!(event.action.from_username, "fixture_actor");
        assert_eq!(event.action.to_username, "fixture_target");
        assert_eq!(event.action.from_nickname, "ActorNick");
        assert_eq!(event.action.to_nickname, "TargetNick");
        assert_eq!(event.action.content, "comment");
        assert_eq!(event.action.reply_comment_id, Some(11));
        assert_eq!(event.action.comment_id, Some(22));
        assert_eq!(event.action.created_at, Some(u32::MAX));
        assert_eq!(
            event.reference_action().unwrap().unwrap().from_username,
            "reference"
        );
        assert_eq!(event.action.raw, action);
        assert_eq!(event.reference, Some(reference.clone()));
        assert_eq!(event.raw, group);
        assert!(batch.commands[1].action_group().unwrap().is_none());
        assert_eq!(batch.commands[1].payload, [0xff]);
        assert!(batch.commands[3].action_group().unwrap().is_none());
    }
}

#[test]
fn moments_sync_receipt_rejects_bad_containers_without_losing_valid_opaque_payloads() {
    for raw in [
        p::message(&[p::bytes(1, &p::int32(1, -1))]).unwrap(),
        p::message(&[p::bytes(2, &p::uint(1, 0)), p::bytes(4, &p::buffer(&[]))]).unwrap(),
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(2, &p::uint(1, 1)),
            p::bytes(4, &p::buffer(&[])),
        ])
        .unwrap(),
        [sns_sync_reply(&[], &[]), p::uint(3, 0)].concat(),
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(2, &p::uint(1, 0)),
            p::bytes(4, &p::message(&[p::uint(1, 2), p::bytes(2, &[1])]).unwrap()),
        ])
        .unwrap(),
    ] {
        assert!(crate::moments::decode_moments_sync(&raw, &[]).is_err());
    }
    let raw = sns_sync_reply(&[(46, vec![0xff])], &[0xff]);
    let receipt = crate::moments::decode_moments_sync(&raw, &[]).unwrap();
    assert_eq!(receipt.raw, raw);
    assert!(receipt.commands[0].action_group().is_err());
    assert!(receipt.merged_key().is_err());
}

#[tokio::test]
async fn moments_sync_actor_submits_one_scoped_rpc_without_storing_the_moments_key() {
    let initial = client().export_account_state().unwrap();
    let key = sns_key(&[(1, 4)]);
    let raw = sns_sync_reply(&[(99, vec![0xff])], &sns_key(&[(1, 5)]));
    let reply = synthetic_business_reply(&initial, 214, b"", &raw);
    let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
    let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let guard = called.clone();
    let batch = client
        .moments_sync_guarded(key.clone(), move || {
            guard.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(called.load(Ordering::SeqCst), 1);
    assert_eq!(batch.raw, raw);
    assert_eq!(batch.prior_key, key);
    assert_eq!(batch.merged_key().unwrap(), sns_key(&[(1, 5)]));
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/mmsnssync"]
    );
    let packets = http.seen_packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    let envelope = crate::business::split(&packets[0]).unwrap();
    assert_eq!(envelope.cgi, 214);
    let body = crate::crypto::envelope_open(&envelope.payload, &initial.request_key, b"").unwrap();
    assert_eq!(
        body,
        crate::moments::moments_sync_request(&initial, &key).unwrap()
    );
    let after = client.export_account_state().unwrap();
    assert_eq!(after.key_info, initial.key_info);
    assert_eq!(after.session_key, initial.session_key);
}

#[tokio::test]
async fn moments_sync_actor_refuses_closed_scope_and_never_replays_failed_reads() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .moments_sync_guarded(vec![], || anyhow::bail!("scope ended"))
        .await
        .is_err());
    client.stop().unwrap();
    assert!(client
        .moments_sync_guarded(vec![], || panic!("stopped owner reached guard"))
        .await
        .is_err());
    assert!(http.seen_packets.lock().unwrap().is_empty());
    let (client, http, _, _) = scoped_fixture(
        vec![Err(anyhow::anyhow!("synthetic disconnect")), Ok(vec![])],
        false,
    );
    let error = client
        .moments_sync_guarded(vec![], || Ok(()))
        .await
        .err()
        .expect("transport failure must reach the caller");
    assert!(error.to_string().contains("synthetic disconnect"));
    // The fixture records packets/paths only for successful transport results.
    // One of the two scripted results was consumed; the second was not replayed.
    assert_eq!(http.responses.lock().unwrap().len(), 1);
}

#[test]
fn moments_continuation_builder_keeps_full_width_boundaries_and_omits_cache_hash() {
    let state = client().export_account_state().unwrap();
    let mut cursor = first_cursor();
    cursor.max_id = u64::MAX;
    cursor.filter_id = u64::MAX - 1;
    let body =
        crate::moments::timeline_request(&state, &cursor, r#"{"snsAdRequestDataType":1}"#).unwrap();
    let fields = p::decode(&body).unwrap();
    assert_eq!(p::scalar(&fields, 3).unwrap(), u64::MAX);
    assert_eq!(p::scalar(&fields, 4).unwrap(), u64::MAX - 1);
    assert!(p::data(&fields, 2).unwrap().is_empty());
    assert_eq!(cursor.md5, "synthetic-cache");
    assert_eq!(cursor.max_id, u64::MAX);
}

#[test]
fn moments_actions_use_full_target_account_identity_and_frozen_client_id() {
    let state = client().export_account_state().unwrap();
    for (action_type, content) in [(1, ""), (2, "普通评论")] {
        let action = crate::moments::MomentAction {
            object_id: u64::MAX,
            publisher: "fixture_publisher",
            own_display_name: "本人昵称",
            content,
            action_type,
            created_at: u32::MAX,
            sequence: u64::MAX,
            reply_to: None,
        };
        let root = p::decode(&crate::moments::action_request(&state, &action).unwrap()).unwrap();
        assert_eq!(root.iter().map(|f| f.number).collect::<Vec<_>>(), [1, 2, 3]);
        let group = p::decode(p::data(&root, 2).unwrap()).unwrap();
        assert_eq!(p::scalar(&group, 1).unwrap(), u64::MAX);
        let actor = p::decode(p::data(&group, 3).unwrap()).unwrap();
        assert_eq!(
            actor.iter().map(|f| f.number).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 7, 8, 23]
        );
        assert_eq!(p::data(&actor, 1).unwrap(), state.own_username.as_bytes());
        for n in [2, 4] {
            assert_eq!(p::data(&actor, n).unwrap(), b"fixture_publisher");
        }
        assert_eq!(p::data(&actor, 3).unwrap(), "本人昵称".as_bytes());
        assert_eq!(p::scalar(&actor, 5).unwrap(), action_type as u64);
        assert_eq!(p::data(&actor, 8).unwrap(), content.as_bytes());
        assert_eq!(
            p::data(&root, 3).unwrap(),
            b"sns_comment:18446744073709551615_4294967295_18446744073709551615"
        );
    }
    for (action_type, content) in [(0, ""), (1, "unexpected"), (2, " \n"), (3, "reply")] {
        assert!(crate::moments::action_request(
            &state,
            &crate::moments::MomentAction {
                object_id: 1,
                publisher: "fixture_publisher",
                own_display_name: "self",
                content,
                action_type,
                created_at: 1,
                sequence: 0,
                reply_to: None,
            }
        )
        .is_err());
    }
    let reply_action = crate::moments::MomentAction {
        object_id: 42,
        publisher: "fixture_publisher",
        own_display_name: "本人昵称",
        content: "回复内容",
        action_type: 2,
        created_at: 1700000000,
        sequence: 9,
        reply_to: Some(crate::moments::MomentReplyTarget {
            username: "fixture_commenter",
            display_name: "对方昵称",
            comment_id: -11,
        }),
    };
    let root = p::decode(&crate::moments::action_request(&state, &reply_action).unwrap()).unwrap();
    let group = p::decode(p::data(&root, 2).unwrap()).unwrap();
    assert_eq!(p::scalar(&group, 1).unwrap(), 42);
    let current = p::decode(p::data(&group, 3).unwrap()).unwrap();
    assert_eq!(p::data(&current, 1).unwrap(), state.own_username.as_bytes());
    assert_eq!(p::data(&current, 2).unwrap(), b"fixture_commenter");
    assert_eq!(p::data(&current, 3).unwrap(), "本人昵称".as_bytes());
    assert_eq!(p::data(&current, 4).unwrap(), "对方昵称".as_bytes());
    assert_eq!(p::scalar(&current, 5).unwrap(), 2);
    assert_eq!(p::data(&current, 8).unwrap(), "回复内容".as_bytes());
    assert_eq!(p::scalar(&current, 9).unwrap() as i32, -11);
    let refer = p::decode(p::data(&group, 4).unwrap()).unwrap();
    assert_eq!(p::data(&refer, 1).unwrap(), state.own_username.as_bytes());
    assert_eq!(p::data(&refer, 3).unwrap(), "本人昵称".as_bytes());
    assert_eq!(p::scalar(&refer, 5).unwrap(), 2);
    assert_eq!(p::scalar(&refer, 6).unwrap(), 0);
}

#[test]
fn moments_unlike_and_delete_have_distinct_selectors_and_payload_presence() {
    let state = client().export_account_state().unwrap();
    for comment in [None, Some(-7)] {
        let root =
            p::decode(&crate::moments::operation_request(&state, u64::MAX, comment).unwrap())
                .unwrap();
        assert_eq!(p::scalar(&root, 2).unwrap(), 1);
        let operation = p::decode(p::data(&root, 3).unwrap()).unwrap();
        assert_eq!(p::scalar(&operation, 1).unwrap(), u64::MAX);
        assert_eq!(
            p::scalar(&operation, 2).unwrap(),
            if comment.is_some() { 4 } else { 5 }
        );
        if comment.is_some() {
            let payload =
                p::decode(&p::unbuffer(p::data(&operation, 3).unwrap()).unwrap()).unwrap();
            assert_eq!(p::scalar(&payload, 1).unwrap(), (-7i64) as u64);
        } else {
            assert!(p::optional(&operation, 3).unwrap().is_none());
        }
    }
    assert!(crate::moments::operation_request(&state, 0, None).is_err());
    assert!(crate::moments::operation_request(&state, 1, Some(0)).is_err());
}

#[tokio::test]
async fn moments_actor_detail_and_four_actions_keep_their_single_rpc_routes() {
    let initial = client().export_account_state().unwrap();
    let object = p::message(&[
        p::uint(1, u64::MAX),
        p::bytes(2, b"fixture_publisher"),
        p::uint(6, 1),
    ])
    .unwrap();
    for (kind, cgi, path) in [
        ("detail", 210, "mmsnsobjectdetail"),
        ("like", 213, "mmsnscomment"),
        ("comment", 213, "mmsnscomment"),
        ("unlike", 218, "mmsnsobjectop"),
        ("delete_comment", 218, "mmsnsobjectop"),
    ] {
        let plain = if cgi == 218 {
            p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(2, 0)]).unwrap()
        } else {
            p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(2, &object)]).unwrap()
        };
        let reply = synthetic_business_reply(&initial, cgi, b"", &plain);
        let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
        match kind {
            "detail" => {
                client
                    .moments_detail_guarded(u64::MAX, || Ok(()))
                    .await
                    .unwrap();
            }
            "like" | "comment" => {
                client
                    .moments_action_guarded(
                        u64::MAX,
                        "fixture_publisher".into(),
                        "self".into(),
                        if kind == "comment" {
                            "ordinary".into()
                        } else {
                            String::new()
                        },
                        if kind == "like" { 1 } else { 2 },
                        100,
                        0,
                        || Ok(()),
                    )
                    .await
                    .unwrap();
            }
            _ => client
                .moments_operation_guarded(
                    u64::MAX,
                    if kind == "delete_comment" {
                        Some(-7)
                    } else {
                        None
                    },
                    || Ok(()),
                )
                .await
                .unwrap(),
        }
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            [format!("/cgi-bin/micromsg-bin/{path}")]
        );
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), 1);
        assert_eq!(crate::business::split(&packets[0]).unwrap().cgi, cgi);
        assert!(http.responses.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn moments_four_actions_respect_pre_submit_refusal() {
    for kind in ["like", "comment", "unlike", "delete_comment"] {
        let (client, http, _, _) = scoped_fixture(vec![], false);
        let guard = || anyhow::bail!("scope ended");
        let error = match kind {
            "like" | "comment" => client
                .moments_action_guarded(
                    1,
                    "fixture_publisher".into(),
                    "self".into(),
                    if kind == "comment" {
                        "ordinary".into()
                    } else {
                        String::new()
                    },
                    if kind == "like" { 1 } else { 2 },
                    100,
                    0,
                    guard,
                )
                .await
                .map(|_| ())
                .err()
                .unwrap(),
            _ => client
                .moments_operation_guarded(
                    1,
                    if kind == "delete_comment" {
                        Some(-7)
                    } else {
                        None
                    },
                    guard,
                )
                .await
                .err()
                .unwrap(),
        };
        assert!(error.to_string().contains("scope ended"));
        assert!(http.seen_packets.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn moments_first_page_actor_uses_read_route_and_account_base() {
    let initial = client().export_account_state().unwrap();
    let plain = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, b"synthetic-cache"),
        p::uint(3, 0),
        p::uint(6, 1),
        p::bytes(11, &p::buffer(&[0xab, 0])),
        p::bytes(25, &p::buffer(&[0xcd, 0xff])),
    ])
    .unwrap();
    let reply = synthetic_business_reply(&initial, 211, b"read-cookie", &plain);
    let (client, http, _, initial) = scoped_fixture(vec![Ok(reply)], false);
    let calls = Arc::new(AtomicU64::new(0));
    let guards = calls.clone();
    let page = client
        .moments_timeline_guarded(
            first_cursor(),
            r#"{"snsAdRequestDataType":1}"#.into(),
            move || {
                guards.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .unwrap();
    assert!(page.unchanged);
    assert!(page.posts.is_empty());
    assert_eq!(page.cursor.session, [0xab, 0]);
    assert_eq!(page.cursor.secondary_session, [0xcd, 0xff]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/mmsnstimeline"]
    );
    let packets = http.seen_packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    let envelope = crate::business::split(&packets[0]).unwrap();
    assert_eq!(envelope.cgi, 211);
    let body = crate::crypto::envelope_open(&envelope.payload, &initial.request_key, b"").unwrap();
    let fields = p::decode(&body).unwrap();
    assert_eq!(
        p::data(&fields, 1).unwrap(),
        crate::wire::base_request(&initial.device, initial.uin, 0).unwrap()
    );
    assert_eq!(p::data(&fields, 2).unwrap(), b"synthetic-cache");
    for number in [3, 4, 13] {
        assert_eq!(p::scalar(&fields, number).unwrap(), 0);
    }
    assert_eq!(
        p::unbuffer(p::data(&fields, 7).unwrap()).unwrap(),
        [0xff, 0, 0x80]
    );
    assert_eq!(p::unbuffer(p::data(&fields, 29).unwrap()).unwrap(), [8, 1]);
    assert_eq!(
        client.export_account_state().unwrap().cookie,
        b"read-cookie"
    );
}

#[tokio::test]
async fn moments_first_page_actor_refuses_bad_host_profile_or_boundary_before_http() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    for json in ["", "not-json", "[]", r#"{"snsAdRequestDataType":2}"#] {
        assert!(client
            .moments_timeline_guarded(first_cursor(), json.into(), || panic!(
                "invalid request reached guard"
            ))
            .await
            .is_err());
    }
    let mut cursor = first_cursor();
    cursor.filter_id = 1;
    assert!(client
        .moments_timeline_guarded(cursor, r#"{"snsAdRequestDataType":1}"#.into(), || panic!(
            "invalid boundary reached guard"
        ))
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn moments_first_page_actor_honors_guard_and_stopped_owner_without_http() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    let error = client
        .moments_timeline_guarded(
            first_cursor(),
            r#"{"snsAdRequestDataType":1}"#.into(),
            || anyhow::bail!("foreground ended"),
        )
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("foreground ended"));
    client.stop().unwrap();
    let error = client
        .moments_timeline_guarded(
            first_cursor(),
            r#"{"snsAdRequestDataType":1}"#.into(),
            || panic!("stopped owner reached guard"),
        )
        .await
        .err()
        .unwrap();
    assert!(error.is::<NativeRequestNotSubmitted>());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn moments_first_page_actor_does_not_replay_transport_failure() {
    let (client, http, _, _) = scoped_fixture(
        vec![Err(anyhow::anyhow!("synthetic disconnect")), Ok(vec![])],
        false,
    );
    let error = client
        .moments_timeline_guarded(
            first_cursor(),
            r#"{"snsAdRequestDataType":1}"#.into(),
            || Ok(()),
        )
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("synthetic disconnect"));
    // The first item was consumed by one handoff; a retry would consume item two.
    assert_eq!(http.responses.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn moments_first_page_actor_does_not_treat_service_or_count_error_as_empty_feed() {
    let initial = client().export_account_state().unwrap();
    for plain in [
        p::message(&[p::bytes(1, &p::int32(1, -1)), p::uint(3, 0)]).unwrap(),
        p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(3, 1)]).unwrap(),
    ] {
        let reply = synthetic_business_reply(&initial, 211, b"", &plain);
        let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
        assert!(client
            .moments_timeline_guarded(
                first_cursor(),
                r#"{"snsAdRequestDataType":1}"#.into(),
                || Ok(())
            )
            .await
            .is_err());
        assert_eq!(http.seen_packets.lock().unwrap().len(), 1);
    }
}

fn delete_post_snapshot(id: u64, publisher: &str) -> crate::moments::MomentPost {
    let raw = p::message(&[p::uint(1, id), p::bytes(2, publisher.as_bytes())]).unwrap();
    crate::moments::decode_post(&raw, publisher).unwrap()
}

#[test]
fn moments_delete_post_encoder_has_selector_one_and_no_comment_payload() {
    let state = client().export_account_state().unwrap();
    for (id, expected) in [
        (7, vec![8, 7, 16, 1]),
        (
            u64::MAX,
            vec![8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 16, 1],
        ),
    ] {
        let selected = delete_post_snapshot(id, &state.own_username);
        let request = crate::moments::delete_own_post_request(&state, &selected).unwrap();
        let fields = p::decode(&request).unwrap();
        assert_eq!(
            fields.iter().map(|f| f.number).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            p::data(&fields, 1).unwrap(),
            crate::wire::base_request(&state.device, state.uin, 0).unwrap()
        );
        assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
        assert_eq!(p::data(&fields, 3).unwrap(), expected);
    }
}

#[test]
fn moments_delete_post_rejects_unowned_or_mutated_raw_identity() {
    let mut state = client().export_account_state().unwrap();
    let foreign = delete_post_snapshot(7, "fixture_other");
    assert!(crate::moments::delete_own_post_request(&state, &foreign).is_err());
    let mut selected = foreign.clone();
    selected.publisher = state.own_username.clone();
    assert!(crate::moments::delete_own_post_request(&state, &selected).is_err());
    selected = delete_post_snapshot(7, &state.own_username);
    for id in ["0", "07", "8", "18446744073709551616"] {
        selected.id = id.into();
        assert!(crate::moments::delete_own_post_request(&state, &selected).is_err());
    }
    selected = delete_post_snapshot(7, &state.own_username);
    for raw in [vec![], vec![0], vec![8, 0], vec![8, 0x80]] {
        selected.raw = raw;
        assert!(crate::moments::delete_own_post_request(&state, &selected).is_err());
    }
    selected = delete_post_snapshot(7, &state.own_username);
    state.own_username.clear();
    assert!(crate::moments::delete_own_post_request(&state, &selected).is_err());
}

#[tokio::test]
async fn moments_delete_post_actor_uses_one_guarded_owned_operation_rpc() {
    let initial = client().export_account_state().unwrap();
    let selected = delete_post_snapshot(u64::MAX, &initial.own_username);
    let plain = p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(2, 0)]).unwrap();
    let reply = synthetic_business_reply(&initial, 218, b"", &plain);
    let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
    let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let guard_called = called.clone();
    client
        .moments_delete_own_post_guarded(selected, move || {
            guard_called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(called.load(Ordering::SeqCst), 1);
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/mmsnsobjectop"]
    );
    let packets = http.seen_packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    let envelope = crate::business::split(&packets[0]).unwrap();
    assert_eq!(envelope.cgi, 218);
    let body = crate::crypto::envelope_open(&envelope.payload, &initial.request_key, b"").unwrap();
    let root = p::decode(&body).unwrap();
    let operation = p::decode(p::data(&root, 3).unwrap()).unwrap();
    assert_eq!(p::scalar(&operation, 1).unwrap(), u64::MAX);
    assert_eq!(p::scalar(&operation, 2).unwrap(), 1);
    assert!(p::optional(&operation, 3).unwrap().is_none());
}

#[tokio::test]
async fn moments_delete_post_actor_refuses_ownership_scope_and_stopped_owner_before_io() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    let initial = client.export_account_state().unwrap();
    let error = client
        .moments_delete_own_post_guarded(delete_post_snapshot(7, "fixture_other"), || {
            panic!("unowned post reached guard")
        })
        .await
        .unwrap_err();
    // Builder validation fails before the submit boundary; the existing actor
    // reports that validation error directly, not as a transport outcome.
    assert!(error.to_string().contains("not owned by this account"));
    let error = client
        .moments_delete_own_post_guarded(delete_post_snapshot(7, &initial.own_username), || {
            anyhow::bail!("scope ended")
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("scope ended"));
    client.stop().unwrap();
    let error = client
        .moments_delete_own_post_guarded(delete_post_snapshot(7, &initial.own_username), || {
            panic!("stopped owner reached guard")
        })
        .await
        .unwrap_err();
    assert!(error.is::<NativeRequestNotSubmitted>());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn moments_delete_post_actor_does_not_replay_uncertain_transport_failure() {
    let initial = client().export_account_state().unwrap();
    let (client, http, _, _) = scoped_fixture(
        vec![Err(anyhow::anyhow!("synthetic disconnect")), Ok(vec![])],
        false,
    );
    assert!(client
        .moments_delete_own_post_guarded(delete_post_snapshot(7, &initial.own_username), || Ok(()))
        .await
        .unwrap_err()
        .to_string()
        .contains("synthetic disconnect"));
    assert_eq!(http.responses.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn moments_delete_post_actor_requires_valid_operation_acknowledgement() {
    let initial = client().export_account_state().unwrap();
    for plain in [
        p::message(&[p::bytes(1, &p::int32(1, -1)), p::uint(2, 0)]).unwrap(),
        p::message(&[p::bytes(1, &p::uint(1, 0))]).unwrap(),
        p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(2, 1), p::int32(3, -1)]).unwrap(),
    ] {
        let reply = synthetic_business_reply(&initial, 218, b"", &plain);
        let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
        assert!(client
            .moments_delete_own_post_guarded(delete_post_snapshot(7, &initial.own_username), || Ok(
                ()
            ))
            .await
            .is_err());
        assert_eq!(http.seen_packets.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn moments_post_actor_submits_cgi209_requires_report_and_never_replays() {
    use crate::moments::{
        MomentPostIntent, MomentPostPayload, MomentPostVisibility, MomentUploadedImage,
    };
    let initial = client().export_account_state().unwrap();
    let returned_object = p::message(&[
        p::uint(1, 9876543210123456789u64),
        p::bytes(2, initial.own_username.as_bytes()),
    ])
    .unwrap();
    let plain = p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(2, &returned_object)]).unwrap();
    let reply = synthetic_business_reply(&initial, 209, b"", &plain);
    let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);

    let intent = MomentPostIntent {
        created_at: 1_796_000_000,
        client_id: "0123456789abcdef0123456789abcdef".into(),
        visibility: MomentPostVisibility::OnlyMe,
        with_users: vec![],
        location: None,
        wc_report: vec![0xaa, 0xbb, 0xcc],
        payload: MomentPostPayload::SingleImageText {
            content: "hello & <moments>".into(),
            image: MomentUploadedImage {
                url: "https://example.invalid/main.jpg".into(),
                thumb_url: "https://example.invalid/thumb.jpg".into(),
                width: 1080,
                height: 1440,
                total_size: 123456,
            },
        },
    };
    let post = client
        .moments_post_guarded(intent.clone(), || Ok(()))
        .await
        .unwrap();
    assert_eq!(post.id, "9876543210123456789");
    assert_eq!(post.publisher, initial.own_username);
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/mmsnspost"]
    );
    let envelope = {
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), 1);
        crate::business::split(&packets[0]).unwrap()
    };
    assert_eq!(envelope.cgi, 209);
    let body = crate::crypto::envelope_open(&envelope.payload, &initial.request_key, b"").unwrap();
    let root = p::decode(&body).unwrap();
    assert_eq!(p::scalar(&root, 5).unwrap(), 1);
    assert_eq!(
        p::data(&root, 7).unwrap(),
        b"0123456789abcdef0123456789abcdef"
    );
    assert_eq!(p::scalar(&root, 38).unwrap(), 0);
    let wc_ext = p::decode(&p::unbuffer(p::data(&root, 28).unwrap()).unwrap()).unwrap();
    assert_eq!(
        p::unbuffer(p::data(&wc_ext, 3).unwrap()).unwrap(),
        [0xaa, 0xbb, 0xcc]
    );

    let mut no_report = intent.clone();
    no_report.wc_report.clear();
    let (client_no_rep, http_no_rep, _, _) = scoped_fixture(vec![], false);
    assert!(client_no_rep
        .moments_post_guarded(no_report, || panic!("empty report reached guard"))
        .await
        .is_err());
    assert!(http_no_rep.seen_packets.lock().unwrap().is_empty());

    let (client_err, http_err, _, _) = scoped_fixture(
        vec![Err(anyhow::anyhow!("synthetic disconnect")), Ok(vec![])],
        false,
    );
    assert!(client_err
        .moments_post_guarded(intent, || Ok(()))
        .await
        .is_err());
    assert_eq!(http_err.responses.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn moments_sns_cdn_config_actor_decodes_field5_normal_route_with_packed_endpoints() {
    use crate::moments::SnsNormalCdnRoute;
    let initial = client().export_account_state().unwrap();
    let group = p::message(&[
        p::uint(1, 2),
        p::uint(2, u64::from(initial.uin)),
        p::bytes(6, &p::bytes(1, b"8.8.8.8")),
        p::bytes(8, &p::buffer(&[7; 73])),
    ])
    .unwrap();
    let packed_ip = p::varint(u32::from_le_bytes([8, 8, 8, 200]) as i32 as i64 as u64);
    let packed_ports = [p::varint(443), p::varint(80)].concat();
    let cfg = p::message(&[
        p::uint(1, 7),
        p::uint(2, 1007),
        p::bytes(3, &packed_ip),
        p::bytes(7, &packed_ports),
        p::bytes(8, &[0x22; 48]),
    ])
    .unwrap();
    let rule = p::message(&[
        p::int32(1, 1),
        p::uint(2, 3),
        p::uint(3, 116),
        p::uint(4, 20201),
        p::uint(5, 1),
        p::uint(6, 7),
    ])
    .unwrap();
    let table = p::message(&[
        p::uint(1, 2),
        p::uint(2, u64::from(initial.uin)),
        p::uint(3, 11),
        p::uint(4, 22),
        p::uint(5, 33),
        p::bytes(7, &cfg),
        p::bytes(8, &rule),
    ])
    .unwrap();
    let plain = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, &group),
        p::bytes(5, &p::buffer(&table)),
    ])
    .unwrap();
    let reply = synthetic_business_reply(&initial, 379, b"", &plain);
    let (client, http, _, _) = scoped_fixture(vec![Ok(reply)], false);
    let selected = client
        .moments_sns_cdn_config_guarded(
            SnsNormalCdnRoute::ordinary_image_upload(116, 20201),
            || Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(selected.front_id, 1007);
    assert_eq!(selected.auth_key, vec![0x22; 48]);
    assert_eq!(
        selected.server_ips,
        vec![std::net::Ipv4Addr::new(8, 8, 8, 200)]
    );
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/getcdndns"]
    );
}

#[test]
fn moments_post_multi_image_and_bounds_are_enforced() {
    use crate::moments::{
        post_request, MomentPostIntent, MomentPostPayload, MomentPostVisibility,
        MomentUploadedImage, MAX_MOMENT_POST_IMAGES,
    };
    let state = client().export_account_state().unwrap();
    let img = |n: u32| MomentUploadedImage {
        url: format!("https://mmsns.qpic.cn/mmsns/fixture/{n}/0"),
        thumb_url: format!("https://mmsns.qpic.cn/mmsns/fixture/{n}/150"),
        width: 800,
        height: 600,
        total_size: 4096,
    };
    let intent = MomentPostIntent {
        created_at: 1_796_000_000,
        client_id: "0123456789abcdef0123456789abcdef".into(),
        visibility: MomentPostVisibility::Friends,
        with_users: vec![],
        location: None,
        wc_report: vec![0xaa, 0xbb],
        payload: MomentPostPayload::ImagesText {
            content: "multi <image> & test".into(),
            images: vec![img(1), img(2)],
        },
    };
    let encoded = post_request(&state, &intent).unwrap();
    let root = p::decode(&encoded).unwrap();
    assert_eq!(p::scalar(&root, 5).unwrap(), 0);
    let xml = String::from_utf8(p::unbuffer(p::data(&root, 2).unwrap()).unwrap()).unwrap();
    assert!(xml.contains("<contentStyle>1</contentStyle>"));
    assert!(xml.contains("multi &lt;image&gt; &amp; test"));
    assert_eq!(xml.matches("<media>").count(), 2);

    let mut empty = intent.clone();
    empty.payload = MomentPostPayload::Images { images: vec![] };
    assert!(post_request(&state, &empty).is_err());

    let mut too_many = intent.clone();
    too_many.payload = MomentPostPayload::Images {
        images: (0..=MAX_MOMENT_POST_IMAGES as u32).map(img).collect(),
    };
    assert!(post_request(&state, &too_many).is_err());

    use crate::moments::{MomentUploadedVideo, MomentVideoMultiSpec};
    let video = MomentUploadedVideo {
        url: "https://mmsns.qpic.cn/mmsns/fixture/video".into(),
        thumb_url: "https://mmsns.qpic.cn/mmsns/fixture/thumb".into(),
        md5: "0123456789abcdef0123456789abcdef".into(),
        width: 720,
        height: 1280,
        total_size: 8192,
        duration_seconds: 0,
    };
    let mut no_exp = intent.clone();
    no_exp.payload = MomentPostPayload::SingleVideo {
        video: video.clone(),
        multi_spec: None,
    };
    let encoded_no_exp = post_request(&state, &no_exp).unwrap();
    let xml_no_exp = String::from_utf8(
        p::unbuffer(p::data(&p::decode(&encoded_no_exp).unwrap(), 2).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(xml_no_exp.contains("<contentStyle>15</contentStyle>"));
    assert!(!xml_no_exp.contains("<snsExperiments>"));

    let mut with_exp = intent;
    with_exp.payload = MomentPostPayload::SingleVideoText {
        content: "video caption".into(),
        video,
        multi_spec: Some(MomentVideoMultiSpec {
            quality_level: 1,
            raw_multi_spec: r#"{"spec":1}"#.into(),
        }),
    };
    let encoded_with_exp = post_request(&state, &with_exp).unwrap();
    let xml_with_exp = String::from_utf8(
        p::unbuffer(p::data(&p::decode(&encoded_with_exp).unwrap(), 2).unwrap()).unwrap(),
    )
    .unwrap();
    assert!(xml_with_exp.contains("<snsExperiments>"));
    assert!(xml_with_exp.contains("clicfg_sns_video_multi_spec"));
}

#[test]
fn moments_post_encodes_visible_to_hidden_from_tags_and_with_users() {
    use crate::moments::{
        post_request, MomentPostIntent, MomentPostLocation, MomentPostPayload, MomentPostVisibility,
    };
    let state = client().export_account_state().unwrap();

    // VisibleTo with contacts + tags + with_users + location
    let visible = MomentPostIntent {
        created_at: 1_796_000_000,
        client_id: "0123456789abcdef0123456789abcdef".into(),
        visibility: MomentPostVisibility::VisibleTo {
            users: vec!["friend_a".into(), "friend_b".into(), "friend_a".into()],
            tag_ids: vec![3, 150, 3],
        },
        with_users: vec!["friend_a".into(), "friend_c".into()],
        location: Some(MomentPostLocation {
            city: "北京市".into(),
            latitude: 39.9042,
            longitude: 116.4074,
            poi_name: "天安门广场".into(),
            poi_address: "东城区东长安街".into(),
            poi_scale: 0.0,
            poi_info_url: String::new(),
            poi_classify_id: String::new(),
            poi_classify_type: 2,
            poi_clickable_status: 0,
            country: "中国".into(),
            poi_address_name: "北京市".into(),
        }),
        wc_report: vec![0xaa],
        payload: MomentPostPayload::PlainText {
            content: "partial visible".into(),
        },
    };
    let root = p::decode(&post_request(&state, &visible).unwrap()).unwrap();
    let visible_xml = String::from_utf8(p::unbuffer(p::data(&root, 2).unwrap()).unwrap()).unwrap();
    assert!(visible_xml.contains("<location city=\"北京市\" latitude=\"39.904200\" longitude=\"116.407400\" poiName=\"天安门广场\" poiAddress=\"东城区东长安街\" poiScale=\"0\" poiClassifyType=\"2\" poiClickableStatus=\"0\" country=\"中国\" poiAddressName=\"北京市\"/><ContentObject>"));
    assert_eq!(p::scalar(&root, 5).unwrap(), 0);
    assert_eq!(p::scalar(&root, 3).unwrap(), 2);
    let with_users: Vec<String> = root
        .iter()
        .filter(|f| f.number == 4)
        .map(|f| {
            let p::Value::Bytes(raw) = &f.value else {
                panic!()
            };
            let sk = p::decode(raw).unwrap();
            String::from_utf8(p::data(&sk, 1).unwrap().to_vec()).unwrap()
        })
        .collect();
    assert_eq!(with_users, vec!["friend_a", "friend_c"]);
    assert_eq!(p::scalar(&root, 13).unwrap(), 0);
    assert_eq!(p::scalar(&root, 16).unwrap(), 2);
    let group_users: Vec<String> = root
        .iter()
        .filter(|f| f.number == 17)
        .map(|f| {
            let p::Value::Bytes(raw) = &f.value else {
                panic!()
            };
            let sk = p::decode(raw).unwrap();
            String::from_utf8(p::data(&sk, 1).unwrap().to_vec()).unwrap()
        })
        .collect();
    assert_eq!(group_users, vec!["friend_a", "friend_b"]);
    assert_eq!(p::scalar(&root, 36).unwrap(), 0);
    assert!(p::optional(&root, 37).unwrap().is_none());
    assert_eq!(p::scalar(&root, 38).unwrap(), 2);
    assert_eq!(
        p::data(&root, 39).unwrap(),
        [p::varint(3), p::varint(150)].concat()
    );

    // HiddenFrom with contacts + tags
    let hidden = MomentPostIntent {
        created_at: 1_796_000_000,
        client_id: "0123456789abcdef0123456789abcdef".into(),
        visibility: MomentPostVisibility::HiddenFrom {
            users: vec!["blocked_a".into()],
            tag_ids: vec![7],
        },
        with_users: vec![],
        location: None,
        wc_report: vec![0xaa],
        payload: MomentPostPayload::PlainText {
            content: "blacklist".into(),
        },
    };
    let root_h = p::decode(&post_request(&state, &hidden).unwrap()).unwrap();
    assert_eq!(p::scalar(&root_h, 5).unwrap(), 0);
    assert_eq!(p::scalar(&root_h, 13).unwrap(), 1);
    assert_eq!(p::scalar(&root_h, 36).unwrap(), 1);
    assert_eq!(p::data(&root_h, 37).unwrap(), p::varint(7));
    assert_eq!(p::scalar(&root_h, 38).unwrap(), 0);
    assert!(p::optional(&root_h, 39).unwrap().is_none());

    // Reject OnlyMe with with_users, empty VisibleTo / HiddenFrom, chatroom usernames, and invalid locations.
    let mut bad_only_me = hidden.clone();
    bad_only_me.visibility = MomentPostVisibility::OnlyMe;
    bad_only_me.with_users = vec!["friend_a".into()];
    assert!(post_request(&state, &bad_only_me).is_err());

    let mut empty_vis = hidden.clone();
    empty_vis.visibility = MomentPostVisibility::VisibleTo {
        users: vec![],
        tag_ids: vec![],
    };
    assert!(post_request(&state, &empty_vis).is_err());

    let mut bad_loc = hidden.clone();
    bad_loc.location = Some(MomentPostLocation {
        city: String::new(),
        latitude: 95.0,
        longitude: 0.0,
        poi_name: "OutOfRange".into(),
        poi_address: String::new(),
        poi_scale: 0.0,
        poi_info_url: String::new(),
        poi_classify_id: String::new(),
        poi_classify_type: 0,
        poi_clickable_status: 0,
        country: String::new(),
        poi_address_name: String::new(),
    });
    assert!(post_request(&state, &bad_loc).is_err());

    let mut empty_loc = hidden.clone();
    empty_loc.location = Some(MomentPostLocation {
        city: "  ".into(),
        latitude: 30.0,
        longitude: 120.0,
        poi_name: String::new(),
        poi_address: String::new(),
        poi_scale: 0.0,
        poi_info_url: String::new(),
        poi_classify_id: String::new(),
        poi_classify_type: 0,
        poi_clickable_status: 0,
        country: String::new(),
        poi_address_name: String::new(),
    });
    assert!(post_request(&state, &empty_loc).is_err());

    let mut bad_room = hidden;
    bad_room.with_users = vec!["123@chatroom".into()];
    assert!(post_request(&state, &bad_room).is_err());
}
