use super::*;
use crate::favorites_note::safe_route::packet_test_route;
use crate::favorites_note::FavoriteStorageDocumentPacket;
use crate::media::{pack_cdn, CdnFields};

pub(crate) const NEW_BODY_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const NEW_SUMMARY_ID: &str = "cccccccccccccccccccccccccccccccc";
pub(crate) const NEW_HTML: &[u8] = b"<html><body><p>after &amp; reviewed</p><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
pub(super) const NEW_SUMMARY: &str = "after & reviewed";
pub(super) const MEDIA: &str = "<dataitem htmlid='WeNote_1' dataid='44444444444444444444444444444444' datatype='2'><datafmt>jpg</datafmt><cdn_dataurl>fixture.media</cdn_dataurl><!-- keep spacing and metadata --><unknown>pin&amp;same</unknown></dataitem>";
pub(super) const OLD_VIDEO: &str = "<dataitem datatype=\"4\" dataid=\"55555555555555555555555555555555\" htmlid=\"WeNote_4\"><datafmt>.mp4</datafmt> <cdn_dataurl>fixture.video</cdn_dataurl><cdn_thumburl>fixture.preview</cdn_thumburl><duration>733</duration></dataitem>";
pub(super) const OLD_REMOVE: &str = "<dataitem datatype='2' dataid='99999999999999999999999999999999' htmlid='WeNote_9'><datafmt>png</datafmt><cdn_dataurl>fixture.removed</cdn_dataurl></dataitem>";
pub(super) const NEW_ASSET_ID: &str = "dddddddddddddddddddddddddddddddd";
pub(super) const LAYOUT_HTML: &[u8] = b"<html><body><p>before &amp; note</p><object data-type=\"4\" id=\"WeNote_4\" name=\"WeNote_4\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
pub(super) const EMPTY_LAYOUT_HTML: &[u8] = b"<html><body><p>before &amp; note</p></body></html>";
pub(super) const TWO_ADDITIONS_HTML: &[u8] = b"<html><body><p>before &amp; note</p><object data-type=\"2\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"4\" id=\"WeNote_2\" name=\"WeNote_2\" class=\"item item-\"></object></body></html>";
pub(super) const PURE_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"4\" id=\"WeNote_4\" name=\"WeNote_4\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
pub(super) const PURE_FORBIDDEN_SUMMARY_ROW: &str = "<dataitem datatype='1' dataid='33333333333333333333333333333333' htmlid='-1'><datadesc>before &#38; note</datadesc></dataitem>";
pub(super) const OLD_LOCATION: &str = concat!(
    "<dataitem htmlid='WeNote_6' dataid='66666666666666666666666666666666' datatype='6'>\n",
    "<datatitle>旧 &amp; 地点</datatitle> <locitem><lng>+103.8200</lng><lat>-0.0000</lat>",
    "<scale>1.50e1</scale><label>原样 &#38; 字段</label><poiid>opaque-native-id</poiid></locitem> </dataitem>"
);
pub(super) const LOCATION_PRIOR_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
pub(super) const LOCATION_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
pub(super) const LOCATION_REPLACED_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object></body></html>";
pub(super) const LOCATION_MIXED_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_2\" name=\"WeNote_2\" class=\"item item-\"></object></body></html>";
pub(super) const OLD_PDF: &str = concat!(
    "<dataitem htmlid='WeNote_6' dataid='66666666666666666666666666666666' datatype='8'>\n",
    "<datatitle>季度 &amp; 税单.PDF</datatitle><datafmt>.pdf</datafmt><cdn_encryver>0</cdn_encryver>",
    "<cdn_dataurl>fixture.pdf-old</cdn_dataurl><cdn_datakey>7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b</cdn_datakey>",
    "<fullsize>256</fullsize><fullmd5>13131313131313131313131313131313</fullmd5>",
    "<head256md5>14141414141414141414141414141414</head256md5> </dataitem>"
);
pub(super) const PDF_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"8\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"8\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
pub(super) const PDF_ONLY_NEW_HTML: &[u8] = b"<html><body><object data-type=\"8\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object></body></html>";
pub(super) const PDF_TEXT_HTML: &[u8] = b"<html><body><p>after &amp; reviewed</p><object data-type=\"8\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";

pub(crate) fn prior(owner: &str, device_xml: &str) -> Detail {
    Detail {
        id: 42, sequence: 408, updated: 1_700_000_021, deleted: false,
        content: format!(concat!(
            "<favitem type='18'><ctrlflag>127</ctrlflag>\n <version >7</version><title>not changed</title>",
            "<desc>before &amp; note</desc>{device_xml}",
            "<source sourcetype='6' sourceid='11111111111111111111111111111111'>",
            "<fromusr>{owner}</fromusr><createtime>1700000000</createtime></source>",
            "<datalist count='3'>\n<dataitem datatype='8' dataid='22222222222222222222222222222222' htmlid='WeNoteHtmlFile'>",
            "<datafmt>.htm</datafmt><cdn_dataurl>fixture.old</cdn_dataurl><cdn_datakey>01010101010101010101010101010101</cdn_datakey>",
            "<fullsize>148</fullsize><fullmd5>12121212121212121212121212121212</fullmd5><head256md5>13131313131313131313131313131313</head256md5></dataitem>",
            "<dataitem datatype='1' dataid='33333333333333333333333333333333' htmlid='-1'><datadesc>before &amp; note</datadesc></dataitem>\n",
            "{media}</datalist><taglist><tag>preserve &amp; exactly</tag></taglist></favitem>"
        ), device_xml=device_xml, owner=escape(owner),media=MEDIA).into_bytes(),
    }
}

pub(super) fn prepare(prior: &Detail, owner: &str) -> FavoriteNoteRevision {
    FavoriteNoteRevision::prepare(
        prior,
        owner,
        NEW_HTML,
        NEW_SUMMARY,
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
}

pub(crate) fn plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    prepare(prior, owner)
        .bind(body_upload(NEW_HTML, "fixture.new"))
        .unwrap()
}

