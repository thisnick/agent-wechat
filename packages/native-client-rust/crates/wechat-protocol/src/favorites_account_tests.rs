#![allow(clippy::too_many_lines)]

pub(super) use super::tests::*;
use super::*;
use crate::protobuf as p;

#[path = "favorites_account_note_tests.rs"]
mod note_tests;
#[path = "favorites_account_revision_tests.rs"]
mod revision_tests;

#[tokio::test]
async fn favorites_replace_note_rechecks_prior_and_never_adds_or_replays() {
    use crate::favorites::{
        note_revision::tests::{
            layout_plan, layout_prior, location_layout_plan, location_layout_prior, plan, prior,
            pure_layout_plan, pure_layout_prior, retained_voice_account_plan,
            retained_voice_account_prior, todo_plan, todo_prior, RETAINED_VOICE,
        },
        Detail, NoteRegistration,
    };
    let state = client().export_account_state().unwrap();
    let owner = &state.own_username;
    let encode_detail = |detail: &Detail| {
        let item = p::message(&[
            p::uint(1, detail.id.into()),
            p::uint(2, 0),
            p::bytes(3, &detail.content),
            p::uint(4, u64::from(detail.deleted)),
            p::uint(5, detail.updated.into()),
            p::uint(6, detail.sequence.into()),
        ])
        .unwrap();
        p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &item)]).unwrap()
    };
    let accepted = [10, 2, 8, 0];
    let rejected = p::bytes(1, &p::uint(1, (-435_i64) as u64));
    for case in [
        "confirmed",
        "stale",
        "changed",
        "rejected",
        "revoked",
        "layout_confirmed",
        "layout_changed",
        "pure_layout_confirmed",
        "pure_layout_partial_summary",
        "todo_confirmed",
        "todo_unchanged_seq",
        "todo_stale",
        "location_confirmed",
        "location_stale",
        "location_changed",
        "voice_confirmed",
        "voice_stale",
        "voice_changed",
    ] {
        let stale = matches!(
            case,
            "stale" | "todo_stale" | "location_stale" | "voice_stale"
        );
        let (approved, plan) = if case.starts_with("voice_") {
            let approved = retained_voice_account_prior(owner);
            let plan = retained_voice_account_plan(&approved, owner);
            (approved, plan)
        } else if case.starts_with("location_") {
            let approved = location_layout_prior(owner);
            let plan = location_layout_plan(&approved, owner);
            (approved, plan)
        } else if case.starts_with("todo_") {
            let approved = todo_prior(owner);
            let plan = todo_plan(&approved, owner);
            (approved, plan)
        } else if case.starts_with("pure_layout_") {
            let approved = pure_layout_prior(owner);
            let plan = pure_layout_plan(&approved, owner);
            (approved, plan)
        } else if case.starts_with("layout_") {
            let approved = layout_prior(owner);
            let plan = layout_plan(&approved, owner);
            (approved, plan)
        } else {
            let approved = prior(owner, "");
            let plan = plan(&approved, owner);
            (approved, plan)
        };
        let encoded = plan.encode(&[], owner, &state.device.device_id).unwrap();
        let request = p::decode(&encoded).unwrap();
        let new_xml = p::data(&request, 7).unwrap().to_vec();
        let readback = Detail {
            id: approved.id,
            sequence: approved.sequence + u32::from(case != "todo_unchanged_seq"),
            updated: approved.updated + 1,
            deleted: false,
            content: match case {
                "changed" => approved.content.clone(),
                "layout_changed" => String::from_utf8(new_xml.clone())
                    .unwrap()
                    .replace("fixture.preview", "fixture.changed")
                    .into_bytes(),
                "pure_layout_partial_summary" => String::from_utf8(new_xml.clone())
                    .unwrap()
                    .replace("</version>", "</version><desc>unexpected</desc>")
                    .into_bytes(),
                "location_changed" => {
                    let original = std::str::from_utf8(&new_xml).unwrap();
                    assert!(original.contains("<scale>"));
                    original.replacen("<scale>", "<scale>9", 1).into_bytes()
                }
                "voice_changed" => {
                    let original = std::str::from_utf8(&new_xml).unwrap();
                    assert!(original.contains(RETAINED_VOICE));
                    original
                        .replacen(
                            "<cdn_dataurl>fixture.old-voice</cdn_dataurl>",
                            "<cdn_dataurl>fixture.tampered-voice</cdn_dataurl>",
                            1,
                        )
                        .into_bytes()
                }
                _ => new_xml.clone(),
            },
        };
        let query = if case == "voice_stale" {
            // Same original XML and ID but the signed version no longer
            // matches the reviewed item, so no mutation may be handed off.
            encode_detail(&Detail {
                id: approved.id,
                sequence: approved.sequence + 1,
                updated: approved.updated,
                deleted: false,
                content: approved.content.clone(),
            })
        } else if stale {
            encode_detail(&readback)
        } else {
            encode_detail(&approved)
        };
        let mut replies = Vec::new();
        if case != "revoked" {
            replies.push(Ok(synthetic_business_reply(&state, 402, b"", &query)));
        }
        if !stale && case != "revoked" {
            let ack = if case == "rejected" {
                &rejected[..]
            } else {
                &accepted[..]
            };
            replies.push(Ok(synthetic_business_reply(&state, 426, b"", ack)));
            if case != "rejected" {
                replies.push(Ok(synthetic_business_reply(
                    &state,
                    402,
                    b"",
                    &encode_detail(&readback),
                )));
            }
        }
        let (client, http, _, _) = scoped_fixture(replies, false);
        let result = client
            .favorite_replace_note_guarded(plan, move || {
                anyhow::ensure!(case != "revoked", "revoked");
                Ok(())
            })
            .await;
        match case {
            "confirmed"
            | "layout_confirmed"
            | "pure_layout_confirmed"
            | "todo_confirmed"
            | "location_confirmed"
            | "voice_confirmed" => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::Confirmed { id: approved.id }
                )
            }
            "changed"
            | "layout_changed"
            | "pure_layout_partial_summary"
            | "todo_unchanged_seq"
            | "location_changed"
            | "voice_changed" => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::AwaitingReadback { id: approved.id }
                );
            }
            "rejected" => assert_eq!(
                result
                    .unwrap_err()
                    .downcast_ref::<crate::ServiceRejected>()
                    .unwrap()
                    .code,
                -435
            ),
            _ => assert!(result.is_err(), "{case}"),
        }
        let packets = http.seen_packets.lock().unwrap();
        let sent = packets
            .iter()
            .map(|packet| crate::business::split(packet).unwrap())
            .collect::<Vec<_>>();
        let exact = match case {
            "revoked" => vec![],
            "stale" | "todo_stale" | "location_stale" | "voice_stale" => vec![402],
            "rejected" => vec![402, 426],
            _ => vec![402, 426, 402],
        };
        assert_eq!(
            sent.iter().map(|request| request.cgi).collect::<Vec<_>>(),
            exact,
            "{case}"
        );
        for request in sent {
            let fields =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&fields).unwrap();
            if request.cgi == 426 {
                assert_eq!(p::scalar(&fields, 2).unwrap(), u64::from(approved.id));
                assert_eq!(p::data(&fields, 7).unwrap(), new_xml);
                if case.starts_with("layout_") {
                    let revised = std::str::from_utf8(&new_xml).unwrap();
                    assert!(
                        revised.find("fixture.video").unwrap()
                            < revised.find("fixture.added").unwrap()
                    );
                    assert!(
                        revised.find("fixture.added_thumb").unwrap()
                            < revised.find("fixture.media").unwrap()
                    );
                    assert!(!revised.contains("fixture.removed"));
                } else if case.starts_with("pure_layout_") {
                    let revised = std::str::from_utf8(&new_xml).unwrap();
                    assert!(
                        revised.find("fixture.video").unwrap()
                            < revised.find("fixture.media").unwrap()
                    );
                    assert!(
                        !revised.contains("<desc")
                            && !revised.contains("<datadesc")
                            && !revised.contains("fixture.removed")
                    );
                } else if case.starts_with("todo_") {
                    let revised = std::str::from_utf8(&new_xml).unwrap();
                    assert!(revised.contains("<cdn_dataurl>fixture.toggle</cdn_dataurl>"));
                    assert!(revised.contains("dataid='33333333333333333333333333333333'"));
                    assert!(revised.contains("<tag>preserve &amp; exactly</tag>"));
                    assert!(!revised.contains("wn-todo"));
                } else if case.starts_with("location_") {
                    let revised = std::str::from_utf8(&new_xml).unwrap();
                    assert_eq!(revised.matches("<locitem>").count(), 2);
                    assert_eq!(revised.matches("<cdn_dataurl>").count(), 1);
                    assert!(revised.contains("<cdn_dataurl>fixture.location-layout</cdn_dataurl>"));
                    assert!(!revised.contains("<desc>") && !revised.contains("cdn_thumb"));
                } else if case.starts_with("voice_") {
                    let original = std::str::from_utf8(&approved.content).unwrap();
                    let revised = std::str::from_utf8(&new_xml).unwrap();
                    assert_eq!(original.matches(RETAINED_VOICE).count(), 1);
                    assert_eq!(revised.matches(RETAINED_VOICE).count(), 1);
                    assert!(revised.contains("<desc>after &amp; reviewed</desc>"));
                    assert!(revised.contains("<cdn_dataurl>fixture.new-document</cdn_dataurl>"));
                    assert!(!revised.contains("<cdn_dataurl>fixture.old</cdn_dataurl>"));
                    assert!(!revised.contains("fixture.tampered-voice"));
                }
            } else {
                assert_eq!(p::data(&fields, 3).unwrap(), [42]);
            }
        }
    }
}

