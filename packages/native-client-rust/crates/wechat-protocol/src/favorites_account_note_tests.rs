#![allow(clippy::too_many_lines)]

use super::*;
use crate::protobuf as p;

#[test]
fn favorites_batch_tags_preflight_only_admits_exact_resolved_direct_tags() {
    use crate::favorites::{additive_tags, exact_batch_tags, valid_batch_tag_additions};
    let parse =
        |inner: &str| exact_batch_tags(format!("<favitem type='1'>{inner}</favitem>").as_bytes());
    assert_eq!(parse(""), Some(vec![]));
    assert_eq!(parse("<taglist> \n\t</taglist><tagidlist/>"), Some(vec![]));
    let exact = ["a&b".to_owned(), "é".to_owned(), "e\u{301}".to_owned()];
    assert_eq!(
        parse("<taglist><tag>a&amp;b</tag><tag>é</tag><tag>e&#769;</tag></taglist>"),
        Some(exact.to_vec())
    );
    assert_eq!(
        additive_tags(exact.to_vec(), &["é".into(), "é".into(), "E".into()]),
        Some(["a&b", "é", "e\u{301}", "E"].map(str::to_owned).to_vec())
    );
    for rejected in [
        "<tagidlist><id>1</id></tagidlist>",
        "<taglist><tag>a</tag></taglist><tagidlist>7</tagidlist>",
        "<taglist/><taglist/>",
        "<wrapper><taglist/></wrapper>",
        "<taglist xmlns='urn:x'/>",
        "<taglist schema='new'/>",
        "<taglist><tag x='new'>a</tag></taglist>",
        "<taglist><tag xmlns='urn:x'>a</tag></taglist>",
        "<taglist><tag>a<!-- hidden -->b</tag></taglist>",
        "<taglist><tag>a&#133;b</tag></taglist>",
        "<taglist><tag>a&#8238;b</tag></taglist>",
        "<taglist><tag>a</tag><tag>a</tag></taglist>",
        "<taglist>junk<tag>a</tag></taglist>",
        "<taglist><unexpected/></taglist>",
        "<taglist><tag> </tag></taglist>",
        "<taglist><tag>comma,tag</tag></taglist>",
        "<tag>misplaced</tag>",
    ] {
        assert!(parse(rejected).is_none(), "{rejected}");
    }
    assert!(!valid_batch_tag_additions(&[]));
    assert!(!valid_batch_tag_additions(&["界".repeat(27)]));
    assert!(!valid_batch_tag_additions(&vec!["tag".to_owned(); 13]));
}

#[tokio::test]
async fn favorites_webpage_write_scopes_xml_and_route() {
    use crate::favorites::Write;
    let initial = client().export_account_state().unwrap();
    let response = [10, 2, 8, 0, 16, 44];
    let edit = [10, 2, 8, 0];
    let (client, http, _, _) = scoped_fixture(
        vec![
            Ok(synthetic_business_reply(&initial, 401, b"", &response)),
            Ok(synthetic_business_reply(&initial, 426, b"", &edit)),
        ],
        false,
    );
    let save = |address: &str| Write::SaveLink {
        title: "A & B".into(),
        address: address.into(),
        client_id: "123".into(),
        created: 1_700_000_000,
    };
    for invalid in [
        "javascript:alert(0)",
        "https:///example.test",
        "https://@example.test",
        "https://user:secret@example.test",
    ] {
        assert!(client
            .favorite_write_guarded(save(invalid), || Ok(()))
            .await
            .is_err());
    }
    assert_eq!(
        client
            .favorite_write_guarded(save("https://example.test/?a=1&b=2"), || Ok(()))
            .await
            .unwrap(),
        44
    );
    let revised = r#"<favitem type="5" version="2"><title>Revised</title></favitem>"#;
    assert_eq!(
        client
            .favorite_write_guarded(
                Write::EditLink {
                    id: 44,
                    revised_xml: revised.into()
                },
                || Ok(())
            )
            .await
            .unwrap(),
        44
    );
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        [
            "/cgi-bin/micromsg-bin/addfavitem",
            "/cgi-bin/micromsg-bin/modfavitem"
        ]
    );
    let packets = http.seen_packets.lock().unwrap();
    let body = |index: usize, cgi| {
        let envelope = crate::business::split(&packets[index]).unwrap();
        assert_eq!(envelope.cgi, cgi);
        p::decode(
            &crate::crypto::envelope_open(&envelope.payload, &initial.request_key, b"").unwrap(),
        )
        .unwrap()
    };
    let saved = body(0, 401);
    assert_eq!(p::scalar(&saved, 3).unwrap(), 5);
    assert_eq!(p::scalar(&saved, 4).unwrap(), 6);
    assert_eq!(p::data(&saved, 5).unwrap(), b"123");
    let xml = std::str::from_utf8(p::data(&saved, 6).unwrap()).unwrap();
    assert!(xml.contains("<title>A &amp; B</title>"));
    assert!(xml.contains(&format!("<fromusr>{}</fromusr>", initial.own_username)));
    assert!(xml.contains("<link>https://example.test/?a=1&amp;b=2</link>"));
    assert!(xml.contains("<weburlitem><pagetitle>A &amp; B</pagetitle><clean_url>https://example.test/?a=1&amp;b=2</clean_url></weburlitem>"));
    let edited = body(1, 426);
    assert_eq!(p::scalar(&edited, 2).unwrap(), 44);
    assert_eq!(p::data(&edited, 4).unwrap(), [8, 1, 16, 0]);
    assert_eq!(p::data(&edited, 7).unwrap(), revised.as_bytes());
}