pub(super) fn body_upload(html: &[u8], locator: &str) -> NoteDocumentUpload {
    let route = packet_test_route(10001, 8);
    let packet =
        FavoriteStorageDocumentPacket::prepare_safe_revision_html(html, 17, &route).unwrap();
    let ack: CdnFields = [
        ("ver".into(), b"0".to_vec()),
        ("retcode".into(), b"0".to_vec()),
        ("seq".into(), b"17".to_vec()),
        ("fileid".into(), locator.as_bytes().to_vec()),
    ]
    .into_iter()
    .collect();
    packet.accept_reply(8, &pack_cdn(&ack).unwrap()).unwrap()
}

pub(crate) const RETAINED_VOICE: &str = concat!(
    "<dataitem htmlid='WeNote_3' dataid='77777777777777777777777777777777' datatype='3'>\n",
    "<datatitle>录音 &#x26; 备忘</datatitle> <datafmt>.SILK</datafmt><cdn_encryver>0</cdn_encryver><duration>340</duration>",
    "<cdn_dataurl>fixture.old-voice</cdn_dataurl><cdn_datakey>5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a</cdn_datakey>",
    "<fullsize>121</fullsize><fullmd5>aa12aa12aa12aa12aa12aa12aa12aa12</fullmd5>\n</dataitem>"
);
pub(super) const VOICE_REVISED: &[u8] = concat!(
    "<html><body><p>after &amp; reviewed</p>",
    "<object data-type=\"3\" id=\"WeNote_3\" name=\"WeNote_3\" class=\"item item-\"></object>",
    "</body></html>"
)
.as_bytes();
pub(super) const VOICE_OWNER: &str = "fixture-voice-owner";
pub(super) const VOICE_KEY: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

#[allow(dead_code)]
pub(crate) fn retained_voice_account_prior(owner: &str) -> Detail {
    let mut detail = prior(owner, "");
    detail.content = std::str::from_utf8(&detail.content)
        .unwrap()
        .replace(MEDIA, RETAINED_VOICE)
        .into_bytes();
    detail
}

#[allow(dead_code)]
pub(crate) fn retained_voice_account_plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    FavoriteNoteRevision::prepare_text_preserving_voice(
        prior,
        owner,
        VOICE_REVISED,
        NEW_SUMMARY,
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
    .bind(body_upload(VOICE_REVISED, "fixture.new-document"))
    .unwrap()
}

pub(super) fn retained_voice_prior(rows: &str, count: u8) -> Detail {
    let mut detail = prior(VOICE_OWNER, "");
    detail.content = std::str::from_utf8(&detail.content)
        .unwrap()
        .replace(MEDIA, rows)
        .replace("count='3'", &format!("count='{count}'"))
        .into_bytes();
    detail
}

pub(super) fn prepare_retained_voice(prior: &Detail) -> Result<FavoriteNoteRevision> {
    FavoriteNoteRevision::prepare_text_preserving_voice(
        prior,
        VOICE_OWNER,
        VOICE_REVISED,
        NEW_SUMMARY,
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
}

#[test]
pub(super) fn retained_voice_text_edit_preserves_exact_row_and_requires_newer_same_item() {
    let legacy = RETAINED_VOICE
        .replace("cdn_dataurl", "cdndataurl")
        .replace("cdn_datakey", "cdndatakey")
        .replace("fullsize", "datasize");
    for row in [RETAINED_VOICE, &legacy] {
        let prior = retained_voice_prior(row, 3);
        assert!(FavoriteNoteRevision::can_replace_text_preserving_voice(
            &prior,
            VOICE_OWNER
        ));
        assert!(!FavoriteNoteRevision::can_replace_text_preserving_voice(
            &prior,
            "different-owner"
        ));
        assert!(!FavoriteNoteRevision::can_edit(&prior, VOICE_OWNER));
        assert!(!FavoriteNoteRevision::can_edit_layout(&prior, VOICE_OWNER));
        assert!(!FavoriteNoteRevision::can_toggle_todos(&prior, VOICE_OWNER));
        assert!(!FavoriteNoteRevision::can_structure_links(
            &prior,
            VOICE_OWNER
        ));
        assert!(!FavoriteNoteRevision::can_structure_paragraphs(
            &prior,
            VOICE_OWNER
        ));
        assert!(!FavoriteNoteRevision::can_structure_blocks(
            &prior,
            VOICE_OWNER
        ));
        let replacement = prepare_retained_voice(&prior)
            .unwrap()
            .bind(body_upload(VOICE_REVISED, "fixture.new-document"))
            .unwrap();
        let device = [8; 16];
        let outgoing = replacement.revised_xml(VOICE_OWNER, &device).unwrap();
        assert!(outgoing.contains(row));
        assert!(outgoing.contains("<tag>preserve &amp; exactly</tag>"));
        assert!(outgoing.contains("<version >8</version>"));
        let fields = p::decode(&replacement.encode(&[], VOICE_OWNER, &device).unwrap()).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), u64::from(prior.id));
        let mut confirmed = Detail {
            id: prior.id,
            sequence: prior.sequence + 1,
            updated: prior.updated,
            deleted: false,
            content: outgoing.as_bytes().to_vec(),
        };
        assert!(replacement.matches_readback(&confirmed, VOICE_OWNER, &device));
        confirmed.sequence = prior.sequence;
        assert!(!replacement.matches_readback(&confirmed, VOICE_OWNER, &device));
        confirmed.sequence += 1;
        confirmed.id += 1;
        assert!(!replacement.matches_readback(&confirmed, VOICE_OWNER, &device));
        confirmed.id = prior.id;
        confirmed.content = outgoing
            .replace("fixture.old-voice", "fixture.other-voice")
            .into_bytes();
        assert!(!replacement.matches_readback(&confirmed, VOICE_OWNER, &device));
    }
}

