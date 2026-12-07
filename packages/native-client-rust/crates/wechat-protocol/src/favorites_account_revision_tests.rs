#![allow(clippy::too_many_lines)]

use super::*;
use crate::protobuf as p;

#[tokio::test]
async fn favorites_structured_note_posts_once_and_reads_back_the_acknowledged_id() {
    use crate::favorites::{
        MixedNoteBlock, MixedNoteDocument, NoteDocumentUpload, NoteRegistration, UploadedMixedNote,
    };
    let state = client().export_account_state().unwrap();
    let document = MixedNoteDocument::new(
        "",
        &[
            MixedNoteBlock::Todo {
                text: "验收 & ready".into(),
                checked: true,
            },
            MixedNoteBlock::Divider,
        ],
    )
    .unwrap();
    let expected = concat!(
        "<html><head><meta charset=\"utf-8\"></head><body>",
        "<wn-todo checked=\"1\">验收 &amp; ready</wn-todo><hr/></body></html>",
    );
    assert_eq!(document.html(), expected.as_bytes());
    let digest = crate::crypto::md5_array(expected.as_bytes());
    let mut head = [0; 256];
    head[..expected.len()].copy_from_slice(expected.as_bytes());
    let source = "1".repeat(32);
    let body = "2".repeat(32);
    let summary = "3".repeat(32);
    let xml = format!(
        concat!(
            "<favitem type=\"18\"><desc>验收 &amp; ready</desc>",
            "<source sourcetype=\"6\" sourceid=\"{source}\"><fromusr>{owner}</fromusr>",
            "<createtime>1700000000</createtime></source>",
            "<datalist><dataitem datatype=\"8\" dataid=\"{body}\" htmlid=\"WeNoteHtmlFile\">",
            "<datafmt>htm</datafmt><cdn_dataurl>structured.fixture</cdn_dataurl>",
            "<cdn_datakey>06060606060606060606060606060606</cdn_datakey><fullmd5>{md5}</fullmd5>",
            "<head256md5>{head256}</head256md5><fullsize>{size}</fullsize></dataitem>",
            "<dataitem datatype=\"1\" dataid=\"{summary}\" htmlid=\"-1\">",
            "<datadesc>验收 &amp; ready</datadesc></dataitem></datalist></favitem>"
        ),
        source = source,
        body = body,
        summary = summary,
        owner = state.own_username,
        md5 = hex::encode(digest),
        head256 = hex::encode(crate::crypto::md5_array(&head)),
        size = expected.len(),
    );
    for conflicting in [false, true] {
        let note = UploadedMixedNote::bind(
            &document,
            NoteDocumentUpload::from_completed_transfer(
                "structured.fixture".into(),
                [6; 16],
                digest,
                expected.len() as u32,
            )
            .unwrap(),
            Vec::new(),
            crate::favorites::MixedNoteIdentity {
                client_id: "41700000000".into(),
                source_id: source.clone(),
                body_id: body.clone(),
                summary_id: summary.clone(),
                created: 1_700_000_000,
            },
        )
        .unwrap();
        let content = if conflicting {
            xml.replace("验收 &amp; ready", "another topic")
        } else {
            xml.clone()
        };
        let add = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 42)]).unwrap();
        let entry = p::message(&[
            p::uint(1, 42),
            p::uint(2, 0),
            p::bytes(3, content.as_bytes()),
            p::uint(6, 1),
        ])
        .unwrap();
        let get = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &entry)]).unwrap();
        let mut replies = vec![
            Ok(synthetic_business_reply(&state, 401, b"", &add)),
            Ok(synthetic_business_reply(&state, 402, b"", &get)),
        ];
        let note = std::sync::Arc::new(note);
        if conflicting {
            let exact = p::message(&[
                p::uint(1, 42),
                p::uint(2, 0),
                p::bytes(3, xml.as_bytes()),
                p::uint(6, 1),
            ])
            .unwrap();
            let get =
                p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 1), p::bytes(3, &exact)]).unwrap();
            replies.push(Ok(synthetic_business_reply(&state, 402, b"", &get)));
        }
        let (client, http, _, _) = scoped_fixture(replies, false);
        assert_eq!(
            client
                .favorite_register_uploaded_mixed_note_guarded(note.clone(), || Ok(()))
                .await
                .unwrap(),
            if conflicting {
                NoteRegistration::AwaitingReadback { id: 42 }
            } else {
                NoteRegistration::Confirmed { id: 42 }
            }
        );
        let mut paths = vec![
            "/cgi-bin/micromsg-bin/addfavitem",
            "/cgi-bin/micromsg-bin/batchgetfavitem",
        ];
        if conflicting {
            let recovered = client
                .favorites_details_guarded(vec![42], || Ok(()))
                .await
                .unwrap();
            assert!(matches!(recovered.as_slice(), [detail] if
                note.matches_readback(detail, 42, &state.own_username)));
            paths.push("/cgi-bin/micromsg-bin/batchgetfavitem");
        }
        assert_eq!(*http.seen_paths.lock().unwrap(), paths);
        let packets = http.seen_packets.lock().unwrap();
        for (index, packet) in packets.iter().enumerate() {
            let request = crate::business::split(packet).unwrap();
            let plain =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&plain).unwrap();
            if index == 0 {
                let raw = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
                assert_eq!(raw.matches("<dataitem ").count(), 2);
                assert!(raw.contains("<desc>验收 &amp; ready</desc>"));
                assert!(raw.contains("structured.fixture"));
                assert!(!raw.contains("wn-todo") && !raw.contains("thumbnail"));
            } else {
                assert_eq!(p::data(&fields, 3).unwrap(), [42]);
            }
        }
    }
}