#[tokio::test]
async fn favorites_account_read_runs_400_then_402_and_continues_400() {
    let initial = client().export_account_state().unwrap();
    let first = [
        8, 0, 18, 23, 8, 1, 18, 19, 8, 200, 1, 18, 14, 8, 10, 18, 10, 8, 42, 16, 1, 24, 0, 32, 50,
        40, 3, 26, 5, 8, 1, 18, 1, 7, 32, 1,
    ];
    let detail = [
        10, 2, 8, 0, 16, 1, 26, 13, 8, 42, 16, 0, 26, 3, b'x', b'm', b'l', 40, 50, 48, 3,
    ];
    let final_page = [8, 0, 18, 2, 8, 0, 26, 5, 8, 1, 18, 1, 8, 32, 0];
    let replies = [
        (400, &first[..]),
        (402, &detail[..]),
        (400, &final_page[..]),
    ]
    .map(|(cgi, raw)| Ok(synthetic_business_reply(&initial, cgi, b"", raw)));
    let (client, http, _, _) = scoped_fixture(replies.into(), false);

    let first = client
        .favorites_delta_guarded(vec![], || Ok(()))
        .await
        .unwrap();
    assert!(first.more && first.changes.len() == 1);
    let ids = first.changes.iter().map(|item| item.id).collect::<Vec<_>>();
    let details = client
        .favorites_details_guarded(ids, || Ok(()))
        .await
        .unwrap();
    assert_eq!(details[0].id, 42);
    let end = client
        .favorites_delta_guarded(first.next_key, || Ok(()))
        .await
        .unwrap();
    assert!(!end.more && end.changes.is_empty());
    assert_eq!(end.next_key, [8]);
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        [
            "/cgi-bin/micromsg-bin/favsync",
            "/cgi-bin/micromsg-bin/batchgetfavitem",
            "/cgi-bin/micromsg-bin/favsync",
        ]
    );
    let packets = http.seen_packets.lock().unwrap();
    let requests = packets
        .iter()
        .map(|packet| {
            let e = crate::business::split(packet).unwrap();
            (
                e.cgi,
                crate::crypto::envelope_open(&e.payload, &initial.request_key, b"").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        requests.iter().map(|v| v.0).collect::<Vec<_>>(),
        [400, 402, 400]
    );
    let first = p::decode(&requests[0].1).unwrap();
    let detail = p::decode(&requests[1].1).unwrap();
    let last = p::decode(&requests[2].1).unwrap();
    assert!(p::unbuffer(p::data(&first, 3).unwrap()).unwrap().is_empty());
    assert_eq!(p::data(&detail, 3).unwrap(), [42]);
    assert_eq!(
        p::data(&detail, 1).unwrap(),
        crate::wire::base_request(&initial.device, initial.uin, 0).unwrap()
    );
    assert_eq!(p::unbuffer(p::data(&last, 3).unwrap()).unwrap(), [7]);
    assert_eq!(
        client.export_account_state().unwrap().key_info,
        initial.key_info
    );
}

#[tokio::test]
async fn favorites_account_rejects_revoked_scope_before_transport() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorites_delta_guarded(vec![], || anyhow::bail!("scope ended"))
        .await
        .is_err());
    assert!(client
        .favorites_details_guarded(vec![42], || anyhow::bail!("scope ended"))
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_write_uses_exact_routes_and_refuses_mismatched_delete_receipt() {
    use crate::favorites::Write;
    let initial = client().export_account_state().unwrap();
    let accepted_delete = [10, 2, 8, 0, 16, 1, 26, 4, 8, 0, 16, 42];
    let wrong_delete = [10, 2, 8, 0, 16, 1, 26, 4, 8, 0, 16, 43];
    let tag_reply = [10, 2, 8, 0];
    let add_reply = [10, 2, 8, 0, 16, 44];
    let responses = [
        (403, &accepted_delete[..]),
        (426, &tag_reply[..]),
        (401, &add_reply[..]),
        (403, &wrong_delete[..]),
        (426, &tag_reply[..]),
    ]
    .map(|(cgi, raw)| Ok(synthetic_business_reply(&initial, cgi, b"", raw)));
    let (client, http, _, _) = scoped_fixture(responses.into(), false);

    assert_eq!(
        client
            .favorite_write_guarded(Write::Delete { id: 42 }, || Ok(()))
            .await
            .unwrap(),
        42
    );
    assert_eq!(
        client
            .favorite_write_guarded(
                Write::Tags {
                    id: 42,
                    tags: vec!["A&B".into()]
                },
                || Ok(())
            )
            .await
            .unwrap(),
        42
    );
    assert_eq!(
        client
            .favorite_write_guarded(
                Write::SaveText {
                    client_id: "23041200".into(),
                    text: "<note>".into(),
                    created: 1_700_000_000,
                },
                || Ok(())
            )
            .await
            .unwrap(),
        44
    );
    assert!(client
        .favorite_write_guarded(Write::Delete { id: 42 }, || Ok(()))
        .await
        .is_err());
    let revised = r#"<favitem type="1" version="2"><desc>changed</desc></favitem>"#;
    assert_eq!(
        client
            .favorite_write_guarded(
                Write::EditText {
                    id: 42,
                    revised_xml: revised.into()
                },
                || Ok(())
            )
            .await
            .unwrap(),
        42
    );
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        [
            "/cgi-bin/micromsg-bin/batchdelfavitem",
            "/cgi-bin/micromsg-bin/modfavitem",
            "/cgi-bin/micromsg-bin/addfavitem",
            "/cgi-bin/micromsg-bin/batchdelfavitem",
            "/cgi-bin/micromsg-bin/modfavitem",
        ]
    );
    let packets = http.seen_packets.lock().unwrap();
    let body = |index: usize, cgi: u64| {
        let e = crate::business::split(&packets[index]).unwrap();
        assert_eq!(e.cgi, cgi);
        let bytes = crate::crypto::envelope_open(&e.payload, &initial.request_key, b"").unwrap();
        p::decode(&bytes).unwrap()
    };
    let delete = body(0, 403);
    assert_eq!(p::scalar(&delete, 2).unwrap(), 1);
    assert_eq!(p::data(&delete, 3).unwrap(), [42]);
    let tag_edit = body(1, 426);
    assert_eq!(p::scalar(&tag_edit, 2).unwrap(), 42);
    assert_eq!(p::data(&tag_edit, 4).unwrap(), [8, 4, 16, 0]);
    assert_eq!(p::scalar(&tag_edit, 5).unwrap(), 1);
    let fragment = p::decode(p::data(&tag_edit, 6).unwrap()).unwrap();
    assert_eq!(p::data(&fragment, 1).unwrap(), b"favitem.taglist");
    assert_eq!(p::data(&fragment, 3).unwrap(), b"<tag>A&amp;B</tag>");
    assert_eq!(p::scalar(&fragment, 4).unwrap(), 1);
    let saved = body(2, 401);
    assert_eq!(p::data(&saved, 2).unwrap(), b"23041200");
    assert_eq!(p::scalar(&saved, 3).unwrap(), 1);
    assert_eq!(p::scalar(&saved, 4).unwrap(), 6);
    // Assert the two string slots individually so a swapped pair cannot
    // pass when the fixture returns a successful add reply.
    assert_eq!(p::data(&saved, 5).unwrap(), b"23041200");
    let text_xml = std::str::from_utf8(p::data(&saved, 6).unwrap()).unwrap();
    assert!(text_xml.starts_with(r#"<favitem type="1" version="1">"#));
    assert!(text_xml.contains("<desc>&lt;note&gt;</desc>"));
    assert!(text_xml.contains("<sourceid>23041200</sourceid>"));
    let edited = body(4, 426);
    assert_eq!(p::data(&edited, 4).unwrap(), [8, 1, 16, 0]);
    assert_eq!(p::scalar(&edited, 5).unwrap(), 0);
    assert_eq!(p::data(&edited, 7).unwrap(), revised.as_bytes());
    assert_eq!(packets.len(), 5);
}

#[tokio::test]
async fn favorites_single_delete_ack_uses_only_sync_for_explicit_newer_tombstone() {
    use crate::favorites::Write;

    const ID: u32 = 42;
    const OTHER: u32 = 77;
    const REVIEWED_SEQUENCE: u32 = 7;
    const DELETE_PATH: &str = "/cgi-bin/micromsg-bin/batchdelfavitem";
    const SYNC_PATH: &str = "/cgi-bin/micromsg-bin/favsync";
    let initial = client().export_account_state().unwrap();
    let ack = p::message(&[
        p::bytes(1, &[8, 0]),
        p::uint(2, 1),
        p::bytes(
            3,
            &p::message(&[p::uint(1, 0), p::uint(2, ID.into())]).unwrap(),
        ),
    ])
    .unwrap();
    let page = |cursor: u8, changes: &[(u32, u32, u32)]| {
        let mut list = vec![p::uint(1, changes.len() as u64)];
        for &(id, sequence, flags) in changes {
            let meta = p::message(&[
                p::uint(1, id.into()),
                p::uint(2, 1),
                p::uint(3, flags.into()),
                p::uint(4, 50),
                p::uint(5, sequence.into()),
            ])
            .unwrap();
            let command = p::message(&[p::uint(1, 200), p::bytes(2, &p::buffer(&meta))]).unwrap();
            list.push(p::bytes(2, &command));
        }
        p::message(&[
            p::uint(1, 0),
            p::bytes(2, &p::message(&list).unwrap()),
            p::bytes(3, &p::buffer(&[cursor])),
            p::uint(4, 0),
        ])
        .unwrap()
    };
    let scripts = [
        (403, ack),
        (400, page(2, &[])),
        (400, page(3, &[(OTHER, 20, 1)])),
        (400, page(4, &[(ID, REVIEWED_SEQUENCE, 1)])),
        (400, page(5, &[(ID, REVIEWED_SEQUENCE + 1, 2)])),
        (400, page(6, &[(ID, REVIEWED_SEQUENCE + 2, 3)])),
    ];
    let replies = scripts
        .iter()
        .map(|(cgi, raw)| Ok(synthetic_business_reply(&initial, *cgi, b"", raw)))
        .collect();
    let (client, http, _, _) = scoped_fixture(replies, false);
    assert_eq!(
        client
            .favorite_write_guarded(Write::Delete { id: ID }, || Ok(()))
            .await
            .unwrap(),
        ID
    );
    // An exact positive 403 receipt returns the ID; it is not itself a
    // tombstone, and it did not trigger an implicit detail lookup.
    assert_eq!(http.seen_paths.lock().unwrap().as_slice(), [DELETE_PATH]);

    let mut cursor = vec![1];
    for next in 2..=6 {
        let result = client
            .favorites_delta_guarded(cursor, || Ok(()))
            .await
            .unwrap();
        assert!(!result.more);
        assert_eq!(result.next_key, [next]);
        let rows = result
            .changes
            .iter()
            .map(|item| (item.id, item.sequence, item.deleted))
            .collect::<Vec<_>>();
        let expected: &[(u32, u32, bool)] = match next {
            2 => &[],
            3 => &[(OTHER, 20, true)],
            4 => &[(ID, REVIEWED_SEQUENCE, true)],
            5 => &[(ID, REVIEWED_SEQUENCE + 1, false)],
            6 => &[(ID, REVIEWED_SEQUENCE + 2, true)],
            _ => unreachable!(),
        };
        assert_eq!(rows, expected);
        assert_eq!(
            result
                .changes
                .iter()
                .any(|item| { item.id == ID && item.sequence > REVIEWED_SEQUENCE && item.deleted }),
            next == 6
        );
        cursor = result.next_key;
    }

    assert_eq!(
        http.seen_paths.lock().unwrap().as_slice(),
        [
            DELETE_PATH,
            SYNC_PATH,
            SYNC_PATH,
            SYNC_PATH,
            SYNC_PATH,
            SYNC_PATH
        ]
    );
    assert!(http.responses.lock().unwrap().is_empty());
    let packets = http.seen_packets.lock().unwrap();
    assert_eq!(packets.len(), scripts.len());
    for (index, packet) in packets.iter().enumerate() {
        let request = crate::business::split(packet).unwrap();
        assert_eq!(request.cgi, scripts[index].0);
        let raw =
            crate::crypto::envelope_open(&request.payload, &initial.request_key, b"").unwrap();
        let fields = p::decode(&raw).unwrap();
        if index == 0 {
            assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
            assert_eq!(p::data(&fields, 3).unwrap(), p::varint(ID.into()));
        } else {
            assert_eq!(p::scalar(&fields, 1).unwrap(), 1);
            assert_eq!(
                p::unbuffer(p::data(&fields, 3).unwrap()).unwrap(),
                [index as u8]
            );
        }
    }
}

#[tokio::test]
async fn favorites_confirm_single_update_reads_exact_id_once_and_never_resubmits() {
    use crate::favorites::{NoteRegistration, Write};
    use std::sync::atomic::AtomicUsize;

    const ID: u32 = 42;
    const SEQUENCE: u32 = 7;
    const TEXT: &str = "<favitem type='1' version='4'><desc>A &amp; B</desc><source sourcetype='6'><fromusr>owner</fromusr></source></favitem>";
    const LINK: &str = "<favitem type='5' version='5'><title>Site</title><source><link>https://example.com/</link></source><weburlitem><pagetitle>Site</pagetitle><clean_url>https://example.com/</clean_url></weburlitem></favitem>";
    const TAGS: &str =
        "<favitem type='1'><taglist><tag>Alpha</tag><tag>B &amp; C</tag></taglist></favitem>";
    const TAGS_PATH: &str = "/cgi-bin/micromsg-bin/modfavitem";
    const DETAIL_PATH: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";
    let state = client().export_account_state().unwrap();
    let accepted = p::bytes(1, &[8, 0]);
    let refused = p::bytes(1, &p::int32(1, -435));
    for case in [
        "text_formatting",
        "text_space",
        "text_element_order",
        "text_namespace",
        "text_mixed_space",
        "text_preserved_space",
        "link",
        "link_partial",
        "tags",
        "tags_reordered",
        "tags_unresolved",
        "same_sequence",
        "foreign",
        "tombstone",
        "empty",
        "malformed",
        "timeout",
        "refused",
        "malformed_ack",
        "revoked_after_ack",
        "revoked_after_read",
        "revoked_before_write",
        "unsupported",
        "zero_sequence",
        "max_sequence",
    ] {
        let expected_text = match case {
            "text_mixed_space" => TEXT.replace(
                "<fromusr>owner</fromusr>",
                "x<fromusr>owner</fromusr> <scope>owned</scope>",
            ),
            "text_preserved_space" => TEXT.replace(
                "<source sourcetype='6'>",
                "<source sourcetype='6' xml:space='preserve'> ",
            ),
            _ => TEXT.to_owned(),
        };
        let update = match case {
            "link" | "link_partial" => Write::EditLink {
                id: ID,
                revised_xml: LINK.to_owned(),
            },
            "tags" | "tags_reordered" | "tags_unresolved" => Write::Tags {
                id: ID,
                tags: vec!["Alpha".into(), "B & C".into()],
            },
            "unsupported" => Write::Delete { id: ID },
            _ => Write::EditText {
                id: ID,
                revised_xml: expected_text.clone(),
            },
        };
        let content = match case {
            "text_formatting" => "<favitem version=\"4\" type=\"1\">\n<desc>A &#38; B</desc>\t<source sourcetype=\"6\">\n<fromusr>owner</fromusr>\n</source>\n</favitem>".to_owned(),
            "text_space" => TEXT.replace("A &amp; B", " A &amp; B"),
            "text_element_order" => "<favitem type='1' version='4'><source sourcetype='6'><fromusr>owner</fromusr></source><desc>A &amp; B</desc></favitem>".to_owned(),
            "text_namespace" => TEXT.replace("<source ", "<source xmlns:x='https://example.com/ns' "),
            "text_mixed_space" => expected_text.replace("</fromusr> ", "</fromusr>"),
            "text_preserved_space" => expected_text.replace("preserve'> ", "preserve'>"),
            "link" => LINK.to_owned(),
            "link_partial" => LINK.replace("<clean_url>https://example.com/", "<clean_url>https://example.com/other"),
            "tags" => TAGS.to_owned(),
            "tags_reordered" => TAGS.replace("<tag>Alpha</tag><tag>B &amp; C</tag>", "<tag>B &amp; C</tag><tag>Alpha</tag>"),
            "tags_unresolved" => TAGS.replace("</favitem>", "<tagidlist><tagid>6</tagid></tagidlist></favitem>"),
            _ => TEXT.to_owned(),
        };
        let item = p::message(&[
            p::uint(1, u64::from(ID) + u64::from(case == "foreign")),
            p::uint(2, 0),
            p::bytes(3, content.as_bytes()),
            p::uint(4, u64::from(case == "tombstone")),
            p::uint(6, u64::from(SEQUENCE) + u64::from(case != "same_sequence")),
        ])
        .unwrap();
        let proof = match case {
            "empty" => p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 0)]).unwrap(),
            "malformed" => vec![0],
            _ => p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &item)]).unwrap(),
        };
        let can_write = !matches!(
            case,
            "unsupported" | "zero_sequence" | "max_sequence" | "revoked_before_write"
        );
        let can_read =
            can_write && !matches!(case, "refused" | "malformed_ack" | "revoked_after_ack");
        let mut responses = Vec::new();
        if can_write {
            let ack = match case {
                "refused" => refused.as_slice(),
                "malformed_ack" => &[0],
                _ => accepted.as_slice(),
            };
            responses.push(Ok(synthetic_business_reply(&state, 426, b"", ack)));
        }
        if can_read {
            responses.push(if case == "timeout" {
                Err(crate::transport::TransportError::Timeout.into())
            } else {
                Ok(synthetic_business_reply(&state, 402, b"", &proof))
            });
        }
        // An unexpected extra request must be observable, even for a failed read.
        responses.push(Ok(synthetic_business_reply(&state, 402, b"", &proof)));
        let (client, http, _, _) = scoped_fixture(responses, false);
        let scoped_http = http.clone();
        let handoffs = Arc::new(AtomicUsize::new(0));
        let mark = handoffs.clone();
        let outcome = client
            .favorite_confirm_update_guarded(
                update,
                match case {
                    "zero_sequence" => 0,
                    "max_sequence" => u32::MAX,
                    _ => SEQUENCE,
                },
                move || {
                    mark.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
                move || {
                    let seen = scoped_http.seen_paths.lock().unwrap().len();
                    anyhow::ensure!(
                        case != "revoked_before_write"
                            && (case != "revoked_after_ack" || seen == 0)
                            && (case != "revoked_after_read" || seen < 2),
                        "Review ended"
                    );
                    Ok(())
                },
            )
            .await;
        if !can_write || case == "malformed_ack" {
            assert!(outcome.is_err(), "{case}");
        } else if case == "refused" {
            assert_eq!(
                crate::ServiceRejected::find(&outcome.unwrap_err()).map(|error| error.code),
                Some(-435)
            );
        } else {
            let expected = if matches!(case, "text_formatting" | "link" | "tags") {
                NoteRegistration::Confirmed { id: ID }
            } else {
                NoteRegistration::AwaitingReadback { id: ID }
            };
            assert_eq!(outcome.unwrap(), expected, "{case}");
        }
        assert_eq!(
            handoffs.load(Ordering::SeqCst),
            usize::from(can_write),
            "{case}"
        );
        assert_eq!(http.responses.lock().unwrap().len(), 1, "{case}");
        // This fixture decodes paths only when a response is available; the
        // consumed timeout entry above still proves one read attempt.
        let expected_paths = if can_read && case != "timeout" {
            &[TAGS_PATH, DETAIL_PATH][..]
        } else if can_write {
            &[TAGS_PATH][..]
        } else {
            &[]
        };
        assert_eq!(
            http.seen_paths.lock().unwrap().as_slice(),
            expected_paths,
            "{case}"
        );
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), expected_paths.len(), "{case}");
        for (index, packet) in packets.iter().enumerate() {
            let request = crate::business::split(packet).unwrap();
            assert_eq!(request.cgi, if index == 0 { 426 } else { 402 }, "{case}");
            let raw =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&raw).unwrap();
            if index == 0 {
                assert_eq!(p::scalar(&fields, 2).unwrap(), u64::from(ID), "{case}");
            } else {
                assert_eq!(p::scalar(&fields, 2).unwrap(), 1, "{case}");
                assert_eq!(
                    p::data(&fields, 3).unwrap(),
                    p::varint(u64::from(ID)),
                    "{case}"
                );
            }
        }
    }
}