#[tokio::test]
async fn favorites_save_rejection_is_not_success_or_resubmitted() {
    use crate::{favorites::Write, Service, ServiceRejected};
    let initial = client().export_account_state().unwrap();
    let rejected =
        p::message(&[p::bytes(1, &p::uint(1, (-1_i64) as u64)), p::uint(2, 44)]).unwrap();
    let (client, http, _, _) = scoped_fixture(
        vec![Ok(synthetic_business_reply(&initial, 401, b"", &rejected))],
        false,
    );
    let err = client
        .favorite_write_guarded(
            Write::SaveText {
                client_id: "123".into(),
                text: "test".into(),
                created: 1_700_000_000,
            },
            || Ok(()),
        )
        .await
        .unwrap_err();
    assert_eq!(
        ServiceRejected::find(&err).map(|value| (value.service, value.code)),
        Some((Service::Favorites, -1))
    );
    assert_eq!(
        *http.seen_paths.lock().unwrap(),
        ["/cgi-bin/micromsg-bin/addfavitem"]
    );
}

#[tokio::test]
async fn favorites_write_rejects_empty_scope_without_network() {
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorite_write_guarded(
            crate::favorites::Write::Delete { id: 42 },
            || anyhow::bail!("scope ended")
        )
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_inline_registration_adds_once_and_reconciles_only_exact_owned_copy() {
    use crate::favorites::{NoteRegistration, Write};
    const ID: u32 = 42;
    const SOURCE: &str = "41700000000";
    const CREATED: u32 = 1_700_000_000;
    const TEXT: &str = "copy <text> & 图\nsecond line";
    const TITLE: &str = "Reviewed <title> & 图";
    const ADDRESS: &str = "https://example.test/read?a=1&b=2";
    const XML_ADDRESS: &str = "https://example.test/read?a=1&amp;b=2";
    const ADD: &str = "/cgi-bin/micromsg-bin/addfavitem";
    const GET: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";

    fn child<'a, 'input: 'a>(
        node: roxmltree::Node<'a, 'input>,
        tag: &str,
    ) -> roxmltree::Node<'a, 'input> {
        node.children().find(|n| n.has_tag_name(tag)).unwrap()
    }

    let state = client().export_account_state().unwrap();
    let owner = &state.own_username;
    let text_xml = format!(
        r#"<favitem type="1" version="2"><desc>copy &lt;text&gt; &amp; 图
second line</desc><source sourcetype="6"><sourceid>{SOURCE}</sourceid><fromusr>{owner}</fromusr><tousr>{owner}</tousr><createtime>{CREATED}</createtime></source><extra/></favitem>"#,
    );
    let link_xml = format!(
        r#"<favitem type="5"><title>Reviewed &lt;title&gt; &amp; 图</title><source sourcetype="6"><sourceid>{SOURCE}</sourceid><fromusr>{owner}</fromusr><tousr>{owner}</tousr><link>{XML_ADDRESS}</link><createtime>{CREATED}</createtime></source><weburlitem><pagetitle>Reviewed &lt;title&gt; &amp; 图</pagetitle><clean_url>{XML_ADDRESS}</clean_url></weburlitem></favitem>"#,
    );
    for case in [
        "text",
        "text_source_attr",
        "link",
        "text_different",
        "text_duplicate",
        "kind_changed",
        "from_changed",
        "to_changed",
        "source_changed",
        "source_attr_changed",
        "source_attr_and_child",
        "source_type_changed",
        "source_duplicate",
        "time_changed",
        "link_wrong_title",
        "link_wrong_page_title",
        "link_wrong_source_url",
        "link_wrong_clean_url",
        "link_duplicate_clean_url",
        "wrong_id",
        "no_sequence",
        "deleted",
        "rejected",
        "revoked_after_add",
        "revoked_before_add",
        "unsupported",
    ] {
        let is_link = case.starts_with("link");
        let operation = if is_link {
            Write::SaveLink {
                client_id: SOURCE.into(),
                created: CREATED,
                title: TITLE.into(),
                address: ADDRESS.into(),
            }
        } else if case == "unsupported" {
            Write::Delete { id: ID }
        } else {
            Write::SaveText {
                client_id: SOURCE.into(),
                created: CREATED,
                text: TEXT.into(),
            }
        };
        let content = match case {
            "text_different" => text_xml.replace("second line", "changed line"),
            "text_duplicate" => text_xml.replace("</desc>", "</desc><desc>another</desc>"),
            "kind_changed" => text_xml.replace("type=\"1\"", "type=\"2\""),
            "from_changed" => text_xml.replace(
                &format!("<fromusr>{owner}</fromusr>"),
                "<fromusr>different_owner</fromusr>",
            ),
            "to_changed" => text_xml.replace(
                &format!("<tousr>{owner}</tousr>"),
                "<tousr>different_owner</tousr>",
            ),
            "source_changed" => text_xml.replace(SOURCE, "41700000001"),
            "text_source_attr" | "source_attr_changed" | "source_attr_and_child" => {
                let id = if case == "source_attr_changed" {
                    "41700000001"
                } else {
                    SOURCE
                };
                let xml = text_xml.replace(
                    "<source sourcetype=\"6\">",
                    &format!("<source sourcetype=\"6\" sourceid=\"{id}\">"),
                );
                if case == "source_attr_and_child" {
                    xml
                } else {
                    xml.replace(&format!("<sourceid>{SOURCE}</sourceid>"), "")
                }
            }
            "source_type_changed" => text_xml.replace("sourcetype=\"6\"", "sourcetype=\"1\""),
            "source_duplicate" => {
                text_xml.replace("</source>", "</source><source sourcetype=\"6\"/>")
            }
            "time_changed" => text_xml.replace("1700000000", "1700000001"),
            "link_wrong_title" => link_xml.replace(
                "<title>Reviewed &lt;title&gt; &amp; 图</title>",
                "<title>unexpected</title>",
            ),
            "link_wrong_page_title" => link_xml.replace(
                "<pagetitle>Reviewed &lt;title&gt; &amp; 图</pagetitle>",
                "<pagetitle>unexpected</pagetitle>",
            ),
            "link_wrong_source_url" => link_xml.replace(
                &format!("<link>{XML_ADDRESS}</link>"),
                "<link>https://other.test/</link>",
            ),
            "link_wrong_clean_url" => link_xml.replace(
                &format!("<clean_url>{XML_ADDRESS}</clean_url>"),
                "<clean_url>https://other.test/</clean_url>",
            ),
            "link_duplicate_clean_url" => link_xml.replace(
                "</clean_url>",
                "</clean_url><clean_url>https://other.test/</clean_url>",
            ),
            _ if is_link => link_xml.clone(),
            _ => text_xml.clone(),
        };
        let ack = if case == "rejected" {
            p::bytes(1, &p::int32(1, -435))
        } else {
            p::message(&[p::bytes(1, &[8, 0]), p::uint(2, ID.into())]).unwrap()
        };
        let item = p::message(&[
            p::uint(1, u64::from(ID) + u64::from(case == "wrong_id")),
            p::uint(2, 0),
            p::bytes(3, content.as_bytes()),
            p::uint(4, u64::from(case == "deleted")),
            p::uint(6, if case == "no_sequence" { 0 } else { 2 }),
        ])
        .unwrap();
        let readback =
            p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &item)]).unwrap();
        // Queue both responses even when they should be unused so unexpected
        // calls are observable in the transport's captured paths.
        let recover_later = matches!(case, "text_different" | "link_wrong_clean_url");
        let mut replies = vec![
            Ok(synthetic_business_reply(&state, 401, b"", &ack)),
            Ok(synthetic_business_reply(&state, 402, b"", &readback)),
        ];
        if recover_later {
            let exact = if is_link { &link_xml } else { &text_xml };
            let item = p::message(&[
                p::uint(1, ID.into()),
                p::uint(2, 0),
                p::bytes(3, exact.as_bytes()),
                p::uint(6, 2),
            ])
            .unwrap();
            let readback =
                p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &item)]).unwrap();
            replies.push(Ok(synthetic_business_reply(&state, 402, b"", &readback)));
        }
        let (client, http, _, _) = scoped_fixture(replies, false);
        let operation = Arc::new(operation);
        let active = Arc::new(AtomicBool::new(true));
        let submit_active = active.clone();
        let result = client
            .favorite_register_inline_guarded(
                operation.clone(),
                move || {
                    anyhow::ensure!(case != "revoked_before_add", "review ended");
                    if case == "revoked_after_add" {
                        submit_active.store(false, Ordering::Release);
                    }
                    Ok(())
                },
                move || {
                    anyhow::ensure!(active.load(Ordering::Acquire), "review ended");
                    Ok(())
                },
            )
            .await;
        let expected_paths: &[&str] = match case {
            "rejected" => {
                assert_eq!(
                    result
                        .unwrap_err()
                        .downcast_ref::<crate::ServiceRejected>()
                        .unwrap()
                        .code,
                    -435
                );
                &[ADD]
            }
            "revoked_before_add" | "unsupported" => {
                assert!(result.is_err(), "{case}");
                &[]
            }
            "revoked_after_add" => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::AwaitingReadback { id: ID }
                );
                &[ADD]
            }
            "text" | "text_source_attr" | "link" => {
                assert_eq!(result.unwrap(), NoteRegistration::Confirmed { id: ID });
                &[ADD, GET]
            }
            _ => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::AwaitingReadback { id: ID },
                    "{case}"
                );
                if recover_later {
                    let recovered = client
                        .favorites_details_guarded(vec![ID], || Ok(()))
                        .await
                        .unwrap();
                    assert!(matches!(recovered.as_slice(), [detail] if
                        operation.matches_inline_readback(detail, ID, owner)));
                    &[ADD, GET, GET]
                } else {
                    &[ADD, GET]
                }
            }
        };
        assert_eq!(*http.seen_paths.lock().unwrap(), expected_paths, "{case}");
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), expected_paths.len(), "{case}");
        for (packet, cgi) in packets.iter().zip([401, 402, 402]) {
            let request = crate::business::split(packet).unwrap();
            assert_eq!(request.cgi, cgi);
            let raw =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&raw).unwrap();
            if cgi == 401 {
                assert_eq!(p::data(&fields, 2).unwrap(), SOURCE.as_bytes());
                assert_eq!(p::scalar(&fields, 3).unwrap(), if is_link { 5 } else { 1 });
                assert_eq!(p::scalar(&fields, 4).unwrap(), 6);
                assert_eq!(p::data(&fields, 5).unwrap(), SOURCE.as_bytes());
                let xml = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
                let document = roxmltree::Document::parse(xml).unwrap();
                let root = document.root_element();
                let source = child(root, "source");
                assert_eq!(source.attribute("sourcetype"), Some("6"));
                assert_eq!(child(source, "sourceid").text(), Some(SOURCE));
                assert_eq!(child(source, "fromusr").text(), Some(owner.as_str()));
                assert_eq!(child(source, "tousr").text(), Some(owner.as_str()));
                assert_eq!(child(source, "createtime").text(), Some("1700000000"));
                if is_link {
                    let web = child(root, "weburlitem");
                    assert_eq!(child(root, "title").text(), Some(TITLE));
                    assert_eq!(child(source, "link").text(), Some(ADDRESS));
                    assert_eq!(child(web, "pagetitle").text(), Some(TITLE));
                    assert_eq!(child(web, "clean_url").text(), Some(ADDRESS));
                } else {
                    assert_eq!(child(root, "desc").text(), Some(TEXT));
                }
                assert_eq!(
                    source.children().filter(|n| n.is_element()).count(),
                    if is_link { 5 } else { 4 }
                );
            } else {
                assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
                assert_eq!(p::data(&fields, 3).unwrap(), [ID as u8]);
            }
        }
    }
}