#[tokio::test]
async fn favorites_location_only_note_registers_without_a_separate_asset_upload() {
    use crate::favorites::{
        Detail, FavoriteNoteLocation, MixedNoteBlock, MixedNoteDocument, NoteDocumentUpload,
        NoteRegistration, UploadedMixedNote,
    };
    let state = client().export_account_state().unwrap();
    let owner = &state.own_username;
    let prior = Detail {
        id: 11,
        sequence: 17,
        updated: 1_699_000_000,
        deleted: false,
        content: format!(
            concat!(
                "<favitem type='6'><source><fromusr>{owner}</fromusr></source>",
                "<datatitle>Picked &amp; reviewed</datatitle>",
                "<locitem><lng>103.820</lng><lat>1.30</lat><scale>15</scale>",
                "<label>Market &amp; Street</label><poiname>会合处</poiname>",
                "<poiid>poi.fixture</poiid></locitem></favitem>"
            ),
            owner = owner,
        )
        .into_bytes(),
    };
    let location = FavoriteNoteLocation::from_favorite_detail(&prior).unwrap();
    let document = MixedNoteDocument::new("", &[MixedNoteBlock::Location(location)]).unwrap();
    const HTML: &str = concat!(
        "<html><head><meta charset=\"utf-8\"></head><body>",
        "<object data-type=\"6\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>",
        "</body></html>"
    );
    const LOCATION_ID: &str = "4d23bd4f6ad75a3191c79fde660bc96a";
    const LOCATION_XML: &str = concat!(
        "<dataitem datatype=\"6\" dataid=\"4d23bd4f6ad75a3191c79fde660bc96a\" htmlid=\"WeNote_1\">",
        "<datatitle>Picked &amp; reviewed</datatitle>",
        "<locitem><lng>103.820</lng><lat>1.30</lat><scale>15</scale>",
        "<label>Market &amp; Street</label><poiname>会合处</poiname>",
        "<poiid>poi.fixture</poiid></locitem></dataitem>"
    );
    assert_eq!(document.html(), HTML.as_bytes());
    assert!(document.media().is_empty());
    let digest = crate::crypto::md5_array(HTML.as_bytes());
    let mut head = [0; 256];
    head[..HTML.len()].copy_from_slice(HTML.as_bytes());
    let source_id = "1".repeat(32);
    let body_id = "2".repeat(32);
    assert_ne!(LOCATION_ID, source_id);
    assert_ne!(LOCATION_ID, body_id);
    let bind = || {
        UploadedMixedNote::bind(
            &document,
            NoteDocumentUpload::from_completed_transfer(
                "location-note-body.fixture".into(),
                [5; 16],
                digest,
                HTML.len() as u32,
            )
            .unwrap(),
            Vec::new(),
            crate::favorites::MixedNoteIdentity {
                client_id: "41700000000".into(),
                source_id: source_id.clone(),
                body_id: body_id.clone(),
                summary_id: String::new(),
                created: 1_700_000_000,
            },
        )
        .unwrap()
    };
    let body_xml = format!(
        concat!(
            "<dataitem datatype=\"8\" dataid=\"{body}\" htmlid=\"WeNoteHtmlFile\">",
            "<datafmt>htm</datafmt><cdn_dataurl>location-note-body.fixture</cdn_dataurl>",
            "<cdn_datakey>05050505050505050505050505050505</cdn_datakey><fullmd5>{md5}</fullmd5>",
            "<head256md5>{head256}</head256md5><fullsize>{size}</fullsize></dataitem>"
        ),
        body = body_id,
        md5 = hex::encode(digest),
        head256 = hex::encode(crate::crypto::md5_array(&head)),
        size = HTML.len(),
    );
    let expected = format!(
        concat!(
            "<favitem type=\"18\"><source sourcetype=\"6\" sourceid=\"{source}\">",
            "<fromusr>{owner}</fromusr><createtime>1700000000</createtime></source>",
            "<datalist>{body}{location}</datalist></favitem>"
        ),
        source = source_id,
        owner = owner,
        body = body_xml,
        location = LOCATION_XML,
    );
    for replacement in [
        None,
        Some(("<scale>15</scale>", "<scale>16</scale>")),
        Some(("<scale>15</scale>", "<scale>15.0</scale>")),
        Some((
            "<poiname>会合处</poiname>",
            "<poiname>other point</poiname>",
        )),
        Some((LOCATION_ID, "5ed5c00d234501234501234501234501")),
    ] {
        let returned = match replacement {
            Some((old, new)) => {
                assert!(expected.contains(old));
                expected.replace(old, new)
            }
            None => expected.clone(),
        };
        let add = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 42)]).unwrap();
        let entry = p::message(&[
            p::uint(1, 42),
            p::uint(2, 0),
            p::bytes(3, returned.as_bytes()),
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
                .favorite_register_uploaded_mixed_note_guarded(bind(), || Ok(()))
                .await
                .unwrap(),
            if replacement.is_none() {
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
        assert_eq!(packets.len(), 2);
        for (packet, cgi) in packets.iter().zip([401, 402]) {
            let request = crate::business::split(packet).unwrap();
            assert_eq!(request.cgi, cgi);
            let plain =
                crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
            let fields = p::decode(&plain).unwrap();
            if cgi == 401 {
                let raw = std::str::from_utf8(p::data(&fields, 6).unwrap()).unwrap();
                assert!(raw.contains(LOCATION_XML));
                assert!(raw.contains(&format!("<fromusr>{owner}</fromusr>")));
                assert_eq!(raw.matches("<dataitem ").count(), 2);
                assert_eq!(raw.matches("<cdn_dataurl>").count(), 1);
                assert_eq!(raw.matches("<cdn_datakey>").count(), 1);
                assert_eq!(raw.matches("<fullsize>").count(), 1);
                assert!(raw.contains("location-note-body.fixture"));
                assert!(!raw.contains("<desc>") && !raw.contains("<datadesc>"));
                assert!(!raw.contains("thumbnail") && !raw.contains("cdn_thumb"));
            } else {
                assert_eq!(p::data(&fields, 3).unwrap(), [42]);
            }
        }
    }
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorite_register_uploaded_mixed_note_guarded(bind(), || anyhow::bail!("revoked"))
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
    assert!(http.seen_packets.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_upload_profile_reads_only_bound_bootstrap_and_redacts_advanced_rules() {
    let initial = client().export_account_state().unwrap();
    let endpoint = p::bytes(1, b"8.8.8.8");
    let credential = p::buffer(b"fixture-credential-not-for-output");
    let group = p::message(&[
        p::uint(1, 7),
        p::uint(2, u64::from(initial.uin)),
        p::bytes(6, &endpoint),
        p::bytes(8, &credential),
    ])
    .unwrap();
    let table = |uin, rules: &[(u32, u32, u32, bool)]| {
        let mut rows = vec![p::uint(1, 7), p::uint(2, uin), p::bytes(7, &p::uint(1, 91))];
        rows.extend(rules.iter().map(|&(protocol, operation, id, extra)| {
            let mut row = vec![
                p::uint(1, 1),
                p::uint(2, u64::from(protocol)),
                p::uint(3, 10),
                p::uint(4, 10001),
                p::uint(5, u64::from(operation)),
                p::uint(6, u64::from(id)),
            ];
            if extra {
                row.push(p::uint(9, 1));
            }
            p::bytes(8, &p::message(&row).unwrap())
        }));
        p::buffer(&p::message(&rows).unwrap())
    };
    let fixtures = [
        (
            table(initial.uin.into(), &[(2, 1, 91, false)]),
            None,
            (true, false, false),
        ),
        (
            table(initial.uin.into(), &[(2, 2, 91, false)]),
            Some(table(567, &[(2, 1, 91, false), (8, 1, 91, false)])),
            (false, true, true),
        ),
        (
            table(initial.uin.into(), &[(2, 1, 87, false), (2, 1, 91, true)]),
            None,
            (false, false, true),
        ),
        (
            table(initial.uin.into(), &[(2, 1, 91, false), (2, 1, 91, false)]),
            None,
            (true, false, true),
        ),
    ];
    for (normal, safe, expected) in fixtures {
        let mut fields = vec![
            p::bytes(1, &[8, 0]),
            p::bytes(2, &group),
            p::bytes(5, &normal),
        ];
        if let Some(safe) = safe {
            fields.push(p::bytes(6, &safe));
        }
        let reply = p::message(&fields).unwrap();
        let (client, http, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&initial, 379, b"", &reply))],
            false,
        );
        let profile = client
            .favorite_upload_profile_guarded(|| Ok(()))
            .await
            .unwrap();
        assert_eq!(
            (
                profile.normal_candidate,
                profile.safe_candidate,
                profile.additional_configuration
            ),
            expected
        );
        assert!(!format!("{profile:?}").contains("credential"));
        assert!(!profile.safe_html_route_admitted);
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            ["/cgi-bin/micromsg-bin/getcdndns"]
        );
    }
    let bad = table(u64::from(initial.uin) + 1, &[(2, 1, 91, false)]);
    let reply =
        p::message(&[p::bytes(1, &[8, 0]), p::bytes(2, &group), p::bytes(5, &bad)]).unwrap();
    let (client, _, _, _) = scoped_fixture(
        vec![Ok(synthetic_business_reply(&initial, 379, b"", &reply))],
        false,
    );
    assert!(client
        .favorite_upload_profile_guarded(|| Ok(()))
        .await
        .is_err());
    let (client, http, _, _) = scoped_fixture(vec![], false);
    assert!(client
        .favorite_upload_profile_guarded(|| anyhow::bail!("revoked"))
        .await
        .is_err());
    assert!(http.seen_paths.lock().unwrap().is_empty());
}