#[test]
pub(super) fn retained_voice_text_edit_rejects_other_profiles_and_resource_aliases() {
    let visual = MEDIA.replace("<datafmt>jpg</datafmt>", concat!(
        "<datafmt>jpg</datafmt><cdn_datakey>6e6e6e6e6e6e6e6e6e6e6e6e6e6e6e6e</cdn_datakey>",
        "<cdn_thumburl>fixture.thumb</cdn_thumburl><cdn_thumbkey>7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b</cdn_thumbkey>"
    ));
    let valid = retained_voice_prior(&format!("{RETAINED_VOICE}{visual}"), 4);
    assert!(prepare_retained_voice(&valid).is_ok());
    for bad in [
        RETAINED_VOICE.replace("datatype='3'", "datatype='20'"),
        RETAINED_VOICE.replace(".SILK", ".speex"),
        RETAINED_VOICE.replace(".SILK", ".wav"),
        RETAINED_VOICE.replace("WeNote_3", "WeNote_0"),
        RETAINED_VOICE.replace(
            "77777777777777777777777777777777",
            "22222222222222222222222222222222",
        ),
        RETAINED_VOICE.replace("fixture.old-voice", "fixture.old"),
        RETAINED_VOICE.replace(VOICE_KEY, "01010101010101010101010101010101"),
        RETAINED_VOICE.replace(VOICE_KEY, "00000000000000000000000000000000"),
        RETAINED_VOICE.replace("fixture.old-voice", "https://example.invalid/voice"),
        RETAINED_VOICE.replace("121", "10"),
        RETAINED_VOICE.replace("121", "2097153"),
        RETAINED_VOICE.replace("<fullsize>121</fullsize>", "<datasize>121</datasize>"),
        RETAINED_VOICE.replace(
            "<fullsize>121</fullsize>",
            "<fullsize>121</fullsize><datasize>121</datasize>",
        ),
        RETAINED_VOICE.replace("<cdn_encryver>0", "<cdn_encryver>1"),
        RETAINED_VOICE.replace(
            "</dataitem>",
            "<cdn_thumburl>unsupported</cdn_thumburl></dataitem>",
        ),
        RETAINED_VOICE.replace("<fullmd5>", "<fullmd5 xmlns='urn:alternate'>"),
    ] {
        assert!(
            prepare_retained_voice(&retained_voice_prior(&bad, 3)).is_err(),
            "{bad}"
        );
    }
    for alias in [
        RETAINED_VOICE.replace("fixture.old-voice", "fixture.media"),
        RETAINED_VOICE.replace("fixture.old-voice", "fixture.thumb"),
        RETAINED_VOICE.replace(VOICE_KEY, "6E6E6E6E6E6E6E6E6E6E6E6E6E6E6E6E"),
        RETAINED_VOICE.replace(VOICE_KEY, "7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b"),
        RETAINED_VOICE.replace("WeNote_3", "WeNote_1"),
    ] {
        assert!(
            prepare_retained_voice(&retained_voice_prior(&format!("{alias}{visual}"), 4)).is_err(),
            "{alias}"
        );
    }
    let duplicate_voice = RETAINED_VOICE
        .replace("WeNote_3", "WeNote_4")
        .replace(
            "77777777777777777777777777777777",
            "88888888888888888888888888888888",
        )
        .replace("fixture.old-voice", "fixture.other-voice");
    assert!(prepare_retained_voice(&retained_voice_prior(
        &format!("{RETAINED_VOICE}{duplicate_voice}"),
        4
    ))
    .is_err());
    let mut saturated = valid;
    saturated.sequence = u32::MAX;
    assert!(prepare_retained_voice(&saturated).is_err());
}

#[test]
pub(super) fn retained_voice_text_edit_rejects_reused_transfer_identity() {
    let upload = body_upload(VOICE_REVISED, "fixture.other-locator");
    let recorded_key = hex::encode(upload.revision_fields().unwrap().aes_key);
    let aliased = RETAINED_VOICE.replace(VOICE_KEY, &recorded_key);
    assert!(prepare_retained_voice(&retained_voice_prior(&aliased, 3))
        .unwrap()
        .bind(upload)
        .is_err());
    let replay = body_upload(VOICE_REVISED, "fixture.old-voice");
    assert!(
        prepare_retained_voice(&retained_voice_prior(RETAINED_VOICE, 3))
            .unwrap()
            .bind(replay)
            .is_err()
    );
}