#[tokio::test]
async fn favorites_registration_retries_only_transient_readback_of_the_acknowledged_id() {
    use crate::favorites::{NoteRegistration, Write};
    use crate::transport::{
        HttpRequest, HttpResponse, HttpTransport, TransportError, TransportFuture,
    };

    struct ReadbackHttp {
        signed: ScriptedShortHttp,
        fail_read: Option<TransportError>,
    }
    impl HttpTransport for ReadbackHttp {
        fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
            let reply = self.signed.send(request);
            // Decode and record the actual signed request before modeling
            // loss of its response. Never synthesize the ID from test intent.
            if self.signed.seen_paths.lock().unwrap().len() == 2 {
                if let Some(error) = self.fail_read {
                    return Box::pin(async move { Err(error.into()) });
                }
            }
            reply
        }
    }

    const ID: u32 = 301;
    const CID: &str = "41700000000";
    const ADD: &str = "/cgi-bin/micromsg-bin/addfavitem";
    const GET: &str = "/cgi-bin/micromsg-bin/batchgetfavitem";
    const CREATED: u32 = 1_700_000_000;
    let state = client().export_account_state().unwrap();
    let xml = format!(concat!(
        "<favitem type=\"1\"><desc>Reviewed original</desc><source sourcetype=\"6\" sourceid=\"{cid}\">",
        "<fromusr>{owner}</fromusr><tousr>{owner}</tousr><createtime>{created}</createtime>",
        "</source></favitem>"
    ), cid=CID, owner=state.own_username, created=CREATED);
    let brief = |fields: &[Vec<u8>]| p::message(fields).unwrap();
    let base = p::bytes(1, &p::int32(1, 0));
    let add = brief(&[base.clone(), p::uint(2, ID.into())]);
    let empty = brief(&[base.clone(), p::uint(2, 0)]);
    let item = |id, desc: &str, flags| {
        brief(&[
            p::uint(1, id),
            p::uint(2, 0),
            p::bytes(3, desc.as_bytes()),
            p::uint(4, flags),
            p::uint(6, 1),
        ])
    };
    let full = |id, desc: &str, flags| {
        brief(&[
            base.clone(),
            p::uint(2, 1),
            p::bytes(3, &item(id, desc, flags)),
        ])
    };
    let good = full(ID.into(), &xml, 0);
    let reject_base = p::bytes(1, &p::int32(1, -435));

    for (first_add, first_read, second_read, fail_read, revoke, attempts, confirmed) in [
        (&add, &empty, &good, None, false, 3, true),
        (
            &add,
            &good,
            &good,
            Some(TransportError::Timeout),
            false,
            3,
            true,
        ),
        (
            &add,
            &good,
            &good,
            Some(TransportError::Disconnected),
            false,
            2,
            false,
        ),
        (&add, &empty, &empty, None, false, 3, false),
        (&add, &empty, &good, None, true, 2, false),
        (
            &add,
            &full(u64::from(ID + 1), &xml, 0),
            &good,
            None,
            false,
            2,
            false,
        ),
        (
            &add,
            &full(ID.into(), &xml.replace("Reviewed original", "Different"), 0),
            &good,
            None,
            false,
            2,
            false,
        ),
        (
            &add,
            &full(ID.into(), &xml, 1),
            &good,
            None,
            false,
            2,
            false,
        ),
        (&add, &reject_base, &good, None, false, 2, false),
        (&add, &base, &good, None, false, 2, false), // no explicit count
        (
            &add,
            &brief(&[base.clone(), p::uint(2, 0), p::uint(4, 0)]),
            &good,
            None,
            false,
            2,
            false,
        ),
        (
            &add,
            &brief(&[
                base.clone(),
                p::uint(2, 0),
                p::bytes(3, &item(ID.into(), &xml, 0)),
            ]),
            &good,
            None,
            false,
            2,
            false,
        ),
        (&reject_base, &empty, &good, None, false, 1, false),
        (&base, &empty, &good, None, false, 1, false), // no positive ID
    ] {
        let short = synthetic_short_session();
        let http = Arc::new(ReadbackHttp {
            signed: ScriptedShortHttp {
                session: short.clone(),
                responses: Mutex::new(
                    [
                        Ok(synthetic_business_reply(&state, 401, b"", first_add)),
                        Ok(synthetic_business_reply(&state, 402, b"", first_read)),
                        Ok(synthetic_business_reply(&state, 402, b"", second_read)),
                        Ok(synthetic_business_reply(&state, 402, b"", &good)),
                    ]
                    .into(),
                ),
                seen_paths: Mutex::new(vec![]),
                seen_packets: Mutex::new(vec![]),
            },
            fail_read,
        });
        let runner = crate::transport::ProtocolTransport::new(
            Arc::new(UnusedStreamTransport),
            http.clone(),
            Arc::new(MockClock(AtomicU64::new(100))),
        );
        let account = NativeClient::from_account_with_transport(
            state.clone(),
            NativeOptions::default(),
            runner,
        )
        .unwrap();
        let signing = account.owned_account().unwrap().short_link.clone();
        signing.put_at_ms(&state.long_host, short, 100);
        let host = state.long_host.clone();
        let reads = http.clone();
        let result = account
            .favorite_register_inline_guarded(
                Write::SaveText {
                    client_id: CID.into(),
                    text: "Reviewed original".into(),
                    created: CREATED,
                },
                || Ok(()),
                move || {
                    let completed = reads.signed.seen_paths.lock().unwrap().len();
                    ensure!(!revoke || completed < 2, "review ended");
                    // The real failed exchange invalidates the cached short
                    // link before returning. Model renewal only in the fixture;
                    // production must obtain its next authenticated session.
                    if completed == 2
                        && fail_read == Some(TransportError::Timeout)
                        && signing.get_at_ms(&host, 100).is_none()
                    {
                        signing.put_at_ms(&host, synthetic_short_session(), 100);
                    }
                    Ok(())
                },
            )
            .await;
        if attempts == 1 {
            assert!(result.is_err());
        } else {
            assert_eq!(
                result.unwrap(),
                if confirmed {
                    NoteRegistration::Confirmed { id: ID }
                } else {
                    NoteRegistration::AwaitingReadback { id: ID }
                }
            );
        }
        let expected = [ADD, GET, GET];
        assert_eq!(
            http.signed.seen_paths.lock().unwrap().as_slice(),
            &expected[..attempts]
        );
        assert_eq!(http.signed.responses.lock().unwrap().len(), 4 - attempts);
        let packets = http.signed.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), attempts);
        for (packet, cgi) in packets.iter().zip([401, 402, 402]) {
            let request = crate::business::split(packet).unwrap();
            assert_eq!(request.cgi, cgi);
            if cgi == 402 {
                let raw = crate::crypto::envelope_open(&request.payload, &state.request_key, b"")
                    .unwrap();
                let fields = p::decode(&raw).unwrap();
                assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
                assert_eq!(p::data(&fields, 3).unwrap(), p::varint(ID.into()));
            }
        }
    }
}