#[tokio::test]
async fn favorites_safe_route_uses_safe_credentials_signed_priority_and_explicit_tls() {
    let initial = client().export_account_state().unwrap();
    let group = |uin: u64| {
        p::message(&[
            p::uint(1, 7),
            p::uint(2, uin),
            p::bytes(8, &p::buffer(b"group-fixture")),
        ])
        .unwrap()
    };
    let ip = |number: u32, bytes: [u8; 4]| p::uint(number, u64::from(u32::from_le_bytes(bytes)));
    let config = |id: u32, tls: bool, mode: &str| {
        let mut fields = vec![
            p::uint(1, u64::from(id)),
            p::uint(2, 507 + u64::from(id)),
            ip(
                3,
                if mode == "private" {
                    [192, 168, 1, 10]
                } else {
                    [1, 1, 1, 1]
                },
            ),
            ip(
                3,
                if mode == "repeated-slots" {
                    [1, 1, 1, 1]
                } else {
                    [8, 8, 8, 8]
                },
            ),
            ip(6, [9, 9, 9, 9]),
            ip(6, [1, 0, 0, 1]),
            p::uint(7, 443),
            p::bytes(8, &id.to_be_bytes()),
        ];
        match mode {
            "repeated-slots" => {
                fields.extend([ip(3, [127, 0, 0, 1]), ip(6, [0, 0, 0, 0])]);
                for tag in [17, 18, 101, 102] {
                    fields.push(p::bytes(tag, b""));
                }
            }
            "resource-host" => fields.push(p::bytes(17, b"unverified.invalid")),
            "resource-unknown" => fields.push(p::bytes(97, b"")),
            "resource-wrong-wire" => fields.push(p::uint(18, 0)),
            "too-many-slots" => fields.extend(std::iter::repeat_n(ip(3, [8, 8, 8, 8]), 31)),
            "short-zone" => {
                fields.remove(5);
            }
            "no-front-id" => {
                fields.remove(1);
            }
            "no-front-auth" => {
                fields.pop();
            }
            _ => {}
        }
        if tls {
            fields.push(p::uint(21, 1));
        }
        // The SDK skips these two slots. Exercise both successful HTML/video
        // selection and failure cases with the same opaque data present.
        if id == 2 {
            fields.extend([
                p::uint(19, 1),
                p::bytes(19, b"untrusted.invalid"),
                p::bytes(20, b"not-a-credential"),
            ]);
        }
        if mode == "truncated-resource-field" {
            let mut incomplete = p::bytes(19, b"ab");
            incomplete.pop();
            fields.push(incomplete);
        }
        p::bytes(7, &p::message(&fields).unwrap())
    };
    let rule = |priority: i32, id: u32, protocol: u32, app: u32, filetype: u64| {
        let mut parts = vec![
            p::uint(1, priority as i64 as u64),
            p::uint(2, u64::from(protocol)),
        ];
        if app != 0 {
            parts.push(p::uint(3, u64::from(app)));
        }
        parts.extend([
            p::uint(4, filetype),
            p::uint(5, 1),
            p::uint(6, u64::from(id)),
        ]);
        p::bytes(8, &p::message(&parts).unwrap())
    };
    let reply = |mode| {
        let sni_row = |protocol, name: &[u8]| {
            p::bytes(
                18,
                &p::message(&[p::uint(1, protocol), p::bytes(2, name)]).unwrap(),
            )
        };
        let ipv6 = p::bytes(
            10,
            &p::message(&[
                // The same ID as the selected IPv4 row, with different endpoints
                // and material, must not override or supply the IPv4 route.
                p::uint(1, 2),
                p::uint(2, 999),
                p::bytes(3, b"2001:db8::1234"),
                p::bytes(6, b"2001:db8::5678"),
                p::bytes(8, b"synthetic-ipv6-credential"),
                p::uint(21, 1),
            ])
            .unwrap(),
        );
        let mut rows = vec![
            p::uint(1, 7),
            p::uint(2, if mode == "wrong-uin" { 124 } else { 123 }),
            if mode == "bad-address-report" {
                p::bytes(9, b"fixture.invalid")
            } else {
                ip(9, [192, 168, 1, 10]) // observational only, never dialed
            },
            config(1, true, ""),
            config(2, !matches!(mode, "cleartext" | "ipv6-cleartext"), mode),
            rule(1, 1, 2, 10, 10001),
            rule(
                -1,
                2,
                match mode {
                    "other-protocol" => 8,
                    "unspecified-protocol" => 0,
                    _ => 2,
                },
                0,
                10001,
            ),
        ];
        if mode == "ambiguous" {
            rows.push(rule(-1, 1, 2, 10, 10001));
        }
        if matches!(
            mode,
            "explicit-video"
                | "ipv6-explicit-video"
                | "combined-storage-profile"
                | "wildcard-video"
        ) {
            rows.push(rule(
                -2,
                1,
                2,
                10,
                if mode == "wildcard-video" { 0 } else { 10002 },
            ));
        }
        if matches!(mode, "invalid-video-winner" | "tied-video") {
            rows.push(rule(-2, 1, 2, 10, 10002));
            if mode == "invalid-video-winner" {
                rows.push(config(3, false, ""));
                rows.push(rule(-3, 3, 2, 10, 0));
            } else {
                rows.push(rule(-2, 2, 2, 10, 0));
            }
        }
        if mode == "extra" {
            rows.push(p::bytes(13, b"extension-not-supported"));
        }
        if mode == "dial-context" {
            rows.push(p::bytes(11, b"override-not-supported"));
        }
        match mode {
            "combined-storage-profile" => {
                rows.extend([
                    ipv6,
                    p::uint(14, 1),
                    p::bytes(15, b"\x00download-metadata"),
                    sni_row(2, b"SH1.CDN.Weixin.QQ.COM."),
                    sni_row(509, b"unused.example.invalid"),
                ]);
            }
            "unrelated-sni" => rows.push(sni_row(8, b"unused.example.invalid")),
            "unapproved-sni" => rows.push(sni_row(2, b"wxapp.tc.qq.com.example.invalid")),
            "wrong-sni-wire" => rows.push(p::uint(18, 1)),
            "duplicate-sni" => rows.extend([
                sni_row(2, b"superseded.example.invalid"),
                sni_row(2, b"sni.wxapp.tc.qq.com"),
            ]),
            "sni-last-unapproved" => rows.extend([
                sni_row(2, b"sni.wxapp.tc.qq.com"),
                sni_row(2, b"marscdnbypass-wxapp.tc.qq.com"),
            ]),
            "sni-optional-extensions" => rows.push(p::bytes(
                18,
                &p::message(&[
                    p::bytes(1, b"unknown-wire"),
                    p::uint(1, 2),
                    p::bytes(2, b"edge.cdn.wechat.com"),
                    p::uint(2, 0),
                    p::uint(30, 1),
                ])
                .unwrap(),
            )),
            "sni-empty-override" => rows.push(sni_row(2, b"")),
            "sni-malformed-row" => rows.push(p::bytes(18, &[0x80])),
            "ipv6-coexists" | "ipv6-cleartext" | "ipv6-explicit-video" | "ipv6-with-extension" => {
                rows.push(ipv6);
                if mode == "ipv6-with-extension" {
                    rows.push(p::bytes(13, b"extension-not-supported"));
                }
            }
            "ipv6-only" => {
                rows = vec![
                    p::uint(1, 7),
                    p::uint(2, 123),
                    rule(-1, 2, 2, 10, 10001),
                    ipv6,
                ];
            }
            "ipv6-invalid-row" => rows.push(p::bytes(10, &[0x80])),
            "ipv6-invalid-wire" => rows.push(p::uint(10, 0)),
            "ipv6-row-budget" => rows.extend(std::iter::repeat_n(ipv6, 65)),
            "ipv6-flag-true" => rows.extend([ipv6, p::uint(14, 1)]),
            "route-flag-false" => rows.push(p::uint(14, 0)),
            "route-flag-noncanonical" => rows.push(p::uint(14, 2)),
            "route-flag-invalid-wire" => rows.push(p::bytes(14, b"")),
            "route-flag-duplicate" => rows.extend([p::uint(14, 0), p::uint(14, 1)]),
            "empty-dial-context" => rows.push(p::bytes(15, b"")),
            "safe-download-reserve" => rows.push(p::bytes(15, b"\x00download-metadata")),
            "safe-reserve-other-wire" => rows.push(p::uint(15, 0)),
            "safe-reserve-duplicate" => rows.extend([p::bytes(15, b""), p::bytes(15, b"opaque")]),
            _ => {}
        }
        let table = p::buffer(&p::message(&rows).unwrap());
        let mut fields = vec![
            p::bytes(1, &[8, 0]),
            p::bytes(2, &group(u64::from(initial.uin))),
        ];
        if mode != "no-safe-group" {
            fields.push(p::bytes(7, &group(123)));
        }
        if matches!(
            mode,
            "inherited-dial-context"
                | "inherited-download-reserve"
                | "combined-storage-profile"
                | "inherited-reserve-duplicate"
                | "inherited-reserve-other-wire"
        ) {
            let mut other = vec![p::uint(1, 7), p::uint(2, u64::from(initial.uin))];
            match mode {
                "inherited-dial-context" => other.push(p::bytes(11, b"override-not-supported")),
                "inherited-reserve-other-wire" => other.push(p::uint(15, 0)),
                "inherited-reserve-duplicate" | "combined-storage-profile" => {
                    other.extend([p::bytes(15, b"one"), p::bytes(15, b"two")]);
                }
                _ => other.push(p::bytes(15, b"synthetic-normal-download-metadata")),
            }
            fields.push(p::bytes(5, &p::buffer(&p::message(&other).unwrap())));
        }
        if mode != "no-safe-table" {
            fields.push(p::bytes(6, &table));
        }
        p::message(&fields).unwrap()
    };
    for mode in [
        "ok",
        "other-protocol",
        "unspecified-protocol",
        "wrong-uin",
        "cleartext",
        "private",
        "repeated-slots",
        "truncated-resource-field",
        "resource-host",
        "resource-unknown",
        "resource-wrong-wire",
        "too-many-slots",
        "short-zone",
        "no-front-id",
        "no-front-auth",
        "ambiguous",
        "extra",
        "ipv6-coexists",
        "ipv6-only",
        "ipv6-cleartext",
        "ipv6-invalid-row",
        "ipv6-invalid-wire",
        "ipv6-row-budget",
        "ipv6-with-extension",
        "ipv6-flag-true",
        "route-flag-false",
        "route-flag-noncanonical",
        "route-flag-invalid-wire",
        "route-flag-duplicate",
        "dial-context",
        "empty-dial-context",
        "safe-download-reserve",
        "inherited-download-reserve",
        "combined-storage-profile",
        "unrelated-sni",
        "unapproved-sni",
        "wrong-sni-wire",
        "duplicate-sni",
        "sni-last-unapproved",
        "sni-optional-extensions",
        "sni-empty-override",
        "sni-malformed-row",
        "safe-reserve-other-wire",
        "safe-reserve-duplicate",
        "inherited-reserve-other-wire",
        "inherited-reserve-duplicate",
        "bad-address-report",
        "inherited-dial-context",
        "no-safe-group",
        "no-safe-table",
    ] {
        let raw = reply(mode);
        let (client, http, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&initial, 379, b"", &raw))],
            false,
        );
        let outcome = client.favorite_safe_route_guarded(|| Ok(())).await;
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            ["/cgi-bin/micromsg-bin/getcdndns"]
        );
        if matches!(
            mode,
            "ok" | "repeated-slots"
                | "other-protocol"
                | "empty-dial-context"
                | "ipv6-coexists"
                | "ipv6-flag-true"
                | "route-flag-false"
                | "safe-download-reserve"
                | "inherited-download-reserve"
                | "safe-reserve-other-wire"
                | "safe-reserve-duplicate"
                | "inherited-reserve-other-wire"
                | "inherited-reserve-duplicate"
                | "combined-storage-profile"
                | "unrelated-sni"
                | "wrong-sni-wire"
                | "duplicate-sni"
                | "sni-optional-extensions"
                | "sni-empty-override"
        ) {
            let route = outcome.unwrap();
            let id: u32 = if mode == "other-protocol" { 1 } else { 2 };
            assert_eq!(route.config().uin, 123);
            assert_eq!(route.config().auth_key, id.to_be_bytes());
            assert_eq!(
                route.tls_name(),
                match mode {
                    "combined-storage-profile" => "sh1.cdn.weixin.qq.com",
                    "duplicate-sni" => "sni.wxapp.tc.qq.com",
                    "sni-optional-extensions" => "edge.cdn.wechat.com",
                    _ => "wxapp.tc.qq.com",
                }
            );
            assert_eq!(
                route.config().server_ips,
                [
                    "1.1.1.1".parse::<std::net::Ipv4Addr>().unwrap(),
                    (if mode == "repeated-slots" {
                        "1.1.1.1"
                    } else {
                        "8.8.8.8"
                    })
                    .parse::<std::net::Ipv4Addr>()
                    .unwrap()
                ]
            );
            assert_eq!(
                route.matched_predicates(),
                [2, if mode == "other-protocol" { 10 } else { 0 }, 10001, 1]
            );
        } else {
            assert!(outcome.is_err(), "{mode}");
        }
        {
            use crate::favorites::FavoriteHtmlRouteCheck as Stage;
            let (client, _, _, _) = scoped_fixture(
                vec![Ok(synthetic_business_reply(&initial, 379, b"", &raw))],
                false,
            );
            let profile = client.favorite_upload_profile_guarded(|| Ok(())).await;
            if mode == "truncated-resource-field" {
                assert!(
                    profile.is_err(),
                    "Malformed resource must not produce a profile"
                );
                continue;
            }
            let profile = profile.unwrap();
            let expected = match mode {
                "ok"
                | "repeated-slots"
                | "other-protocol"
                | "empty-dial-context"
                | "ipv6-coexists"
                | "ipv6-flag-true"
                | "route-flag-false"
                | "safe-download-reserve"
                | "inherited-download-reserve"
                | "safe-reserve-other-wire"
                | "safe-reserve-duplicate"
                | "inherited-reserve-other-wire"
                | "inherited-reserve-duplicate"
                | "combined-storage-profile"
                | "unrelated-sni"
                | "wrong-sni-wire"
                | "duplicate-sni"
                | "sni-optional-extensions"
                | "sni-empty-override" => Stage::Admitted,
                "unapproved-sni" | "sni-last-unapproved" => Stage::TlsNameNotApproved,
                "sni-malformed-row" => Stage::TlsNameRecords,
                "route-flag-noncanonical" | "route-flag-invalid-wire" | "route-flag-duplicate" => {
                    Stage::RouteTableExtension(14)
                }
                "no-safe-group" => Stage::SafeGroup,
                "no-safe-table" => Stage::RouteTableNotProvided,
                "wrong-uin" => Stage::RouteTableBinding,
                "extra" | "ipv6-with-extension" => Stage::RouteTableExtension(13),
                "ipv6-invalid-row" | "ipv6-invalid-wire" | "ipv6-row-budget" => {
                    Stage::RouteTableExtension(10)
                }
                "dial-context" => Stage::RouteTableExtension(11),
                "bad-address-report" => Stage::RouteTableAddressReport,
                "inherited-dial-context" => Stage::InheritedDialPolicy(11),
                "unspecified-protocol" | "ambiguous" | "ipv6-only" => Stage::RuleSelection,
                "cleartext" | "ipv6-cleartext" => Stage::TlsFront,
                "private" | "too-many-slots" => Stage::FrontAddress(3),
                "short-zone" => Stage::FrontAddress(6),
                "no-front-id" => Stage::FrontIdentity,
                "no-front-auth" => Stage::FrontCredential,
                "resource-host" => Stage::FrontExtension(17),
                "resource-wrong-wire" => Stage::FrontExtension(18),
                "resource-unknown" => Stage::FrontExtension(97),
                _ => unreachable!(),
            };
            assert_eq!(profile.html_route_check, Some(expected), "{mode}");
            assert_eq!(
                profile.safe_html_route_admitted,
                expected == Stage::Admitted
            );
            if mode == "combined-storage-profile" {
                assert!(profile.safe_video_route_admitted);
            }
            if mode == "ok" || mode == "dial-context" {
                assert!(profile.safe_candidate);
                assert!(profile.additional_configuration);
            }
        }
    }
    for mode in [
        "ok",
        "explicit-video",
        "ipv6-explicit-video",
        "combined-storage-profile",
        "wildcard-video",
        "tied-video",
        "invalid-video-winner",
    ] {
        let raw = reply(mode);
        let (client, http, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&initial, 379, b"", &raw))],
            false,
        );
        let video = client
            .favorite_safe_media_route_guarded(true, || Ok(()))
            .await;
        assert_eq!(
            video.is_ok(),
            matches!(
                mode,
                "explicit-video"
                    | "ipv6-explicit-video"
                    | "combined-storage-profile"
                    | "wildcard-video"
            )
        );
        let (probe, _, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&initial, 379, b"", &raw))],
            false,
        );
        let profile = probe
            .favorite_upload_profile_guarded(|| Ok(()))
            .await
            .unwrap();
        use crate::favorites::FavoriteHtmlRouteCheck as Stage;
        let stage = match mode {
            "ok" | "tied-video" => Stage::RuleSelection,
            "invalid-video-winner" => Stage::TlsFront,
            _ => Stage::Admitted,
        };
        assert_eq!(profile.video_route_check, Some(stage), "{mode}");
        assert_eq!(profile.safe_video_route_admitted, video.is_ok(), "{mode}");
        if let Ok(route) = video {
            assert_eq!(route.filetype(), 10002);
            assert_eq!(
                route.matched_predicates(),
                [2, 10, if mode == "wildcard-video" { 0 } else { 10002 }, 1]
            );
            assert_eq!(
                route.tls_name(),
                if mode == "combined-storage-profile" {
                    "sh1.cdn.weixin.qq.com"
                } else {
                    "wxapp.tc.qq.com"
                }
            );
        }
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            ["/cgi-bin/micromsg-bin/getcdndns"]
        );
    }
}