#[test]
pub(super) fn favorites_inline_link_revision_reuses_text_replace_and_keeps_unaffected_metadata() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let old_html = concat!(
        "<html><head><title>body title</title></head><body>",
        "<p>Read <a href=\"https://old.example.invalid/?x=1&amp;y=2\">old &amp; label</a></p>",
        "<object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>",
        "</body></html>"
    );
    let prior = prior(owner, "");
    let xml = std::str::from_utf8(&prior.content)
        .unwrap()
        .replace("before &amp; note", "Read old &amp; label")
        .replace(
            "<desc>Read old &amp; label</desc>",
            "<desc>Read old &#38; label</desc>",
        )
        .replace(
            "<datadesc>Read old &amp; label</datadesc>",
            "<datadesc>Read old &#x26; label</datadesc>",
        )
        .replace("<fullsize>148", &format!("<fullsize>{}", old_html.len()))
        .replace(
            "12121212121212121212121212121212",
            &hex::encode(crypto::md5_array(old_html.as_bytes())),
        )
        .replace(
            "13131313131313131313131313131313",
            &hex::encode(head256(old_html.as_bytes())),
        );
    let prior = Detail {
        content: xml.into_bytes(),
        ..prior
    };
    assert!(FavoriteNoteRevision::can_edit(&prior, owner));
    let relinked = old_html.replace(
        "https://old.example.invalid/?x=1&amp;y=2",
        "https://new.example.invalid/another?x=1&amp;y=3",
    );
    let relabeled = relinked.replace("old &amp; label", "revised &amp; label");
    for (body, summary, description, row_summary) in [
        (
            relinked,
            None,
            "Read old &#38; label",
            "Read old &#x26; label",
        ),
        (
            relabeled,
            Some("Read revised & label"),
            "Read revised &amp; label",
            "Read revised &amp; label",
        ),
    ] {
        let prepare = |body_id: &str, summary_id: &str| {
            if let Some(summary) = summary {
                FavoriteNoteRevision::prepare(
                    &prior,
                    owner,
                    body.as_bytes(),
                    summary,
                    body_id,
                    summary_id,
                )
            } else {
                FavoriteNoteRevision::prepare_link_address(
                    &prior,
                    owner,
                    body.as_bytes(),
                    body_id,
                    summary_id,
                )
            }
        };
        assert!(prepare("22222222222222222222222222222222", NEW_SUMMARY_ID).is_err());
        assert!(prepare(NEW_BODY_ID, "33333333333333333333333333333333").is_err());
        assert!(prepare(NEW_BODY_ID, NEW_SUMMARY_ID)
            .unwrap()
            .bind(body_upload(old_html.as_bytes(), "fixture.link-body"))
            .is_err());
        let replace = prepare(NEW_BODY_ID, NEW_SUMMARY_ID)
            .unwrap()
            .bind(body_upload(body.as_bytes(), "fixture.link-body"))
            .unwrap();
        assert_eq!(replace.id(), prior.id);
        assert!(replace.matches_prior(&prior));
        assert!(!replace.matches_prior(&Detail {
            sequence: prior.sequence + 1,
            ..copy_detail(&prior)
        }));
        let xml = replace.revised_xml(owner, &device).unwrap();
        for exact in [
            "<version >8</version>",
            "<title>not changed</title>",
            "<source sourcetype='6' sourceid='11111111111111111111111111111111'><fromusr>owner-fixture</fromusr><createtime>1700000000</createtime></source>",
            "<taglist><tag>preserve &amp; exactly</tag></taglist>",
            MEDIA,
        ] {
            assert!(xml.contains(exact), "{exact}");
        }
        assert!(xml.contains(&format!("<desc>{description}</desc>")));
        assert!(xml.contains(&format!("<datadesc>{row_summary}</datadesc>")));
        assert!(xml.contains(NEW_BODY_ID) && xml.contains(NEW_SUMMARY_ID));
        assert!(!xml.contains("example.invalid"));
        assert!(!xml.contains("weburlitem"));
        assert!(!xml.contains("datatype=\"5\""));
        let request = p::decode(&replace.encode(b"BASE", owner, &device).unwrap()).unwrap();
        assert_eq!(p::scalar(&request, 2).unwrap(), u64::from(prior.id));
        assert_eq!(p::data(&request, 7).unwrap(), xml.as_bytes());
        let readback = |raw: String| Detail {
            content: raw.into_bytes(),
            sequence: prior.sequence + 1,
            ..copy_detail(&prior)
        };
        assert!(replace.matches_readback(&readback(xml.to_string()), owner, &device));
        assert!(!replace.matches_readback(&prior, owner, &device));
        assert!(!replace.matches_readback(
            &readback(xml.replace("fixture.link-body", "fixture.previous")),
            owner,
            &device
        ));
    }
}

pub(super) const LINK_STRUCTURE_MEDIA_HTML: &[u8] = b"<html><body><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
pub(super) const LINK_STRUCTURE_LINK_HTML: &[u8] = b"<html><body><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object><p><a href=\"https://example.invalid/ref?a=1&amp;b=2\">before &amp; note</a></p></body></html>";

pub(super) fn link_structure_fixture(owner: &str, summaryless: bool, device_xml: &str) -> Detail {
    let detail = prior(owner, device_xml);
    let html = if summaryless {
        LINK_STRUCTURE_MEDIA_HTML
    } else {
        LINK_STRUCTURE_LINK_HTML
    };
    let mut xml = std::str::from_utf8(&detail.content)
        .unwrap()
        .replace("<fullsize>148", &format!("<fullsize>{}", html.len()))
        .replace(
            "12121212121212121212121212121212",
            &hex::encode(crypto::md5_array(html)),
        )
        .replace(
            "13131313131313131313131313131313",
            &hex::encode(head256(html)),
        );
    if summaryless {
        xml = xml
            .replace("before &amp; note", "before &#38; note")
            .replace("<desc>before &#38; note</desc>", "")
            .replace(PURE_FORBIDDEN_SUMMARY_ROW, "")
            .replace("count='3'", "count='2'");
    }
    Detail {
        content: xml.into_bytes(),
        ..detail
    }
}