#[tokio::test]
async fn favorites_chat_media_registration_checks_native_source_and_both_receipts() {
    use crate::favorites::{
        FavoriteDirectChatMediaSource, MixedNoteMediaFormat, MixedNoteOriginalUpload,
        MixedNoteThumbnailUpload, NoteRegistration, UploadedFavoriteChatMedia,
    };
    const OWNER: &str = "wxid_verified_owner";
    const PEER: &str = "wxid_verified_peer";
    const MESSAGE: u64 = 4_321_234_567_890;
    const CREATED: u32 = 1_700_000_000;
    const CID: &str = "421700000000";
    const DATA: &str = "0123456789abcdef0123456789abcdef";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe1fixture original\xff\xd9";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDRfixture original";
    const MP4: &[u8] = b"\0\0\0\x10ftypisom\0\0\0\0";
    const THUMB: &[u8] = b"\xff\xd8\xff\xe0fixture thumbnail\xff\xd9";
    let mut state = client().export_account_state().unwrap();
    state.own_username = OWNER.into();
    let head_md5 = |bytes: &[u8]| {
        let mut padded = [0; 256];
        padded[..bytes.len()].copy_from_slice(bytes);
        hex::encode(crate::crypto::md5_array(&padded))
    };
    let fixture = |replies| {
        let short = synthetic_short_session();
        let http = Arc::new(ScriptedShortHttp {
            session: short.clone(),
            responses: Mutex::new(replies),
            seen_paths: Mutex::new(vec![]),
            seen_packets: Mutex::new(vec![]),
        });
        let transport = crate::transport::ProtocolTransport::new(
            Arc::new(UnusedStreamTransport),
            http.clone(),
            Arc::new(MockClock(AtomicU64::new(100))),
        );
        let client = NativeClient::from_account_with_transport_and_persistence(
            state.clone(),
            NativeOptions::default(),
            transport,
            Arc::new(RecordingPersistence {
                fail: AtomicBool::new(false),
                cookies: Mutex::new(vec![]),
            }),
        )
        .unwrap();
        client
            .owned_account()
            .unwrap()
            .short_link
            .put_at_ms("long.weixin.qq.com", short, 100);
        (client, http)
    };
    for case in [
        "inbound_jpeg",
        "inbound_png",
        "outbound_mp4",
        "wrong_source_type",
        "wrong_real",
        "wrong_message",
        "wrong_time",
        "wrong_data_source",
        "wrong_original",
        "wrong_thumb",
        "wrong_id",
        "zero_sequence",
        "rejected",
        "bad_ack",
        "before_scope_ends",
        "after_scope_ends",
    ] {
        let (outgoing, kind, format, ext, bytes) = match case {
            "outbound_mp4" => (true, 4u64, MixedNoteMediaFormat::Mp4, "mp4", MP4),
            "inbound_png" => (false, 2, MixedNoteMediaFormat::Png, "png", PNG),
            _ => (false, 2, MixedNoteMediaFormat::Jpeg, "jpg", JPEG),
        };
        let source =
            FavoriteDirectChatMediaSource::new(PEER.into(), outgoing, MESSAGE, CREATED).unwrap();
        assert!(source.matches_owner(OWNER));
        assert!(!source.matches_owner(PEER));
        assert!(!source.matches_owner("display alias"));
        let original_md5 = crate::crypto::md5_array(bytes);
        let thumb_md5 = crate::crypto::md5_array(THUMB);
        let asset = UploadedFavoriteChatMedia::bind(
            source,
            CID.into(),
            DATA.into(),
            MixedNoteOriginalUpload::from_completed_transfer(
                format,
                "resource.original".into(),
                [1; 16],
                original_md5,
                bytes.len() as u32,
                bytes,
            )
            .unwrap(),
            MixedNoteThumbnailUpload::from_completed_transfer(
                "resource.thumb".into(),
                [2; 16],
                thumb_md5,
                THUMB.len() as u32,
                THUMB,
            )
            .unwrap(),
        )
        .unwrap();
        let to = if outgoing { PEER } else { OWNER };
        let real = if outgoing { OWNER } else { PEER };
        let identity = format!("{to}#{MESSAGE}");
        let source = format!(
            "<source sourcetype=\"21\" sourceid=\"{identity}\"><fromusr>{PEER}</fromusr><tousr>{to}</tousr><realchatname>{real}</realchatname><msgid>{MESSAGE}</msgid><createtime>{CREATED}</createtime></source>"
        );
        let head = head_md5(bytes);
        let thumb_head = head_md5(THUMB);
        let original_md5 = hex::encode(original_md5);
        let thumb_md5 = hex::encode(thumb_md5);
        let media = format!(
            concat!(
                "<datalist><dataitem datatype=\"{kind}\" dataid=\"{data}\" datasourceid=\"{identity}\">",
                "<datafmt>{ext}</datafmt><thumbfullsize>{thumb_len}</thumbfullsize>",
                "<cdn_dataurl>resource.original</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<cdn_thumburl>resource.thumb</cdn_thumburl><cdn_thumbkey>{thumb_key}</cdn_thumbkey>",
                "<head256md5>{head}</head256md5><fullmd5>{full}</fullmd5>",
                "<thumbhead256md5>{thumb_head}</thumbhead256md5><thumbfullmd5>{thumb_full}</thumbfullmd5>",
                "<fullsize>{len}</fullsize></dataitem></datalist>"
            ),
            kind = kind, data = DATA, identity = identity, ext = ext, thumb_len = THUMB.len(),
            key = "01".repeat(16), thumb_key = "02".repeat(16), head = head,
            full = original_md5, thumb_head = thumb_head, thumb_full = thumb_md5, len = bytes.len(),
        );
        let encoded_xml = format!("<favitem type=\"{kind}\"><ctrlflag>0</ctrlflag><version>0</version>{source}{media}</favitem>");
        let xml = match case {
            "wrong_source_type" => encoded_xml.replace("sourcetype=\"21", "sourcetype=\"6"),
            "wrong_real" => encoded_xml.replace(
                &format!("<realchatname>{real}"),
                "<realchatname>wxid_replaced",
            ),
            "wrong_message" => encoded_xml.replace(&format!("<msgid>{MESSAGE}"), "<msgid>123"),
            "wrong_time" => encoded_xml.replace("<createtime>1700000000", "<createtime>1700000001"),
            "wrong_data_source" => encoded_xml.replace("datasourceid=\"", "ignoredsourceid=\""),
            "wrong_original" => encoded_xml.replace(">resource.original", ">different.original"),
            "wrong_thumb" => encoded_xml.replace(&thumb_md5, &"03".repeat(16)),
            _ => encoded_xml.clone(),
        };
        let add = match case {
            "rejected" => p::bytes(1, &p::int32(1, -435)),
            "bad_ack" => p::bytes(1, &[8, 0]),
            _ => p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 47)]).unwrap(),
        };
        let detail = p::message(&[
            p::uint(1, if case == "wrong_id" { 99 } else { 47 }),
            p::uint(2, 0),
            p::bytes(3, xml.as_bytes()),
            p::uint(6, if case == "zero_sequence" { 0 } else { 5 }),
        ])
        .unwrap();
        let get = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &detail)]).unwrap();
        let (client, http) = fixture(
            [
                Ok(synthetic_business_reply(&state, 401, b"", &add)),
                Ok(synthetic_business_reply(&state, 402, b"", &get)),
            ]
            .into(),
        );
        let active = Arc::new(AtomicBool::new(true));
        let pin = active.clone();
        let result = client
            .favorite_register_uploaded_chat_media_guarded(
                asset,
                move || {
                    anyhow::ensure!(case != "before_scope_ends", "review ended");
                    if case == "after_scope_ends" {
                        pin.store(false, Ordering::Release);
                    }
                    Ok(())
                },
                move || {
                    anyhow::ensure!(active.load(Ordering::Acquire), "review ended");
                    Ok(())
                },
            )
            .await;
        let expected = match case {
            "before_scope_ends" => {
                assert!(result.is_err());
                0
            }
            "rejected" => {
                assert_eq!(
                    crate::ServiceRejected::find(&result.unwrap_err())
                        .unwrap()
                        .code,
                    -435
                );
                1
            }
            "bad_ack" => {
                assert!(result.is_err());
                1
            }
            "after_scope_ends" => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::AwaitingReadback { id: 47 }
                );
                1
            }
            "inbound_jpeg" | "inbound_png" | "outbound_mp4" => {
                assert_eq!(result.unwrap(), NoteRegistration::Confirmed { id: 47 });
                2
            }
            _ => {
                assert_eq!(
                    result.unwrap(),
                    NoteRegistration::AwaitingReadback { id: 47 },
                    "{case}"
                );
                2
            }
        };
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), expected, "{case}");
        assert_eq!(http.responses.lock().unwrap().len(), 2 - expected, "{case}");
        for (packet, cgi) in packets.iter().zip([401, 402]) {
            let envelope = crate::business::split(packet).unwrap();
            assert_eq!(envelope.cgi, cgi);
            let plain =
                crate::crypto::envelope_open(&envelope.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&plain).unwrap();
            if cgi == 401 {
                assert_eq!(fields.len(), 6);
                assert_eq!(p::data(&fields, 2).unwrap(), CID.as_bytes());
                assert_eq!(p::scalar(&fields, 3).unwrap(), kind);
                assert_eq!(p::scalar(&fields, 4).unwrap(), 21);
                assert_eq!(p::data(&fields, 5).unwrap(), identity.as_bytes());
                assert_eq!(p::data(&fields, 6).unwrap(), encoded_xml.as_bytes());
            } else {
                assert_eq!(p::scalar(&fields, 2).unwrap(), 1);
                assert_eq!(p::data(&fields, 3).unwrap(), [47]);
            }
        }
    }
    for bad in [
        "alias",
        "wxid_",
        "wxid_room@chatroom",
        "wxid_bad#delimiter",
        "filehelper",
        "gh_official",
    ] {
        assert!(FavoriteDirectChatMediaSource::new(bad.into(), false, MESSAGE, CREATED).is_err());
    }
}