#[tokio::test]
async fn favorites_note_read_uses_only_the_account_bound_safe_download_route() {
    let initial = client().export_account_state().unwrap();
    let owner = u64::from(initial.uin);
    let v = 7;
    let group = p::message(&[p::uint(1, v), p::uint(2, owner)]).unwrap();
    let safe_id = owner + 1;
    let safe = p::message(&[
        p::uint(1, v),
        p::uint(2, safe_id),
        p::bytes(8, &p::buffer(b"safe-group-fixture")),
    ])
    .unwrap();
    let ip = |field, addr| p::uint(field, u32::from_le_bytes(addr).into());
    let build = |direction: u64, filetype: u64, uin: u64, tls: bool, reserve: bool| {
        let config = p::message(&[
            p::uint(1, 11),
            p::uint(2, 23),
            ip(3, [1, 1, 1, 1]),
            ip(3, [8, 8, 8, 8]),
            ip(6, [9, 9, 9, 9]),
            ip(6, [1, 0, 0, 1]),
            p::bytes(8, b"safe-test-credential"),
            p::uint(21, u64::from(tls)),
        ])
        .unwrap();
        let rule = p::message(&[
            p::uint(1, 0),
            p::uint(2, 2),
            p::uint(3, 10),
            p::uint(4, filetype),
            p::uint(5, direction),
            p::uint(6, 11),
        ])
        .unwrap();
        let mut fields = vec![
            p::uint(1, v),
            p::uint(2, uin),
            p::bytes(7, &config),
            p::bytes(8, &rule),
        ];
        if reserve {
            fields.push(p::bytes(15, b"synthetic-download-metadata"));
        }
        p::buffer(&p::message(&fields).unwrap())
    };
    for (field, direction, filetype, video, uin, tls, reserve, ok) in [
        (6, 2, 10001, false, safe_id, true, false, true),
        (6, 2, 10002, true, safe_id, true, false, true),
        (6, 2, 10001, true, safe_id, true, false, false),
        (6, 2, 10002, false, safe_id, true, false, false),
        (6, 1, 10001, false, safe_id, true, false, false),
        (6, 2, 10001, false, owner, true, false, false),
        (6, 2, 10001, false, safe_id, false, false, false),
        (5, 2, 10001, false, safe_id, true, false, false),
        (6, 2, 10001, false, safe_id, true, true, false),
    ] {
        let raw = p::message(&[
            p::bytes(1, &[8, 0]),
            p::bytes(2, &group),
            p::bytes(field, &build(direction, filetype, uin, tls, reserve)),
            p::bytes(7, &safe),
        ])
        .unwrap();
        let (client, http, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&initial, 379, b"", &raw))],
            false,
        );
        let result = client
            .favorite_original_read_route_guarded(video, || Ok(()))
            .await;
        assert_eq!(result.is_ok(), ok);
        if let Ok(route) = result {
            assert_eq!(route.config().uin, safe_id);
            assert_eq!(route.config().auth_key, b"safe-test-credential");
            assert_eq!(route.filetype(), filetype as u32);
            assert_eq!(route.matched_predicates(), [2, 10, filetype as u32, 2]);
        }
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            ["/cgi-bin/micromsg-bin/getcdndns"]
        );
    }
}