#[tokio::test]
async fn favorites_batch_delete_rechecks_exact_selection_and_reports_only_complete_receipt() {
    use std::sync::atomic::AtomicUsize;
    const GET: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";
    const DELETE: &str = "/cgi-bin/micromsg-bin/batchdelfavitem";
    let state = client().export_account_state().unwrap();
    let detail = |id, sequence, deleted| {
        let item = p::message(&[
            p::uint(1, id),
            p::uint(2, 0),
            p::uint(4, deleted),
            p::uint(6, sequence),
        ])
        .unwrap();
        p::bytes(3, &item)
    };
    let outcome = |id, ret| {
        let item = p::message(&[p::int32(1, ret), p::uint(2, id)]).unwrap();
        p::bytes(3, &item)
    };
    for case in [
        "reordered_ok",
        "partial",
        "all_declined",
        "stale",
        "deleted",
        "preflight_wrong_id",
        "rejected",
        "missing_result",
        "wrong_count",
        "foreign_result",
        "duplicate_result",
        "ambiguous_id",
        "missing_status",
        "invalid_signed_status",
        "revoked_before_read",
        "revoked_after_read",
        "revoked_at_handoff",
        "revoked_after_write",
    ] {
        let snapshot = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 2),
            detail(
                if case == "preflight_wrong_id" {
                    301
                } else {
                    300
                },
                if case == "stale" { 8 } else { 9 },
                u64::from(case == "deleted"),
            ),
            detail(42, 7, 0),
        ])
        .unwrap();
        let common = p::bytes(1, &p::int32(1, if case == "rejected" { -435 } else { 0 }));
        let result_count = p::uint(2, if case == "wrong_count" { 1 } else { 2 });
        let record_300 = match case {
            "partial" => outcome(300, -435),
            "all_declined" => outcome(300, 12),
            "foreign_result" => outcome(301, 0),
            "duplicate_result" => outcome(42, 0),
            "ambiguous_id" => p::bytes(
                3,
                &p::message(&[p::int32(1, 0), p::uint(2, 300), p::uint(2, 300)]).unwrap(),
            ),
            "missing_status" => p::bytes(3, &p::uint(2, 300)),
            "invalid_signed_status" => p::bytes(
                3,
                &p::message(&[p::uint(1, u64::from(u32::MAX)), p::uint(2, 300)]).unwrap(),
            ),
            _ => outcome(300, 0),
        };
        let record_42 = outcome(42, if case == "all_declined" { -435 } else { 0 });
        let response = match case {
            "rejected" => common,
            "missing_result" => p::message(&[common, result_count, record_42]).unwrap(),
            _ => p::message(&[common, result_count, record_300, record_42]).unwrap(),
        };
        let (client, http, _, _) = scoped_fixture(
            vec![
                Ok(synthetic_business_reply(&state, 402, b"", &snapshot)),
                Ok(synthetic_business_reply(&state, 403, b"", &response)),
            ],
            false,
        );
        let scoped_http = http.clone();
        let handoffs = Arc::new(AtomicUsize::new(0));
        let count_handoff = handoffs.clone();
        let result = client
            .favorite_delete_batch_guarded(
                vec![(42, 7), (300, 9)],
                move || {
                    count_handoff.fetch_add(1, Ordering::SeqCst);
                    anyhow::ensure!(case != "revoked_at_handoff", "review revoked");
                    Ok(())
                },
                move || {
                    let sent = scoped_http.seen_paths.lock().unwrap().len();
                    anyhow::ensure!(
                        case != "revoked_before_read"
                            && (case != "revoked_after_read" || sent == 0)
                            && (case != "revoked_after_write" || sent < 2),
                        "review revoked"
                    );
                    Ok(())
                },
            )
            .await;
        let (paths, handoff_count): (&[&str], usize) = match case {
            "reordered_ok" => {
                assert_eq!(result.unwrap(), Some(vec![(42, true), (300, true)]));
                (&[GET, DELETE], 1)
            }
            "partial" => {
                assert_eq!(result.unwrap(), Some(vec![(42, true), (300, false)]));
                (&[GET, DELETE], 1)
            }
            "all_declined" => {
                assert_eq!(result.unwrap(), Some(vec![(42, false), (300, false)]));
                (&[GET, DELETE], 1)
            }
            "stale" | "deleted" => {
                assert_eq!(result.unwrap(), None);
                (&[GET], 0)
            }
            "preflight_wrong_id" | "revoked_after_read" => {
                assert!(result.is_err(), "{case}");
                (&[GET], 0)
            }
            "revoked_before_read" => {
                assert!(result.is_err());
                (&[], 0)
            }
            "revoked_at_handoff" => {
                assert!(result.is_err());
                (&[GET], 1)
            }
            "rejected" => {
                let error = result.unwrap_err();
                let rejected = crate::ServiceRejected::find(&error).unwrap();
                assert_eq!(rejected.service, crate::Service::Favorites);
                assert_eq!(rejected.code, -435);
                (&[GET, DELETE], 1)
            }
            _ => {
                assert!(
                    crate::ServiceRejected::find(&result.unwrap_err()).is_none(),
                    "{case}"
                );
                (&[GET, DELETE], 1)
            }
        };
        assert_eq!(handoffs.load(Ordering::SeqCst), handoff_count, "{case}");
        assert_eq!(*http.seen_paths.lock().unwrap(), paths, "{case}");
        assert_eq!(
            http.responses.lock().unwrap().len(),
            2 - paths.len(),
            "{case}"
        );
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), paths.len(), "{case}");
        for (packet, cgi) in packets.iter().zip([402, 403]) {
            let wire = crate::business::split(packet).unwrap();
            assert_eq!(wire.cgi, cgi);
            let plain =
                crate::crypto::envelope_open(&wire.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&plain).unwrap();
            assert_eq!(p::scalar(&fields, 2).unwrap(), 2);
            assert_eq!(p::data(&fields, 3).unwrap(), [42, 0xac, 2]);
        }
    }
}