#[tokio::test]
async fn favorites_note_registration_adds_once_then_reads_only_acknowledged_id() {
    use crate::favorites::{
        NoteDocumentUpload, NoteRegistration, TextNoteDocument, UploadedTextNote,
    };
    let starting = client().export_account_state().unwrap();
    let source = "11111111111111111111111111111111";
    let body = "22222222222222222222222222222222";
    let summary = "33333333333333333333333333333333";
    let doc = TextNoteDocument::new("title", &["text".into()]).unwrap();
    let size = doc.html().len() as u32;
    let md5 = crate::crypto::md5_array(doc.html());
    let note = || {
        UploadedTextNote::bind(
            &doc,
            NoteDocumentUpload::from_completed_transfer(
                "trusted.locator".into(),
                [1; 16],
                md5,
                size,
            )
            .unwrap(),
            "41700000000".into(),
            source.into(),
            body.into(),
            summary.into(),
            1_700_000_000,
        )
        .unwrap()
    };
    for matching in [true, false] {
        let locator = if matching {
            "trusted.locator"
        } else {
            "another.locator"
        };
        let content = format!(
            r#"<favitem type="18"><source sourcetype="6" sourceid="{source}"><fromusr>{}</fromusr></source><datalist><dataitem datatype="8" dataid="{body}" htmlid="WeNoteHtmlFile"><datafmt>.htm</datafmt><cdn_dataurl>{locator}</cdn_dataurl><cdn_datakey>01010101010101010101010101010101</cdn_datakey><fullmd5>{}</fullmd5><fullsize>{size}</fullsize></dataitem></datalist></favitem>"#,
            starting.own_username,
            hex::encode(md5)
        );
        let add_ack = [10, 2, 8, 0, 16, 42];
        let item = p::message(&[
            p::uint(1, 42),
            p::uint(2, 0),
            p::bytes(3, content.as_bytes()),
            p::uint(6, 1),
        ])
        .unwrap();
        let reply = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &item)]).unwrap();
        let (client, http, _, _) = scoped_fixture(
            vec![
                Ok(synthetic_business_reply(&starting, 401, b"", &add_ack)),
                Ok(synthetic_business_reply(&starting, 402, b"", &reply)),
            ],
            false,
        );
        let result = client
            .favorite_register_uploaded_text_note_guarded(note(), || Ok(()))
            .await
            .unwrap();
        assert_eq!(
            result,
            if matching {
                NoteRegistration::Confirmed { id: 42 }
            } else {
                NoteRegistration::AwaitingReadback { id: 42 }
            }
        );
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            [
                "/cgi-bin/micromsg-bin/addfavitem",
                "/cgi-bin/micromsg-bin/batchgetfavitem"
            ]
        );
        let packets = http.seen_packets.lock().unwrap();
        let request = crate::business::split(&packets[1]).unwrap();
        let bytes =
            crate::crypto::envelope_open(&request.payload, &starting.request_key, b"").unwrap();
        assert_eq!(p::data(&p::decode(&bytes).unwrap(), 3).unwrap(), [42]);
    }
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorite_register_uploaded_text_note_guarded(note(), || anyhow::bail!("revoked"))
        .await
        .is_err());
    assert!(http.seen_packets.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_mixed_registration_never_repeats_add_and_requires_both_media_receipts_in_readback(
) {
    use crate::favorites::{
        MixedNoteBlock, MixedNoteDocument, MixedNoteMediaFormat, MixedNoteOriginalUpload,
        MixedNoteThumbnailUpload, NoteDocumentUpload, NoteRegistration, UploadedMixedNote,
        UploadedMixedNoteAttachment,
    };
    let state = client().export_account_state().unwrap();
    let doc = MixedNoteDocument::new(
        "Mixed fixture",
        &[
            MixedNoteBlock::Text("before".into()),
            MixedNoteBlock::Image,
            MixedNoteBlock::Text("after".into()),
        ],
    )
    .unwrap();
    let original = b"\xff\xd8\xff\xe0opaque fixture\xff\xd9";
    let thumb = b"\xff\xd8\xff\xe0other fixture\xff\xd9";
    let note = || {
        let attachment = UploadedMixedNoteAttachment::bind(
            &doc.media()[0],
            "4".repeat(32),
            MixedNoteOriginalUpload::from_completed_transfer(
                MixedNoteMediaFormat::Jpeg,
                "original.id".into(),
                [3; 16],
                crate::crypto::md5_array(original),
                original.len() as u32,
                original,
            )
            .unwrap(),
            MixedNoteThumbnailUpload::from_completed_transfer(
                "thumb.id".into(),
                [4; 16],
                crate::crypto::md5_array(thumb),
                thumb.len() as u32,
                thumb,
            )
            .unwrap(),
        )
        .unwrap();
        UploadedMixedNote::bind(
            &doc,
            NoteDocumentUpload::from_completed_transfer(
                "html.id".into(),
                [2; 16],
                crate::crypto::md5_array(doc.html()),
                doc.html().len() as u32,
            )
            .unwrap(),
            vec![attachment],
            crate::favorites::MixedNoteIdentity {
                client_id: "41700000000".into(),
                source_id: "1".repeat(32),
                body_id: "2".repeat(32),
                summary_id: "3".repeat(32),
                created: 1_700_000_000,
            },
        )
        .unwrap()
    };
    let request = note()
        .encode_registration(p::bytes(1, b"fixture"), &state.own_username)
        .unwrap();
    let fields = p::decode(&request).unwrap();
    let xml = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
    for replacing in [false, true] {
        let raw = if replacing {
            xml.replace("thumb.id", "wrong.id")
        } else {
            xml.to_owned()
        };
        let add = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 42)]).unwrap();
        let entry = p::message(&[
            p::uint(1, 42),
            p::uint(2, 0),
            p::bytes(3, raw.as_bytes()),
            p::uint(6, 1),
        ])
        .unwrap();
        let get = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &entry)]).unwrap();
        let (client, http, _, _) = scoped_fixture(
            vec![
                Ok(synthetic_business_reply(&state, 401, b"", &add)),
                Ok(synthetic_business_reply(&state, 402, b"", &get)),
            ],
            false,
        );
        assert_eq!(
            client
                .favorite_register_uploaded_mixed_note_guarded(note(), || Ok(()))
                .await
                .unwrap(),
            if replacing {
                NoteRegistration::AwaitingReadback { id: 42 }
            } else {
                NoteRegistration::Confirmed { id: 42 }
            }
        );
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            [
                "/cgi-bin/micromsg-bin/addfavitem",
                "/cgi-bin/micromsg-bin/batchgetfavitem"
            ]
        );
    }
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorite_register_uploaded_mixed_note_guarded(note(), || anyhow::bail!("revoked"))
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}