#[test]
pub(super) fn favorites_link_structure_adds_and_removes_only_canonical_summary_with_retained_media()
{
    let owner = "owner-fixture";
    let device = [16; 16];
    let recorded_device = format!("<deviceid>{}</deviceid>", STANDARD.encode([2; 16]));
    for old_device in ["", recorded_device.as_str()] {
        for (was_summaryless, html, summary, next_count) in [
            (true, LINK_STRUCTURE_LINK_HTML, "before & note", "3"),
            (false, LINK_STRUCTURE_MEDIA_HTML, "", "2"),
        ] {
            let prior = link_structure_fixture(owner, was_summaryless, old_device);
            let prepare = || {
                FavoriteNoteRevision::prepare_link_structure(
                    &prior,
                    owner,
                    html,
                    summary,
                    NEW_BODY_ID,
                    if summary.is_empty() {
                        ""
                    } else {
                        NEW_SUMMARY_ID
                    },
                )
            };
            assert!(FavoriteNoteRevision::can_structure_links(&prior, owner));
            assert!(prepare()
                .unwrap()
                .bind(body_upload(html, "fixture.media"))
                .is_err());
            let plan = prepare()
                .unwrap()
                .bind(body_upload(html, "fixture.link-layout"))
                .unwrap();
            assert_eq!(plan.id(), prior.id);
            assert!(plan.matches_prior(&prior));
            assert!(!plan.matches_prior(&Detail {
                sequence: prior.sequence + 1,
                ..copy_detail(&prior)
            }));
            let xml = plan.revised_xml(owner, &device).unwrap();
            assert!(xml.contains("<version >8</version>"));
            assert!(xml.contains("<title>not changed</title>"));
            assert!(xml.contains(&format!("<datalist count='{next_count}'>")));
            assert!(xml.contains(MEDIA));
            assert!(xml.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
            if was_summaryless {
                assert!(xml.contains("<desc>before &amp; note</desc><deviceid>"));
                let summary = format!("<dataitem datatype=\"1\" dataid=\"{NEW_SUMMARY_ID}\" htmlid=\"-1\"><datadesc>before &amp; note</datadesc></dataitem>");
                let body_end = xml.find("</dataitem>").unwrap() + "</dataitem>".len();
                assert!(xml[body_end..].starts_with(&summary));
            } else {
                assert!(!xml.contains("<desc>") && !xml.contains("htmlid='-1'"));
                assert!(!xml.contains("33333333333333333333333333333333"));
            }
            assert!(!xml.contains("example.invalid"));
            let confirmed = Detail {
                sequence: prior.sequence + 1,
                content: xml.as_bytes().to_vec(),
                ..copy_detail(&prior)
            };
            assert!(plan.matches_readback(&confirmed, owner, &device));
            assert!(!plan.matches_readback(
                &Detail {
                    sequence: prior.sequence,
                    ..copy_detail(&confirmed)
                },
                owner,
                &device
            ));
            assert!(!plan.matches_readback(
                &Detail {
                    id: prior.id + 1,
                    ..copy_detail(&confirmed)
                },
                owner,
                &device
            ));
            let wrong = Detail {
                content: xml
                    .replace("fixture.media", "fixture.replaced")
                    .into_bytes(),
                ..confirmed
            };
            assert!(!plan.matches_readback(&wrong, owner, &device));
        }
    }
}

#[test]
pub(super) fn favorites_link_structure_retains_rich_todo_and_media_in_same_item() {
    const TODO: &str = "<wn-todo checked=\"1\">Keep &amp; check</wn-todo>";
    const IMAGE: &str =
        "<object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>";
    const OLD_LINK: &str = "<p><a href=\"https://old.example.invalid/\">Old &amp; link</a></p>";
    const NEW_LINK: &str =
        "<p><a href=\"https://new.example.invalid/?a=1&amp;b=2\">New &amp; link</a></p>";
    let owner = "owner-fixture";
    let device = [16; 16];
    let old_body = format!("<html><body>{OLD_LINK}{TODO}<hr/>{IMAGE}</body></html>");
    let new_body = format!("<html><body>{TODO}<hr/>{IMAGE}{NEW_LINK}</body></html>");
    let mut prior = prior(owner, "");
    prior.content = std::str::from_utf8(&prior.content)
        .unwrap()
        .replace("before &amp; note", "Old &amp; link\nKeep &amp; check")
        .replace("<fullsize>148", &format!("<fullsize>{}", old_body.len()))
        .replace(
            "12121212121212121212121212121212",
            &hex::encode(crypto::md5_array(old_body.as_bytes())),
        )
        .replace(
            "13131313131313131313131313131313",
            &hex::encode(head256(old_body.as_bytes())),
        )
        .into_bytes();
    assert!(FavoriteNoteRevision::can_structure_links(&prior, owner));
    assert!(!FavoriteNoteRevision::can_structure_links(
        &Detail {
            sequence: u32::MAX,
            ..copy_detail(&prior)
        },
        owner,
    ));
    let revised_summary = "Keep & check\nNew & link";
    let prepare = || {
        FavoriteNoteRevision::prepare_link_structure(
            &prior,
            owner,
            new_body.as_bytes(),
            revised_summary,
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
        )
    };
    assert!(prepare()
        .unwrap()
        .bind(body_upload(old_body.as_bytes(), "fixture.old-body-again"))
        .is_err());
    let plan = prepare()
        .unwrap()
        .bind(body_upload(new_body.as_bytes(), "fixture.current-body"))
        .unwrap();
    assert!(plan.matches_prior(&prior));
    let request = p::decode(&plan.encode(b"fixture-base", owner, &device).unwrap()).unwrap();
    assert_eq!(p::scalar(&request, 2).unwrap(), u64::from(prior.id));
    let reply = std::str::from_utf8(p::data(&request, 7).unwrap()).unwrap();
    assert_eq!(reply.matches(MEDIA).count(), 1);
    assert!(reply.contains("<datalist count='3'>"));
    assert!(reply.contains("<title>not changed</title>"));
    assert!(reply.contains("<desc>Keep &amp; check\nNew &amp; link</desc>"));
    assert!(reply.contains("<datadesc>Keep &amp; check\nNew &amp; link</datadesc>"));
    assert!(reply.contains(&hex::encode(crypto::md5_array(new_body.as_bytes()))));
    assert!(reply.contains(NEW_BODY_ID) && reply.contains(NEW_SUMMARY_ID));
    assert!(!reply.contains("example.invalid") && !reply.contains("Old &amp; link"));
    let readback = Detail {
        sequence: prior.sequence + 1,
        content: reply.as_bytes().to_vec(),
        ..copy_detail(&prior)
    };
    assert!(plan.matches_readback(&readback, owner, &device));
    for wrong in [
        Detail {
            sequence: prior.sequence,
            ..copy_detail(&readback)
        },
        Detail {
            id: prior.id + 1,
            ..copy_detail(&readback)
        },
        Detail {
            content: reply.replace("Keep &amp; check\n", "").into_bytes(),
            ..copy_detail(&readback)
        },
        Detail {
            content: reply.replace(MEDIA, "").into_bytes(),
            ..copy_detail(&readback)
        },
    ] {
        assert!(!plan.matches_readback(&wrong, owner, &device));
    }
}

#[test]
pub(super) fn favorites_note_paragraph_revision_preserves_title_media_and_other_item_state() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let prior = link_structure_fixture(owner, true, "");
    let revision = || {
        FavoriteNoteRevision::prepare_paragraph_structure(
            &prior,
            owner,
            NEW_HTML,
            NEW_SUMMARY,
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
        )
    };
    assert!(FavoriteNoteRevision::can_structure_paragraphs(
        &prior, owner
    ));
    assert!(!FavoriteNoteRevision::can_structure_paragraphs(
        &prior,
        "other-owner"
    ));
    assert!(revision()
        .unwrap()
        .bind(body_upload(NEW_HTML, "fixture.media"))
        .is_err());
    let edit = revision()
        .unwrap()
        .bind(body_upload(NEW_HTML, "fixture.paragraph"))
        .unwrap();
    assert_eq!(edit.id(), prior.id);
    let xml = edit.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<version >8</version>"));
    assert!(xml.contains("<desc>after &amp; reviewed</desc>"));
    assert!(xml.contains("<title>not changed</title>"));
    assert!(xml.contains(MEDIA));
    assert!(xml.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
    let verified = Detail {
        sequence: prior.sequence + 1,
        content: xml.as_bytes().to_vec(),
        ..copy_detail(&prior)
    };
    assert!(edit.matches_readback(&verified, owner, &device));
    assert!(!edit.matches_readback(
        &Detail {
            content: xml.replace("not changed", "unexpected title").into_bytes(),
            ..copy_detail(&verified)
        },
        owner,
        &device
    ));
    assert!(!edit.matches_readback(
        &Detail {
            sequence: prior.sequence,
            ..verified
        },
        owner,
        &device
    ));
}

#[test]
pub(super) fn favorites_note_block_revision_preserves_summary_or_removes_only_its_pair() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let prior = link_structure_fixture(owner, false, "");
    let with_divider = std::str::from_utf8(LINK_STRUCTURE_LINK_HTML)
        .unwrap()
        .replace("</body>", "<hr/></body>");
    let checked = FavoriteNoteRevision::prepare_block_structure(
        &prior,
        owner,
        with_divider.as_bytes(),
        None,
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
    .bind(body_upload(with_divider.as_bytes(), "fixture.block-body"))
    .unwrap();
    let xml = checked.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<desc>before &amp; note</desc>"));
    let prior_xml = std::str::from_utf8(&prior.content).unwrap();
    let prior_summary = prior_xml
        .split("<dataitem datatype='1'")
        .nth(1)
        .unwrap()
        .split_once("</dataitem>")
        .unwrap()
        .0;
    assert!(xml.contains(&format!("<dataitem datatype='1'{prior_summary}</dataitem>")));
    assert!(xml.contains(MEDIA));

    let mut no_media = copy_detail(&prior);
    no_media.content = std::str::from_utf8(&prior.content)
        .unwrap()
        .replace(MEDIA, "")
        .replace("count='3'", "count='2'")
        .into_bytes();
    let only_divider =
        b"<html><head><meta charset=\"utf-8\"></head><body><p></p><hr/></body></html>";
    assert!(canonical_divider_body(only_divider));
    assert!(canonical_divider_body(b"<p></p><hr/><hr>"));
    for invalid in [
        "<html><body></body></html>",
        "<p></p>",
        "<p>left</p>",
        "<body><hr style='display:none'/></body>",
        "<body><p><hr/></p></body>",
        "<body><hr/><script/></body>",
        "<body><hr><hr /></body>",
        "<body><hr/><wn-todo checked='0'>text</wn-todo></body>",
    ] {
        assert!(!canonical_divider_body(invalid.as_bytes()), "{invalid}");
        assert!(FavoriteNoteRevision::prepare_block_structure(
            &no_media,
            owner,
            invalid.as_bytes(),
            Some(""),
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
        )
        .is_err());
    }
    let plan = FavoriteNoteRevision::prepare_block_structure(
        &no_media,
        owner,
        only_divider,
        Some(""),
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
    .bind(body_upload(only_divider, "fixture.divider"))
    .unwrap();
    let xml = plan.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<title>not changed</title>"));
    assert!(xml.contains("<datalist count='1'>"));
    assert!(!xml.contains("<desc>") && !xml.contains("htmlid='-1'"));
    let saved_divider = Detail {
        sequence: no_media.sequence + 1,
        content: xml.as_bytes().to_vec(),
        ..no_media
    };
    assert!(plan.matches_readback(&saved_divider, owner, &device));
    assert!(FavoriteNoteRevision::can_structure_blocks(
        &saved_divider,
        owner
    ));
    assert!(!FavoriteNoteRevision::can_structure_paragraphs(
        &saved_divider,
        owner
    ));
    let html = b"<body><wn-todo checked=\"1\">new task</wn-todo><hr/></body>";
    let next = FavoriteNoteRevision::prepare_block_structure(
        &saved_divider,
        owner,
        html,
        Some("new task"),
        NEW_SUMMARY_ID,
        "dddddddddddddddddddddddddddddddd",
    )
    .unwrap()
    .bind(body_upload(html, "fixture.todo"))
    .unwrap();
    let xml = next.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<desc>new task</desc>"));
    assert!(xml.contains("<datalist count='2'>"));
}

#[test]
pub(super) fn favorites_link_structure_refuses_ambiguous_revision_shapes_and_last_content_removal()
{
    let owner = "owner-fixture";
    let prior = link_structure_fixture(owner, false, "");
    let old = std::str::from_utf8(&prior.content).unwrap();
    for unsupported in [
        old.replace("fixture.media", "fixture.old"),
        old.replace("fixture.media", "https://example.invalid/media"),
        old.replace(
            "</datadesc>",
            "</datadesc><opaque-property>1</opaque-property>",
        ),
        old.replace("</desc>", "</desc><desc>duplicate</desc>"),
        old.replace("<desc>before &amp; note</desc>", ""),
        old.replace(MEDIA, "").replace(
            "<datalist count='3'>",
            &format!("<datalist count='3'>{MEDIA}"),
        ),
    ] {
        assert!(!FavoriteNoteRevision::can_structure_links(
            &Detail {
                content: unsupported.into_bytes(),
                ..copy_detail(&prior)
            },
            owner,
        ));
    }
    assert!(!FavoriteNoteRevision::can_structure_links(
        &Detail {
            sequence: 0,
            ..copy_detail(&prior)
        },
        owner
    ));
    assert!(!FavoriteNoteRevision::can_structure_links(
        &Detail {
            sequence: u32::MAX,
            ..copy_detail(&prior)
        },
        owner
    ));
    assert!(!FavoriteNoteRevision::can_structure_links(
        &prior,
        "other-account"
    ));
    let only_link = Detail {
        content: old
            .replace(MEDIA, "")
            .replace("count='3'", "count='2'")
            .into_bytes(),
        ..copy_detail(&prior)
    };
    assert!(FavoriteNoteRevision::can_structure_links(&only_link, owner));
    assert!(FavoriteNoteRevision::prepare_link_structure(
        &only_link,
        owner,
        b"<html><body></body></html>",
        "",
        NEW_BODY_ID,
        "",
    )
    .is_err());
    let no_summary = link_structure_fixture(owner, true, "");
    assert!(FavoriteNoteRevision::prepare_link_structure(
        &no_summary,
        owner,
        LINK_STRUCTURE_LINK_HTML,
        "before & note",
        NEW_BODY_ID,
        "",
    )
    .is_err());
    assert!(FavoriteNoteRevision::prepare_link_structure(
        &prior,
        owner,
        LINK_STRUCTURE_MEDIA_HTML,
        " \n",
        NEW_BODY_ID,
        "",
    )
    .is_err());
    let revised = String::from_utf8(LINK_STRUCTURE_LINK_HTML.to_vec())
        .unwrap()
        .replace("before &amp; note", "updated &amp; label");
    let retained = FavoriteNoteRevision::prepare_link_structure(
        &prior,
        owner,
        revised.as_bytes(),
        "updated & label",
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
    .bind(body_upload(revised.as_bytes(), "fixture.link-update"))
    .unwrap()
    .revised_xml(owner, &[16; 16])
    .unwrap();
    assert!(retained.contains("<desc>updated &amp; label</desc>"));
    assert!(retained.contains("<datalist count='3'>"));
    assert!(retained.contains(MEDIA));
}

pub(super) fn copy_detail(detail: &Detail) -> Detail {
    Detail {
        id: detail.id,
        sequence: detail.sequence,
        updated: detail.updated,
        deleted: detail.deleted,
        content: detail.content.clone(),
    }
}

pub(super) fn todo_fixture(owner: &str, summaryless: bool) -> (Detail, Vec<u8>, Vec<u8>) {
    let detail = prior(owner, "");
    let item =
        "<object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object>";
    let html = format!(
        "<html><body><wn-todo checked=\"0\">before &amp; note</wn-todo>{}</body></html>",
        if summaryless { "" } else { item },
    );
    let mut xml = std::str::from_utf8(&detail.content).unwrap().to_owned();
    if summaryless {
        xml = xml
            .replace(MEDIA, "")
            .replace("<desc>before &amp; note</desc>", "")
            .replace("<dataitem datatype='1' dataid='33333333333333333333333333333333' htmlid='-1'><datadesc>before &amp; note</datadesc></dataitem>", "")
            .replace("count='3'", "count='1'");
    } else {
        xml = xml
            .replace("<desc>before &amp; note</desc>", "<desc>before &#38; note</desc>")
            .replace("<datadesc>before &amp; note</datadesc>", "<datadesc>before &#x26; note</datadesc>")
            .replace("</datafmt><cdn_dataurl>fixture.media</cdn_dataurl>", "</datafmt><cdn_dataurl>fixture.media</cdn_dataurl><cdn_thumburl>fixture.preview</cdn_thumburl>");
    }
    xml = xml
        .replace("<fullsize>148", &format!("<fullsize>{}", html.len()))
        .replace(
            "12121212121212121212121212121212",
            &hex::encode(crypto::md5_array(html.as_bytes())),
        )
        .replace(
            "</taglist>",
            "</taglist><known-preserved attr='keep'>raw &amp; unchanged</known-preserved>",
        );
    let checked = html.replace("checked=\"0\"", "checked=\"1\"").into_bytes();
    (
        Detail {
            content: xml.into_bytes(),
            ..detail
        },
        html.into_bytes(),
        checked,
    )
}

#[allow(dead_code)]
pub(crate) fn todo_prior(owner: &str) -> Detail {
    todo_fixture(owner, false).0
}

#[allow(dead_code)]
pub(crate) fn todo_plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    let (_, _, revised) = todo_fixture(owner, false);
    FavoriteNoteRevision::prepare_todo_state(prior, owner, &revised, NEW_BODY_ID)
        .unwrap()
        .bind(body_upload(&revised, "fixture.toggle"))
        .unwrap()
}

#[test]
pub(super) fn favorites_todo_state_retains_summary_datum_and_byte_exact_other_rows() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let (prior, original, revised) = todo_fixture(owner, false);
    assert_eq!(original.len(), revised.len());
    assert_eq!(
        original
            .iter()
            .copied()
            .zip(revised.iter().copied())
            .filter(|(old, new)| old != new)
            .collect::<Vec<_>>(),
        [(b'0', b'1')]
    );
    assert!(FavoriteNoteRevision::can_toggle_todos(&prior, owner));
    assert!(!FavoriteNoteRevision::can_toggle_todos(
        &prior,
        "other-account"
    ));
    let prepare =
        |bytes: &[u8], id: &str| FavoriteNoteRevision::prepare_todo_state(&prior, owner, bytes, id);
    assert!(prepare(&original, NEW_BODY_ID).is_err());
    assert!(prepare(&revised[..revised.len() - 1], NEW_BODY_ID).is_err());
    for id in [
        "22222222222222222222222222222222",
        "33333333333333333333333333333333",
        "44444444444444444444444444444444",
    ] {
        assert!(prepare(&revised, id).is_err());
    }
    assert!(prepare(&revised, NEW_BODY_ID)
        .unwrap()
        .bind(body_upload(&original, "fixture.toggle"))
        .is_err());
    for locator in ["fixture.old", "fixture.media", "fixture.preview"] {
        assert!(prepare(&revised, NEW_BODY_ID)
            .unwrap()
            .bind(body_upload(&revised, locator))
            .is_err());
    }
    let call = prepare(&revised, NEW_BODY_ID)
        .unwrap()
        .bind(body_upload(&revised, "fixture.toggle"))
        .unwrap();
    assert!(call.matches_prior(&prior));
    assert!(!call.matches_prior(&Detail {
        sequence: prior.sequence + 1,
        ..copy_detail(&prior)
    }));
    let versioned = call.revised_xml(owner, &device).unwrap();
    for exact in [
        "<version >8</version>",
        "<desc>before &#38; note</desc>",
        "<dataitem datatype='1' dataid='33333333333333333333333333333333' htmlid='-1'><datadesc>before &#x26; note</datadesc></dataitem>",
        "<dataitem htmlid='WeNote_1' dataid='44444444444444444444444444444444' datatype='2'><datafmt>jpg</datafmt><cdn_dataurl>fixture.media</cdn_dataurl><cdn_thumburl>fixture.preview</cdn_thumburl><!-- keep spacing and metadata --><unknown>pin&amp;same</unknown></dataitem>",
        "<taglist><tag>preserve &amp; exactly</tag></taglist>",
        "<known-preserved attr='keep'>raw &amp; unchanged</known-preserved>",
        "<cdn_dataurl>fixture.toggle</cdn_dataurl>",
    ] {
        assert!(versioned.contains(exact), "{exact}");
    }
    let request = p::decode(&call.encode(b"BASE", owner, &device).unwrap()).unwrap();
    assert_eq!(p::scalar(&request, 2).unwrap(), u64::from(prior.id));
    assert_eq!(p::scalar(&request, 3).unwrap(), 1);
    assert_eq!(p::data(&request, 7).unwrap(), versioned.as_bytes());
    let good = Detail {
        content: versioned.as_bytes().to_vec(),
        sequence: prior.sequence + 1,
        ..copy_detail(&prior)
    };
    assert!(call.matches_readback(&good, owner, &device));
    for stale in [0, prior.sequence - 1, prior.sequence] {
        assert!(!call.matches_readback(
            &Detail {
                sequence: stale,
                ..copy_detail(&good)
            },
            owner,
            &device
        ));
    }
    for rows in [
        versioned.replace("fixture.toggle", "fixture.old"),
        versioned.replace("33333333333333333333333333333333", NEW_SUMMARY_ID),
        versioned.replace("fixture.preview", "fixture.other"),
        versioned.replace("<version >8", "<version >7"),
    ] {
        assert!(!call.matches_readback(
            &Detail {
                content: rows.into_bytes(),
                ..copy_detail(&good)
            },
            owner,
            &device
        ));
    }
    assert!(!call.matches_readback(
        &Detail {
            id: prior.id + 1,
            ..copy_detail(&good)
        },
        owner,
        &device
    ));
    assert!(!call.matches_readback(&good, "other-account", &device));
}

#[test]
pub(super) fn favorites_todo_text_requires_new_sequence_and_no_prior_resource_alias() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let (prior, _, checked) = todo_fixture(owner, false);
    let revised = std::str::from_utf8(&checked)
        .unwrap()
        .replace("before &amp; note", "after &amp; reviewed");
    assert!(revised.contains("<wn-todo checked=\"1\">after &amp; reviewed</wn-todo>"));
    let prepare = |detail: &Detail| {
        FavoriteNoteRevision::prepare_todo_text(
            detail,
            owner,
            revised.as_bytes(),
            "after & reviewed",
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
        )
    };
    assert!(prepare(&todo_fixture(owner, true).0).is_err());
    assert!(prepare(&Detail {
        sequence: u32::MAX,
        ..copy_detail(&prior)
    })
    .is_err());
    for locator in ["fixture.old", "fixture.media", "fixture.preview"] {
        assert!(prepare(&prior)
            .unwrap()
            .bind(body_upload(revised.as_bytes(), locator))
            .is_err());
    }
    let call = prepare(&prior)
        .unwrap()
        .bind(body_upload(revised.as_bytes(), "fixture.todo-text"))
        .unwrap();
    assert!(call.matches_prior(&prior));
    let xml = call.revised_xml(owner, &device).unwrap();
    let old_xml = std::str::from_utf8(&prior.content).unwrap();
    let old_image = "<dataitem htmlid='WeNote_1' dataid='44444444444444444444444444444444' datatype='2'><datafmt>jpg</datafmt><cdn_dataurl>fixture.media</cdn_dataurl><cdn_thumburl>fixture.preview</cdn_thumburl><!-- keep spacing and metadata --><unknown>pin&amp;same</unknown></dataitem>";
    assert!(old_xml.contains(old_image) && xml.contains(old_image));
    assert!(xml.contains(&format!("dataid='{NEW_BODY_ID}' htmlid='WeNoteHtmlFile'")));
    assert!(xml.contains(&format!(
        "dataid='{NEW_SUMMARY_ID}' htmlid='-1'><datadesc>after &amp; reviewed</datadesc>"
    )));
    assert!(xml.contains("<desc>after &amp; reviewed</desc>"));
    assert!(xml.contains("<cdn_dataurl>fixture.todo-text</cdn_dataurl>"));
    let readback = Detail {
        sequence: prior.sequence + 1,
        content: xml.as_bytes().to_vec(),
        ..copy_detail(&prior)
    };
    assert!(call.matches_readback(&readback, owner, &device));
    assert!(!call.matches_readback(
        &Detail {
            sequence: prior.sequence,
            ..copy_detail(&readback)
        },
        owner,
        &device
    ));
    assert!(!call.matches_readback(
        &Detail {
            content: xml
                .replace("<desc>after &amp; reviewed</desc>", "<desc>other</desc>")
                .into_bytes(),
            ..copy_detail(&readback)
        },
        owner,
        &device
    ));
}