#[tokio::test]
async fn favorites_sight_route_requires_exact_signed_priority_safe_owner_and_tls() {
    let state = client().export_account_state().unwrap();
    let owner = u64::from(state.uin);
    let safe_id = owner + 91;
    let ip = |field, addr| p::uint(field, u32::from_le_bytes(addr).into());
    let rule = |priority, predicates: [u64; 4]| {
        p::bytes(
            8,
            &p::message(&[
                p::int32(1, priority),
                p::uint(2, predicates[0]),
                p::uint(3, predicates[1]),
                p::uint(4, predicates[2]),
                p::uint(5, predicates[3]),
                p::uint(6, 11),
            ])
            .unwrap(),
        )
    };
    let exact = [2, 10, 6, 2];
    let bootstrap = |mode: &str| {
        let group = p::message(&[
            p::uint(1, 7),
            p::uint(
                2,
                if mode == "wrong-owner" {
                    owner + 1
                } else {
                    owner
                },
            ),
        ])
        .unwrap();
        let safe = p::message(&[
            p::uint(1, if mode == "wrong-safe-version" { 8 } else { 7 }),
            p::uint(
                2,
                if mode == "missing-safe-id" {
                    0
                } else {
                    safe_id
                },
            ),
            p::bytes(
                8,
                &p::buffer(if mode == "empty-group-auth" {
                    b""
                } else {
                    b"fixture-group-auth"
                }),
            ),
        ])
        .unwrap();
        let config = p::message(&[
            p::uint(1, 11),
            p::uint(2, 23),
            ip(3, [1, 1, 1, 1]),
            ip(3, [8, 8, 8, 8]),
            ip(6, [9, 9, 9, 9]),
            ip(6, [1, 0, 0, 1]),
            p::bytes(
                8,
                if mode == "empty-route-auth" {
                    b""
                } else {
                    b"fixture-route-auth"
                },
            ),
            p::uint(21, u64::from(mode != "wrong-tls")),
        ])
        .unwrap();
        let mut table = vec![
            p::uint(1, 7),
            p::uint(
                2,
                if mode == "wrong-table-uin" {
                    owner
                } else {
                    safe_id
                },
            ),
            p::bytes(7, &config),
        ];
        match mode {
            "file-download-only" => table.push(rule(-2, [2, 10, 10001, 2])),
            "video-download-only" => table.push(rule(-2, [2, 10, 10002, 2])),
            "sight-upload-only" => table.push(rule(-2, [2, 10, 6, 1])),
            "different-scene" => table.push(rule(-2, [2, 8, 6, 2])),
            "different-app-protocol" => table.push(rule(-2, [8, 10, 6, 2])),
            "filetype-wildcard-only" => table.push(rule(-2, [2, 10, 0, 2])),
            _ => table.push(rule(-2, exact)),
        }
        match mode {
            "weaker-wildcard" => table.insert(3, rule(-1, [2, 10, 0, 2])),
            "stronger-filetype-wildcard" => table.push(rule(-3, [2, 10, 0, 2])),
            "stronger-scene-wildcard" => table.push(rule(-3, [2, 0, 6, 2])),
            "stronger-app-protocol-wildcard" => table.push(rule(-3, [0, 10, 6, 2])),
            "stronger-direction-wildcard" => table.push(rule(-3, [2, 10, 6, 0])),
            "tied-wildcard" => table.push(rule(-2, [2, 10, 0, 2])),
            _ => {}
        }
        let mut response = vec![
            p::bytes(1, &[8, 0]),
            p::bytes(2, &group),
            p::bytes(
                if mode == "ordinary-only" { 5 } else { 6 },
                &p::buffer(&p::message(&table).unwrap()),
            ),
        ];
        if mode != "missing-safe-group" {
            response.push(p::bytes(7, &safe));
        }
        p::message(&response).unwrap()
    };
    for mode in [
        "exact",
        "weaker-wildcard",
        "stronger-filetype-wildcard",
        "stronger-scene-wildcard",
        "stronger-app-protocol-wildcard",
        "stronger-direction-wildcard",
        "tied-wildcard",
        "filetype-wildcard-only",
        "file-download-only",
        "video-download-only",
        "sight-upload-only",
        "different-scene",
        "different-app-protocol",
        "ordinary-only",
        "wrong-owner",
        "wrong-safe-version",
        "wrong-table-uin",
        "missing-safe-id",
        "empty-group-auth",
        "empty-route-auth",
        "missing-safe-group",
        "wrong-tls",
        "cancelled",
    ] {
        let raw = bootstrap(mode);
        let (client, http, _, _) = scoped_fixture(
            vec![Ok(synthetic_business_reply(&state, 379, b"", &raw))],
            false,
        );
        let route = client
            .favorite_sight_read_route_guarded(move || {
                anyhow::ensure!(mode != "cancelled", "review ended");
                Ok(())
            })
            .await;
        match mode {
            "exact" | "weaker-wildcard" => {
                let route = route.unwrap();
                assert_eq!(route.matched_predicates(), [2, 10, 6, 2]);
                assert_eq!(route.filetype(), 6);
                assert_eq!(route.config().uin, safe_id);
                assert_eq!(route.config().front_id, 23);
                assert_eq!(route.config().auth_key, b"fixture-route-auth");
            }
            _ => assert!(route.is_err(), "{mode}"),
        }
        let packets = http.seen_packets.lock().unwrap();
        if mode == "cancelled" {
            assert!(packets.is_empty());
            assert_eq!(http.responses.lock().unwrap().len(), 1);
            continue;
        }
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            ["/cgi-bin/micromsg-bin/getcdndns"]
        );
        assert_eq!(packets.len(), 1);
        let request = crate::business::split(&packets[0]).unwrap();
        assert_eq!(request.cgi, 379);
        let raw = crate::crypto::envelope_open(&request.payload, &state.request_key, b"").unwrap();
        let fields = p::decode(&raw).unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(
            p::data(&fields, 1).unwrap(),
            crate::wire::base_request(&state.device, state.uin, 0).unwrap()
        );
    }
    let raw = bootstrap("exact");
    for video in [false, true] {
        let (client, _, _, _) = scoped_fixture(
            vec![
                Ok(synthetic_business_reply(&state, 379, b"", &raw)),
                Ok(synthetic_business_reply(&state, 379, b"", &raw)),
            ],
            false,
        );
        assert!(client
            .favorite_original_read_route_guarded(video, || Ok(()))
            .await
            .is_err());
        assert!(client
            .favorite_safe_media_route_guarded(video, || Ok(()))
            .await
            .is_err());
    }
}