#[tokio::test]
async fn favorites_partial_batch_delete_observes_accepted_ids_in_distinct_sync_pages() {
    const REVIEWED: [(u32, u32); 3] = [(42, 7), (77, 8), (300, 9)];
    const GET: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";
    const DELETE: &str = "/cgi-bin/micromsg-bin/batchdelfavitem";
    const SYNC: &str = "/cgi-bin/micromsg-bin/favsync";
    let state = client().export_account_state().unwrap();
    let base = p::bytes(1, &p::int32(1, 0));
    let detail = |(id, sequence): (u32, u32)| {
        let item = p::message(&[
            p::uint(1, id.into()),
            p::uint(2, 0),
            p::uint(4, 0),
            p::uint(6, sequence.into()),
        ])
        .unwrap();
        p::bytes(3, &item)
    };
    let snapshot = p::message(&[
        base.clone(),
        p::uint(2, 3),
        detail(REVIEWED[2]),
        detail(REVIEWED[0]),
        detail(REVIEWED[1]),
    ])
    .unwrap();
    let result = |id, ret| {
        let item = p::message(&[p::int32(1, ret), p::uint(2, id)]).unwrap();
        p::bytes(3, &item)
    };
    let acknowledgement = p::message(&[
        base,
        p::uint(2, 3),
        result(300, 0),
        result(77, -435),
        result(42, 0),
    ])
    .unwrap();
    let page = |id, sequence, cursor, more: bool| {
        let meta = p::message(&[
            p::uint(1, id),
            p::uint(2, 1),
            p::uint(3, 1),
            p::uint(4, 51),
            p::uint(5, sequence),
        ])
        .unwrap();
        let cmd = p::message(&[p::uint(1, 200), p::bytes(2, &p::buffer(&meta))]).unwrap();
        let changes = p::message(&[p::uint(1, 1), p::bytes(2, &cmd)]).unwrap();
        p::message(&[
            p::uint(1, 0),
            p::bytes(2, &changes),
            p::bytes(3, &p::buffer(&[cursor])),
            p::uint(4, more.into()),
        ])
        .unwrap()
    };
    let responses = [
        (402, snapshot),
        (403, acknowledgement),
        (400, page(42, 8, 2, true)),
        (400, page(300, 11, 3, false)),
    ]
    .map(|(cgi, raw)| Ok(synthetic_business_reply(&state, cgi, b"", &raw)));
    let (client, http, _, _) = scoped_fixture(responses.into(), false);

    let receipts = client
        .favorite_delete_batch_guarded(REVIEWED.to_vec(), || Ok(()), || Ok(()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipts, [(42, true), (77, false), (300, true)]);
    assert_eq!(http.seen_paths.lock().unwrap().as_slice(), [GET, DELETE]);
    let mut cursor = vec![1];
    let mut confirmed = Vec::new();
    for (id, sequence, next) in [(42, 8, 2), (300, 11, 3)] {
        let result = client
            .favorites_delta_guarded(cursor, || Ok(()))
            .await
            .unwrap();
        assert_eq!(result.next_key, [next]);
        assert_eq!(result.more, next == 2);
        let [change] = result.changes.as_slice() else {
            panic!("Expected one target in this signed page");
        };
        assert_eq!(
            (change.id, change.sequence, change.deleted),
            (id, sequence, true)
        );
        assert!(receipts.contains(&(id, true)));
        assert!(REVIEWED
            .iter()
            .any(|&(reviewed_id, prior)| id == reviewed_id && sequence > prior));
        confirmed.push(change.id);
        cursor = result.next_key;
    }
    assert_eq!(confirmed, [42, 300]);
    assert!(http.responses.lock().unwrap().is_empty());
    assert_eq!(
        http.seen_paths.lock().unwrap().as_slice(),
        [GET, DELETE, SYNC, SYNC]
    );

    let packets = http.seen_packets.lock().unwrap();
    assert_eq!(packets.len(), 4);
    let packed_ids: Vec<u8> = REVIEWED
        .iter()
        .flat_map(|&(id, _)| p::varint(id.into()))
        .collect();
    for (index, packet) in packets.iter().enumerate() {
        let request = crate::business::split(packet).unwrap();
        assert_eq!(request.cgi, [402, 403, 400, 400][index]);
        let raw = crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
        let fields = p::decode(&raw).unwrap();
        if index < 2 {
            assert_eq!(p::scalar(&fields, 2).unwrap(), 3);
            assert_eq!(p::data(&fields, 3).unwrap(), packed_ids);
        } else {
            assert_eq!(p::scalar(&fields, 1).unwrap(), 1);
            assert_eq!(
                p::unbuffer(p::data(&fields, 3).unwrap()).unwrap(),
                [(index - 1) as u8]
            );
        }
    }
}

#[tokio::test]
async fn favorites_batch_delete_rejects_unbounded_or_noncanonical_targets_before_read() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    for selection in [
        vec![],
        vec![(42, 7)],
        vec![(0, 7), (42, 8)],
        vec![(42, 0), (300, 9)],
        vec![(42, 7), (42, 8)],
        vec![(300, 9), (42, 7)],
        (1..=11).map(|id| (id, 1)).collect(),
    ] {
        assert!(client
            .favorite_delete_batch_guarded(
                selection,
                || panic!("invalid selection reached handoff"),
                || panic!("invalid selection reached network guard"),
            )
            .await
            .is_err());
    }
    assert!(http.seen_packets.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_batch_tags_preserves_order_and_stops_at_uncertain_item() {
    use crate::favorites::FavoriteTagBatchStatus::*;
    use std::sync::atomic::AtomicUsize;

    let state = client().export_account_state().unwrap();
    let original = "<taglist><tag>original</tag><tag>shared</tag></taglist>";
    let already = "<taglist><tag>new&amp;&lt;</tag><tag>shared</tag></taglist>";
    let full = "<taglist><tag>original</tag><tag>shared</tag><tag>new&amp;&lt;</tag></taglist>";
    let fresh = "<taglist><tag>shared</tag><tag>new&amp;&lt;</tag></taglist>";
    let reordered =
        "<taglist><tag>shared</tag><tag>original</tag><tag>new&amp;&lt;</tag></taglist>";
    let capacity = format!(
        "<taglist>{}</taglist>",
        (0..12)
            .map(|i| format!("<tag>existing{i}</tag>"))
            .collect::<String>(),
    );
    let read = |items: &[(u32, u32, &str)]| {
        let mut fields = vec![p::bytes(1, &[8, 0]), p::uint(2, items.len() as u64)];
        fields.extend(items.iter().map(|&(id, seq, tags)| {
            let xml = format!("<favitem type=\"1\">{tags}</favitem>");
            let item = p::message(&[
                p::uint(1, u64::from(id)),
                p::uint(2, 0),
                p::bytes(3, xml.as_bytes()),
                p::uint(6, u64::from(seq)),
            ])
            .unwrap();
            p::bytes(3, &item)
        }));
        p::message(&fields).unwrap()
    };
    let ack = p::bytes(1, &[8, 0]);
    let reject = p::bytes(1, &p::int32(1, -435));
    for case in [
        "confirmed",
        "rejected_then_confirmed",
        "all_unchanged",
        "stale",
        "cap",
        "unsupported",
        "fresh_bytes_changed",
        "fresh_sequence_changed",
        "readback_reordered",
        "readback_same_sequence",
        "readback_wrong_id",
        "malformed_write_ack",
        "revoked_after_ack",
        "cancelled_at_handoff",
    ] {
        let original_42 = if case == "all_unchanged" {
            full
        } else {
            original
        };
        let original_300 = match case {
            "all_unchanged" => fresh,
            "cap" => &capacity,
            "unsupported" => "<tagidlist><tagid>7</tagid></tagidlist>",
            _ => "",
        };
        let initial = read(&[
            (300, if case == "stale" { 10 } else { 9 }, original_300),
            (42, 7, original_42),
            (77, 8, already),
        ]);
        let mut steps: Vec<(u64, Vec<u32>, Vec<u8>)> = vec![(402, vec![42, 77, 300], initial)];
        if !matches!(
            case,
            "all_unchanged" | "stale" | "cap" | "unsupported" | "cancelled_at_handoff"
        ) {
            let write_reply = match case {
                "rejected_then_confirmed" => reject.clone(),
                "malformed_write_ack" => vec![0],
                _ => ack.clone(),
            };
            steps.push((426, vec![42], write_reply));
            if !matches!(
                case,
                "rejected_then_confirmed" | "malformed_write_ack" | "revoked_after_ack"
            ) {
                let id = if case == "readback_wrong_id" { 77 } else { 42 };
                let seq = if case == "readback_same_sequence" {
                    7
                } else {
                    8
                };
                let returned = if case == "readback_reordered" {
                    reordered
                } else {
                    full
                };
                steps.push((402, vec![42], read(&[(id, seq, returned)])));
            }
            if matches!(
                case,
                "confirmed"
                    | "rejected_then_confirmed"
                    | "fresh_bytes_changed"
                    | "fresh_sequence_changed"
            ) {
                let seq = if case == "fresh_sequence_changed" {
                    10
                } else {
                    9
                };
                let returned = if case == "fresh_bytes_changed" {
                    "<unrelated/>"
                } else {
                    ""
                };
                steps.push((402, vec![300], read(&[(300, seq, returned)])));
                if matches!(case, "confirmed" | "rejected_then_confirmed") {
                    steps.push((426, vec![300], ack.clone()));
                    steps.push((402, vec![300], read(&[(300, 10, fresh)])));
                }
            }
        }
        let mut replies: Vec<_> = steps
            .iter()
            .map(|(cgi, _, raw)| Ok(synthetic_business_reply(&state, *cgi, b"", raw)))
            .collect();
        // Fail the assertion if the workflow makes an unplanned extra call.
        replies.push(Ok(synthetic_business_reply(&state, 426, b"", &ack)));
        let (client, http, _, _) = scoped_fixture(replies, false);
        let scoped_http = http.clone();
        let handoffs = Arc::new(AtomicUsize::new(0));
        let count = handoffs.clone();
        let result = client
            .favorite_add_tags_batch_guarded(
                vec![(42, 7), (77, 8), (300, 9)],
                vec!["shared".into(), "new&<".into(), "new&<".into()],
                move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    anyhow::ensure!(case != "cancelled_at_handoff", "review ended");
                    Ok(())
                },
                move || {
                    anyhow::ensure!(
                        case != "revoked_after_ack"
                            || scoped_http.seen_paths.lock().unwrap().len() < 2,
                        "review ended"
                    );
                    Ok(())
                },
            )
            .await
            .unwrap();
        let expected = match case {
            "confirmed" => Some([Confirmed, Unchanged, Confirmed]),
            "rejected_then_confirmed" => Some([Rejected, Unchanged, Confirmed]),
            "all_unchanged" => Some([Unchanged, Unchanged, Unchanged]),
            "stale" | "cap" | "unsupported" => None,
            "fresh_bytes_changed" | "fresh_sequence_changed" => {
                Some([Confirmed, Unchanged, NotSubmitted])
            }
            "cancelled_at_handoff" => Some([NotSubmitted, NotSubmitted, NotSubmitted]),
            _ => Some([NeedsReview, NotSubmitted, NotSubmitted]),
        };
        assert_eq!(
            result,
            expected.map(|statuses| [42u32, 77, 300]
                .into_iter()
                .zip(statuses)
                .collect::<Vec<_>>()),
            "{case}"
        );
        assert_eq!(
            handoffs.load(Ordering::SeqCst),
            steps.iter().filter(|step| step.0 == 426).count()
                + usize::from(case == "cancelled_at_handoff"),
            "{case}"
        );
        assert_eq!(http.responses.lock().unwrap().len(), 1, "{case}");
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), steps.len(), "{case}");
        for (packet, (cgi, ids, _)) in packets.iter().zip(steps) {
            let request = crate::business::split(packet).unwrap();
            assert_eq!(request.cgi, cgi, "{case}");
            let raw =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&raw).unwrap();
            if cgi == 402 {
                let packed = ids
                    .iter()
                    .flat_map(|&id| p::varint(u64::from(id)))
                    .collect::<Vec<_>>();
                assert_eq!(p::scalar(&fields, 2).unwrap(), ids.len() as u64);
                assert_eq!(p::data(&fields, 3).unwrap(), packed);
            } else {
                assert_eq!(p::scalar(&fields, 2).unwrap(), u64::from(ids[0]));
                assert_eq!(p::data(&fields, 4).unwrap(), [8, 4, 16, 0]);
                let tag_update = p::decode(p::data(&fields, 6).unwrap()).unwrap();
                assert_eq!(p::data(&tag_update, 1).unwrap(), b"favitem.taglist");
                let expected = if ids[0] == 42 {
                    "<tag>original</tag><tag>shared</tag><tag>new&amp;&lt;</tag>"
                } else {
                    "<tag>shared</tag><tag>new&amp;&lt;</tag>"
                };
                assert_eq!(
                    p::data(&tag_update, 3).unwrap(),
                    expected.as_bytes(),
                    "{case}"
                );
            }
        }
    }
}
