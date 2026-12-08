use super::tests_a::*;
use super::*;
use crate::favorites_note::safe_route::packet_test_route;
use crate::favorites_note::{
    FavoriteStorageDocumentPacket, MixedNoteMediaFormat, MixedNoteOriginalUpload,
    MixedNoteThumbnailUpload,
};
use crate::media::{pack_cdn, CdnFields};

pub(crate) const NEW_BODY_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const NEW_SUMMARY_ID: &str = "cccccccccccccccccccccccccccccccc";
pub(crate) const NEW_HTML: &[u8] = b"<html><body><p>after &amp; reviewed</p><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
const NEW_SUMMARY: &str = "after & reviewed";
const MEDIA: &str = "<dataitem htmlid='WeNote_1' dataid='44444444444444444444444444444444' datatype='2'><datafmt>jpg</datafmt><cdn_dataurl>fixture.media</cdn_dataurl><!-- keep spacing and metadata --><unknown>pin&amp;same</unknown></dataitem>";
const OLD_VIDEO: &str = "<dataitem datatype=\"4\" dataid=\"55555555555555555555555555555555\" htmlid=\"WeNote_4\"><datafmt>.mp4</datafmt> <cdn_dataurl>fixture.video</cdn_dataurl><cdn_thumburl>fixture.preview</cdn_thumburl><duration>733</duration></dataitem>";
const OLD_REMOVE: &str = "<dataitem datatype='2' dataid='99999999999999999999999999999999' htmlid='WeNote_9'><datafmt>png</datafmt><cdn_dataurl>fixture.removed</cdn_dataurl></dataitem>";
const NEW_ASSET_ID: &str = "dddddddddddddddddddddddddddddddd";
const LAYOUT_HTML: &[u8] = b"<html><body><p>before &amp; note</p><object data-type=\"4\" id=\"WeNote_4\" name=\"WeNote_4\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
const EMPTY_LAYOUT_HTML: &[u8] = b"<html><body><p>before &amp; note</p></body></html>";
const TWO_ADDITIONS_HTML: &[u8] = b"<html><body><p>before &amp; note</p><object data-type=\"2\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"4\" id=\"WeNote_2\" name=\"WeNote_2\" class=\"item item-\"></object></body></html>";
const PURE_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"4\" id=\"WeNote_4\" name=\"WeNote_4\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_1\" name=\"WeNote_1\" class=\"item item-\"></object></body></html>";
const PURE_FORBIDDEN_SUMMARY_ROW: &str = "<dataitem datatype='1' dataid='33333333333333333333333333333333' htmlid='-1'><datadesc>before &#38; note</datadesc></dataitem>";
const OLD_LOCATION: &str = concat!(
    "<dataitem htmlid='WeNote_6' dataid='66666666666666666666666666666666' datatype='6'>\n",
    "<datatitle>旧 &amp; 地点</datatitle> <locitem><lng>+103.8200</lng><lat>-0.0000</lat>",
    "<scale>1.50e1</scale><label>原样 &#38; 字段</label><poiid>opaque-native-id</poiid></locitem> </dataitem>"
);
const LOCATION_PRIOR_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
const LOCATION_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
const LOCATION_REPLACED_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object></body></html>";
const LOCATION_MIXED_HTML: &[u8] = b"<html><body><object data-type=\"6\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object><object data-type=\"2\" id=\"WeNote_2\" name=\"WeNote_2\" class=\"item item-\"></object></body></html>";
const OLD_PDF: &str = concat!(
    "<dataitem htmlid='WeNote_6' dataid='66666666666666666666666666666666' datatype='8'>\n",
    "<datatitle>季度 &amp; 税单.PDF</datatitle><datafmt>.pdf</datafmt><cdn_encryver>0</cdn_encryver>",
    "<cdn_dataurl>fixture.pdf-old</cdn_dataurl><cdn_datakey>7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b</cdn_datakey>",
    "<fullsize>256</fullsize><fullmd5>13131313131313131313131313131313</fullmd5>",
    "<head256md5>14141414141414141414141414141414</head256md5> </dataitem>"
);
const PDF_LAYOUT_HTML: &[u8] = b"<html><body><object data-type=\"8\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object><object data-type=\"8\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
const PDF_ONLY_NEW_HTML: &[u8] = b"<html><body><object data-type=\"8\" id=\"WeNote_8\" name=\"WeNote_8\" class=\"item item-\"></object></body></html>";
const PDF_TEXT_HTML: &[u8] = b"<html><body><p>after &amp; reviewed</p><object data-type=\"8\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";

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

fn prepare(prior: &Detail, owner: &str) -> FavoriteNoteRevision {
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

fn body_upload(html: &[u8], locator: &str) -> NoteDocumentUpload {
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
const VOICE_REVISED: &[u8] = concat!(
    "<html><body><p>after &amp; reviewed</p>",
    "<object data-type=\"3\" id=\"WeNote_3\" name=\"WeNote_3\" class=\"item item-\"></object>",
    "</body></html>"
)
.as_bytes();
const VOICE_OWNER: &str = "fixture-voice-owner";
const VOICE_KEY: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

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

fn retained_voice_prior(rows: &str, count: u8) -> Detail {
    let mut detail = prior(VOICE_OWNER, "");
    detail.content = std::str::from_utf8(&detail.content)
        .unwrap()
        .replace(MEDIA, rows)
        .replace("count='3'", &format!("count='{count}'"))
        .into_bytes();
    detail
}

fn prepare_retained_voice(prior: &Detail) -> Result<FavoriteNoteRevision> {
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
fn favorites_todo_state_admits_body_only_without_weakening_legacy_revision_modes() {
    let owner = "owner-fixture";
    let (prior, _, revised) = todo_fixture(owner, true);
    assert!(FavoriteNoteRevision::can_toggle_todos(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit_layout(&prior, owner));
    let call = FavoriteNoteRevision::prepare_todo_state(&prior, owner, &revised, NEW_BODY_ID)
        .unwrap()
        .bind(body_upload(&revised, "fixture.toggle"))
        .unwrap();
    let device = [16; 16];
    let xml = call.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<datalist count='1'>"));
    assert!(!xml.contains("<desc"));
    assert!(!xml.contains("htmlid='-1'"));
    assert!(!xml.contains(NEW_SUMMARY_ID));
    assert!(call.matches_readback(
        &Detail {
            content: xml.as_bytes().to_vec(),
            sequence: prior.sequence + 1,
            ..copy_detail(&prior)
        },
        owner,
        &device
    ));
    for invalid in [
        Detail {
            sequence: 0,
            ..copy_detail(&prior)
        },
        Detail {
            sequence: u32::MAX,
            ..copy_detail(&prior)
        },
        Detail {
            deleted: true,
            ..copy_detail(&prior)
        },
        Detail {
            content: std::str::from_utf8(&prior.content)
                .unwrap()
                .replace("</version>", "</version><desc>not paired</desc>")
                .into_bytes(),
            ..copy_detail(&prior)
        },
    ] {
        assert!(!FavoriteNoteRevision::can_toggle_todos(&invalid, owner));
    }
    let (media, _, _) = todo_fixture(owner, false);
    for malformed in [
        std::str::from_utf8(&media.content)
            .unwrap()
            .replace("fixture.media", "https://example.invalid/asset"),
        std::str::from_utf8(&media.content)
            .unwrap()
            .replace("fixture.preview", "/tmp/foreign"),
        std::str::from_utf8(&media.content)
            .unwrap()
            .replace("datatype='2'", "datatype='6'"),
    ] {
        assert!(!FavoriteNoteRevision::can_toggle_todos(
            &Detail {
                content: malformed.into_bytes(),
                ..copy_detail(&media)
            },
            owner
        ));
    }
}

pub(crate) fn layout_prior(owner: &str) -> Detail {
    let mut detail = prior(owner, "");
    detail.content = String::from_utf8(detail.content)
        .unwrap()
        .replace("count='3'", "count='5'")
        .replace(
            "</datalist>",
            &format!("\n<!-- preserve host whitespace -->{OLD_VIDEO}\n{OLD_REMOVE}</datalist>"),
        )
        .replace("before &amp; note", "before &#38; note")
        .into_bytes();
    detail
}

pub(crate) fn pure_layout_prior(owner: &str) -> Detail {
    let detail = layout_prior(owner);
    let content = String::from_utf8(detail.content)
        .unwrap()
        .replace("<desc>before &#38; note</desc>", "")
        .replace(PURE_FORBIDDEN_SUMMARY_ROW, "")
        .replace("count='5'", "count='4'")
        .into_bytes();
    Detail { content, ..detail }
}

#[allow(dead_code)]
pub(crate) fn pure_layout_plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    pure_layout_plan_with_summary_id(prior, owner, "")
}

fn pure_layout_plan_with_summary_id(
    prior: &Detail,
    owner: &str,
    summary_id: &str,
) -> FavoriteNoteReplacement {
    FavoriteNoteRevision::prepare_layout(
        prior,
        owner,
        PURE_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        summary_id,
        &[existing("WeNote_4"), existing("WeNote_1")],
    )
    .unwrap()
    .bind_layout(body_upload(PURE_LAYOUT_HTML, "fixture.layout"), Vec::new())
    .unwrap()
}

#[test]
fn favorites_media_only_layout_keeps_summary_absent_and_disallows_removing_last_content() {
    let owner = "owner-fixture";
    let prior = pure_layout_prior(owner);
    let exact = std::str::from_utf8(&prior.content).unwrap();
    assert!(FavoriteNoteRevision::can_edit_layout(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(FavoriteNoteRevision::prepare(
        &prior,
        owner,
        NEW_HTML,
        NEW_SUMMARY,
        NEW_BODY_ID,
        NEW_SUMMARY_ID
    )
    .is_err());
    assert!(FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        PURE_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        "",
        &[]
    )
    .is_err());
    assert!(FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        PURE_LAYOUT_HTML,
        "unreviewed text",
        NEW_BODY_ID,
        "",
        &[existing("WeNote_1")]
    )
    .is_err());
    assert!(FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        PURE_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        NEW_BODY_ID,
        &[existing("WeNote_1")]
    )
    .is_err());

    for bad in [
        exact.replace("</version>", "</version><desc/>"),
        exact.replace("</version>", "</version><desc>new summary</desc>"),
        exact.replace("count='4'", "count='5'").replace(
            "</datalist>",
            &format!("{PURE_FORBIDDEN_SUMMARY_ROW}</datalist>"),
        ),
        exact
            .replace(OLD_VIDEO, "")
            .replace(OLD_REMOVE, "")
            .replace(MEDIA, "")
            .replace("count='4'", "count='1'"),
        String::from_utf8(layout_prior(owner).content)
            .unwrap()
            .replace("before &#38; note", "  "),
    ] {
        let detail = Detail {
            content: bad.into_bytes(),
            ..prior
        };
        assert!(!FavoriteNoteRevision::can_edit_layout(&detail, owner));
        assert!(!FavoriteNoteRevision::can_edit(&detail, owner));
    }

    for summary_id in ["", NEW_SUMMARY_ID] {
        let plan = pure_layout_plan_with_summary_id(&prior, owner, summary_id);
        let device = [16; 16];
        let xml = plan.revised_xml(owner, &device).unwrap();
        assert!(xml.contains("count='3'") && xml.contains("<version >8</version>"));
        assert!(xml.contains(OLD_VIDEO) && xml.contains(MEDIA) && !xml.contains("fixture.removed"));
        assert!(xml.find(OLD_VIDEO) < xml.find(MEDIA));
        assert!(
            !xml.contains("<desc") && !xml.contains("<datadesc") && !xml.contains(NEW_SUMMARY_ID)
        );
        assert!(xml.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
        for (new_xml, matches) in [
            (xml.to_string(), true),
            (xml.replace("</version>", "</version><desc/>"), false),
            (
                xml.replace(
                    "</datalist>",
                    &format!("{PURE_FORBIDDEN_SUMMARY_ROW}</datalist>"),
                ),
                false,
            ),
            (xml.replace("fixture.preview", "fixture.changed"), false),
        ] {
            let actual = Detail {
                content: new_xml.into_bytes(),
                ..prior
            };
            assert_eq!(plan.matches_readback(&actual, owner, &device), matches);
            let other = Detail { id: 43, ..actual };
            assert!(!plan.matches_readback(&other, owner, &device));
        }
    }
}

fn existing(html_id: &str) -> FavoriteNoteLayoutAsset {
    FavoriteNoteLayoutAsset::Existing {
        html_id: html_id.into(),
    }
}

fn addition(html_id: &str, data_id: &str, kind: MixedNoteMediaKind) -> FavoriteNoteLayoutAsset {
    FavoriteNoteLayoutAsset::New {
        reference: MixedNoteMediaRef {
            block_index: 2,
            html_id: html_id.into(),
            kind,
        },
        data_id: data_id.into(),
    }
}

fn uploaded(
    asset: &FavoriteNoteLayoutAsset,
    original: &str,
    thumb: &str,
) -> UploadedMixedNoteAttachment {
    let FavoriteNoteLayoutAsset::New { reference, data_id } = asset else {
        panic!("not new")
    };
    let fixture_jpeg = [255, 216, 255, 217];
    let fixture_mp4 = b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00";
    let (format, plaintext) = match reference.kind {
        MixedNoteMediaKind::Image => (MixedNoteMediaFormat::Jpeg, fixture_jpeg.as_slice()),
        MixedNoteMediaKind::Video => (MixedNoteMediaFormat::Mp4, fixture_mp4.as_slice()),
        MixedNoteMediaKind::File => unreachable!("use original-only PDF upload"),
    };
    let original = MixedNoteOriginalUpload::from_completed_transfer(
        format,
        original.into(),
        [7; 16],
        crypto::md5_array(plaintext),
        plaintext.len() as u32,
        plaintext,
    )
    .unwrap();
    let thumb = MixedNoteThumbnailUpload::from_completed_transfer(
        thumb.into(),
        [8; 16],
        crypto::md5_array(&fixture_jpeg),
        fixture_jpeg.len() as u32,
        &fixture_jpeg,
    )
    .unwrap();
    UploadedMixedNoteAttachment::bind(reference, data_id.clone(), original, thumb).unwrap()
}

fn uploaded_pdf(asset: &FavoriteNoteLayoutAsset, locator: &str) -> UploadedMixedNoteAttachment {
    let FavoriteNoteLayoutAsset::New { reference, data_id } = asset else {
        panic!("not new")
    };
    let mut pdf = [b' '; 256];
    pdf[..9].copy_from_slice(b"%PDF-1.7\n");
    pdf[251..].copy_from_slice(b"%%EOF");
    let original = MixedNoteOriginalUpload::from_completed_transfer(
        MixedNoteMediaFormat::Pdf,
        locator.into(),
        [7; 16],
        crypto::md5_array(&pdf),
        pdf.len() as u32,
        &pdf,
    )
    .unwrap();
    UploadedMixedNoteAttachment::bind_file(
        reference,
        data_id.clone(),
        "新 & 税单.pdf".into(),
        original,
    )
    .unwrap()
}

fn location_fixture(owner: &str, html: &[u8], summaryless: bool) -> Detail {
    let detail = prior(owner, "");
    let mut xml = std::str::from_utf8(&detail.content)
        .unwrap()
        .replace(MEDIA, OLD_LOCATION)
        .replace("<fullsize>148", &format!("<fullsize>{}", html.len()))
        .replace(
            "12121212121212121212121212121212",
            &hex::encode(crypto::md5_array(html)),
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

fn new_location(block_index: usize, html_id: &str, data_id: &str) -> FavoriteNoteLayoutAsset {
    let account_selection = Detail {
        id: 7, sequence: 1, updated: 1, deleted: false,
        content: b"<favitem type='6'><locitem><lng>-180</lng><lat>90</lat><scale>0.00</scale><poiname>New &amp; chosen</poiname></locitem></favitem>".to_vec(),
    };
    FavoriteNoteLayoutAsset::NewLocation {
        block_index,
        html_id: html_id.into(),
        data_id: data_id.into(),
        location: FavoriteNoteLocation::from_favorite_detail(&account_selection).unwrap(),
    }
}

pub(crate) fn location_layout_prior(owner: &str) -> Detail {
    location_fixture(owner, LOCATION_PRIOR_HTML, true)
}

pub(crate) fn location_layout_plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    FavoriteNoteRevision::prepare_layout(
        prior,
        owner,
        LOCATION_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        "",
        &[
            new_location(0, "WeNote_8", NEW_ASSET_ID),
            existing("WeNote_6"),
        ],
    )
    .unwrap()
    .bind_layout(
        body_upload(LOCATION_LAYOUT_HTML, "fixture.location-layout"),
        Vec::new(),
    )
    .unwrap()
}

#[test]
fn favorites_location_revision_adds_reorders_and_removes_without_extra_receipts() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let prior = location_layout_prior(owner);
    assert!(FavoriteNoteRevision::can_edit_layout(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(FavoriteNoteRevision::can_toggle_todos(&prior, owner)); // Structure only; HTML editor discovers tasks.
    let plan = location_layout_plan(&prior, owner);
    let xml = plan.revised_xml(owner, &device).unwrap();
    assert_eq!(plan.id(), prior.id);
    assert!(plan.matches_prior(&prior));
    assert!(!plan.matches_prior(&Detail {
        sequence: prior.sequence + 1,
        ..location_layout_prior(owner)
    }));
    assert!(xml.contains("<version >8</version>"));
    assert!(xml.contains("<datalist count='3'>"));
    assert!(!xml.contains("<desc>"));
    assert!(!xml.contains("htmlid='-1'"));
    assert_eq!(xml.matches("<cdn_dataurl>").count(), 1);
    assert!(xml.contains(OLD_LOCATION));
    assert!(xml.contains("<locitem><lng>-180</lng><lat>90</lat><scale>0.00</scale><poiname>New &amp; chosen</poiname></locitem>"));
    assert!(xml.find(NEW_ASSET_ID).unwrap() < xml.find(OLD_LOCATION).unwrap());
    let readback = |data: String| Detail {
        sequence: prior.sequence + 1,
        content: data.into_bytes(),
        ..location_layout_prior(owner)
    };
    assert!(plan.matches_readback(&readback(xml.to_string()), owner, &device));
    for altered in [
        xml.replace("<scale>0.00", "<scale>0"),
        xml.replace("htmlid='WeNote_6'", "htmlid='WeNote_9'"),
        xml.replace("opaque-native-id", "other"),
        xml.replace(OLD_LOCATION, ""),
    ] {
        assert!(!plan.matches_readback(&readback(altered), owner, &device));
    }
    assert!(FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        EMPTY_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        "",
        &[],
    )
    .is_err());
    let removed = FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        LOCATION_REPLACED_HTML,
        "",
        NEW_BODY_ID,
        "",
        &[new_location(0, "WeNote_8", NEW_ASSET_ID)],
    )
    .unwrap()
    .bind_layout(
        body_upload(LOCATION_REPLACED_HTML, "fixture.location-body"),
        Vec::new(),
    )
    .unwrap()
    .revised_xml(owner, &device)
    .unwrap();
    assert!(!removed.contains(OLD_LOCATION));
    assert!(removed.contains("<datalist count='2'>"));
}

#[test]
fn favorites_location_revision_keeps_exact_text_and_todo_location_row_and_refuses_uncertain_rows() {
    let owner = "owner-fixture";
    let html = "<html><body><p>before &amp; note</p><wn-todo checked=\"0\">existing</wn-todo><object data-type=\"6\" id=\"WeNote_6\" name=\"WeNote_6\" class=\"item item-\"></object></body></html>";
    let prior = location_fixture(owner, html.as_bytes(), false);
    assert!(FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(FavoriteNoteRevision::can_toggle_todos(&prior, owner));
    let revised = html.replace("before &amp; note", "after &amp; note");
    let device = [16; 16];
    let text = FavoriteNoteRevision::prepare(
        &prior,
        owner,
        revised.as_bytes(),
        "after & note",
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
    )
    .unwrap()
    .bind(body_upload(revised.as_bytes(), "fixture.location-text"))
    .unwrap()
    .revised_xml(owner, &device)
    .unwrap();
    assert!(text.contains(OLD_LOCATION));
    assert!(text.contains("<desc>after &amp; note</desc>"));
    let checked = html.replace("checked=\"0\"", "checked=\"1\"");
    let toggle =
        FavoriteNoteRevision::prepare_todo_state(&prior, owner, checked.as_bytes(), NEW_BODY_ID)
            .unwrap()
            .bind(body_upload(checked.as_bytes(), "fixture.location-todo"))
            .unwrap()
            .revised_xml(owner, &device)
            .unwrap();
    assert!(toggle.contains(OLD_LOCATION));
    assert!(toggle.contains("<desc>before &amp; note</desc>"));
    assert!(toggle.contains("dataid='33333333333333333333333333333333' htmlid='-1'"));
    assert!(toggle.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
    for row in [
        OLD_LOCATION.replace("htmlid='WeNote_6'", "htmlid='WeNote_06'"),
        OLD_LOCATION.replace(
            "dataid='66666666666666666666666666666666'",
            "dataid='33333333333333333333333333333333'",
        ),
        OLD_LOCATION.replace("datatype='6'", "datatype='3'"),
        OLD_LOCATION.replace("<scale>1.50e1</scale>", ""),
        OLD_LOCATION.replace("<locitem>", "<locitem xmlns='foreign'>"),
        OLD_LOCATION.replace(
            "<locitem>",
            "<cdn_dataurl>fixture.unscoped</cdn_dataurl><locitem>",
        ),
        OLD_LOCATION.replace("+103.8200", "Infinity"),
    ] {
        let rejected = Detail {
            content: std::str::from_utf8(&prior.content)
                .unwrap()
                .replace(OLD_LOCATION, &row)
                .into_bytes(),
            id: prior.id,
            sequence: prior.sequence,
            updated: prior.updated,
            deleted: prior.deleted,
        };
        assert!(!FavoriteNoteRevision::can_edit(&rejected, owner), "{row}");
        assert!(
            !FavoriteNoteRevision::can_edit_layout(&rejected, owner),
            "{row}"
        );
        assert!(
            !FavoriteNoteRevision::can_toggle_todos(&rejected, owner),
            "{row}"
        );
    }
}

#[test]
fn favorites_location_revision_rejects_collisions_and_reconciles_only_real_media_in_order() {
    let owner = "owner-fixture";
    let prior = location_layout_prior(owner);
    let prepare = |manifest: &[FavoriteNoteLayoutAsset]| {
        FavoriteNoteRevision::prepare_layout(
            &prior,
            owner,
            LOCATION_MIXED_HTML,
            "",
            NEW_BODY_ID,
            "",
            manifest,
        )
    };
    for manifest in [
        vec![new_location(0, "WeNote_6", NEW_ASSET_ID)],
        vec![new_location(0, "WeNote_08", NEW_ASSET_ID)],
        vec![new_location(0, "WeNote_8", NEW_BODY_ID)],
        vec![new_location(64, "WeNote_8", NEW_ASSET_ID)],
        vec![new_location(
            0,
            "WeNote_8",
            "66666666666666666666666666666666",
        )],
        vec![
            new_location(0, "WeNote_8", NEW_ASSET_ID),
            addition("WeNote_2", NEW_ASSET_ID, MixedNoteMediaKind::Image),
        ],
        vec![
            new_location(2, "WeNote_8", NEW_ASSET_ID),
            addition(
                "WeNote_2",
                "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                MixedNoteMediaKind::Image,
            ),
        ],
    ] {
        assert!(prepare(&manifest).is_err());
    }
    let manifest = [
        new_location(0, "WeNote_8", NEW_ASSET_ID),
        existing("WeNote_6"),
        addition(
            "WeNote_2",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            MixedNoteMediaKind::Image,
        ),
    ];
    assert!(prepare(&manifest)
        .unwrap()
        .bind_layout(
            body_upload(LOCATION_MIXED_HTML, "fixture.location-layout"),
            Vec::new(),
        )
        .is_err());
    assert!(prepare(&manifest)
        .unwrap()
        .bind_layout(
            body_upload(LOCATION_MIXED_HTML, "fixture.location-layout"),
            vec![uploaded(&manifest[2], "fixture.old", "fixture.thumb")],
        )
        .is_err());
    let xml = prepare(&manifest)
        .unwrap()
        .bind_layout(
            body_upload(LOCATION_MIXED_HTML, "fixture.location-layout"),
            vec![uploaded(&manifest[2], "fixture.image", "fixture.thumb")],
        )
        .unwrap()
        .revised_xml(owner, &[16; 16])
        .unwrap();
    assert!(xml.find(OLD_LOCATION).unwrap() < xml.find("fixture.image").unwrap());
    assert_eq!(xml.matches("<cdn_dataurl>").count(), 2);
}

fn pdf_prior(owner: &str, pure: bool) -> Detail {
    let detail = prior(owner, "");
    let mut xml = String::from_utf8(detail.content)
        .unwrap()
        .replace(MEDIA, OLD_PDF);
    if pure {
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
fn favorites_pdf_revision_preserves_exact_prior_row_and_refuses_uncertain_metadata() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let prior = pdf_prior(owner, false);
    assert!(FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(FavoriteNoteRevision::can_edit_layout(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit(&prior, "another-account"));
    let prepare = || {
        FavoriteNoteRevision::prepare(
            &prior,
            owner,
            PDF_TEXT_HTML,
            NEW_SUMMARY,
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
        )
        .unwrap()
    };
    assert!(prepare()
        .bind(body_upload(PDF_TEXT_HTML, "fixture.pdf-old"))
        .is_err());
    let plan = prepare()
        .bind(body_upload(PDF_TEXT_HTML, "fixture.new"))
        .unwrap();
    let xml = plan.revised_xml(owner, &device).unwrap();
    assert!(xml.contains(OLD_PDF));
    assert!(xml.contains("<desc>after &amp; reviewed</desc>"));
    assert!(xml.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
    for (old, new) in [
        (".pdf</datafmt>", "htm</datafmt>"),
        ("季度 &amp; 税单.PDF", "../税单.pdf"),
        (
            "<datatitle>",
            "<datatitle>another.pdf</datatitle><datatitle>",
        ),
        ("<datatitle>", "<datatitle role='not-native'>"),
        ("</datatitle>", " </datatitle>"),
        ("htmlid='WeNote_6'", "htmlid='WeNote_06'"),
        ("htmlid='WeNote_6'", "htmlid='WeNote_6' src='unknown'"),
        (
            "<datafmt>",
            "<cdn_thumburl>fixture.thumb</cdn_thumburl><datafmt>",
        ),
        ("<datafmt>", "<datastatus>1</datastatus><datafmt>"),
        ("<cdn_encryver>0", "<cdn_encryver>1"),
        ("fixture.pdf-old", "https://example.invalid/file.pdf"),
        ("fixture.pdf-old", "/tmp/file.pdf"),
        (
            "7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b",
            "00000000000000000000000000000000",
        ),
        ("<fullmd5>1313", "<fullmd5>zzzz"),
        ("<head256md5>1414", "<head256md5>1"),
        ("<fullsize>256", "<fullsize>255"),
        ("<fullsize>256", "<fullsize>0256"),
        ("<fullsize>256", "<fullsize>25165825"),
    ] {
        let malformed = Detail {
            content: String::from_utf8(prior.content.clone())
                .unwrap()
                .replace(old, new)
                .into_bytes(),
            ..prior
        };
        assert!(!FavoriteNoteRevision::can_edit(&malformed, owner), "{new}");
        assert!(
            !FavoriteNoteRevision::can_edit_layout(&malformed, owner),
            "{new}"
        );
    }
    let inclusive = Detail {
        content: String::from_utf8(prior.content.clone())
            .unwrap()
            .replace(".pdf</datafmt>", "pdf</datafmt>")
            .replace("<cdn_encryver>0</cdn_encryver>", "")
            .replace("<fullsize>256", "<fullsize>25165824")
            .into_bytes(),
        ..prior
    };
    assert!(FavoriteNoteRevision::can_edit_layout(&inclusive, owner));
}

#[test]
fn favorites_pdf_revision_reorders_adds_and_removes_on_same_summaryless_note() {
    let owner = "owner-fixture";
    let device = [16; 16];
    let prior = pdf_prior(owner, true);
    assert!(FavoriteNoteRevision::can_edit_layout(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit(&prior, owner));
    let prepare = |html: &[u8], manifest: &[FavoriteNoteLayoutAsset]| {
        FavoriteNoteRevision::prepare_layout(&prior, owner, html, "", NEW_BODY_ID, "", manifest)
    };
    assert!(prepare(EMPTY_LAYOUT_HTML, &[]).is_err());
    let manifest = [
        addition("WeNote_8", NEW_ASSET_ID, MixedNoteMediaKind::File),
        existing("WeNote_6"),
    ];
    for locator in ["fixture.pdf-old", "fixture.layout", "fixture.old"] {
        assert!(prepare(PDF_LAYOUT_HTML, &manifest)
            .unwrap()
            .bind_layout(
                body_upload(PDF_LAYOUT_HTML, "fixture.layout"),
                vec![uploaded_pdf(&manifest[0], locator)],
            )
            .is_err());
    }
    assert!(prepare(PDF_LAYOUT_HTML, &manifest)
        .unwrap()
        .bind_layout(body_upload(PDF_LAYOUT_HTML, "fixture.layout"), vec![],)
        .is_err());
    let bind = |html: &[u8], manifest: &[FavoriteNoteLayoutAsset]| {
        prepare(html, manifest)
            .unwrap()
            .bind_layout(
                body_upload(html, "fixture.layout"),
                vec![uploaded_pdf(&manifest[0], "fixture.pdf-new")],
            )
            .unwrap()
    };
    let plan = bind(PDF_LAYOUT_HTML, &manifest);
    let xml = plan.revised_xml(owner, &device).unwrap();
    assert_eq!(plan.id(), prior.id);
    assert!(plan.matches_prior(&prior));
    assert!(!plan.matches_prior(&Detail {
        id: prior.id,
        sequence: prior.sequence + 1,
        updated: prior.updated,
        deleted: false,
        content: prior.content.clone(),
    }));
    assert!(xml.contains(OLD_PDF));
    assert!(xml.find("fixture.pdf-new").unwrap() < xml.find(OLD_PDF).unwrap());
    assert!(xml.contains("<datatitle>新 &amp; 税单.pdf</datatitle><datafmt>pdf</datafmt>"));
    assert!(xml.contains("<datalist count='3'>"));
    for forbidden in ["<desc>", "htmlid='-1'", "cdn_thumb", "thumbfullsize"] {
        assert!(!xml.contains(forbidden));
    }
    for (content, expected) in [
        (xml.to_string(), true),
        (xml.replace("税单.pdf", "税单.PDF"), false),
        (xml.replace("fixture.pdf-old", "fixture.changed"), false),
        (xml.replace(OLD_PDF, ""), false),
    ] {
        let readback = Detail {
            content: content.into_bytes(),
            ..prior
        };
        assert_eq!(plan.matches_readback(&readback, owner, &device), expected);
        assert!(!plan.matches_readback(
            &Detail {
                id: prior.id + 1,
                ..readback
            },
            owner,
            &device
        ));
    }
    let removed = bind(PDF_ONLY_NEW_HTML, &manifest[..1])
        .revised_xml(owner, &device)
        .unwrap();
    assert!(!removed.contains("fixture.pdf-old"));
    assert!(removed.contains("fixture.pdf-new"));
    assert!(removed.contains("<datalist count='2'>"));
}

pub(crate) fn layout_plan(prior: &Detail, owner: &str) -> FavoriteNoteReplacement {
    let assets = [
        existing("WeNote_4"),
        addition("WeNote_8", NEW_ASSET_ID, MixedNoteMediaKind::Image),
        existing("WeNote_1"),
    ];
    FavoriteNoteRevision::prepare_layout(
        prior,
        owner,
        LAYOUT_HTML,
        "unused summary context",
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
        &assets,
    )
    .unwrap()
    .bind_layout(
        body_upload(LAYOUT_HTML, "fixture.layout"),
        vec![uploaded(&assets[1], "fixture.added", "fixture.added_thumb")],
    )
    .unwrap()
}

#[test]
fn favorites_layout_reorders_and_removes_only_selected_rows_and_preserves_text() {
    let owner = "owner-fixture";
    let prior = layout_prior(owner);
    let device = [16; 16];
    assert!(FavoriteNoteRevision::can_edit_layout(&prior, owner));
    let plan = layout_plan(&prior, owner);
    let xml = plan.revised_xml(owner, &device).unwrap();
    assert_eq!(plan.id(), prior.id);
    assert!(xml.contains(OLD_VIDEO) && xml.contains(MEDIA) && !xml.contains("fixture.removed"));
    assert!(xml.contains("<!-- preserve host whitespace -->"));
    assert!(xml.contains("<version >8</version>"));
    assert!(xml.contains("<datalist count='5'>"));
    assert!(xml.contains("<taglist><tag>preserve &amp; exactly</tag></taglist>"));
    assert!(xml.contains("<desc>before &#38; note</desc>"));
    assert!(xml.contains("<datadesc>before &#38; note</datadesc>"));
    assert!(!xml.contains("unused summary context"));
    assert!(xml.find(OLD_VIDEO) < xml.find("fixture.added"));
    assert!(xml.find("fixture.added_thumb") < xml.find(MEDIA));
    assert!(xml.contains(NEW_SUMMARY_ID) && xml.contains(NEW_ASSET_ID));
    for (revised, expected) in [
        (xml.to_string(), true),
        (xml.replace(OLD_VIDEO, OLD_REMOVE), false),
        (
            xml.replace("fixture.added_thumb", "fixture.other_thumb"),
            false,
        ),
        (xml.replace(MEDIA, ""), false),
        (
            xml.replace(OLD_VIDEO, "@SWAP@")
                .replace(MEDIA, OLD_VIDEO)
                .replace("@SWAP@", MEDIA),
            false,
        ),
    ] {
        let detail = Detail {
            content: revised.into_bytes(),
            ..prior
        };
        assert_eq!(plan.matches_readback(&detail, owner, &device), expected);
    }
    let edit = FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        EMPTY_LAYOUT_HTML,
        "",
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
        &[],
    )
    .unwrap()
    .bind_layout(
        body_upload(EMPTY_LAYOUT_HTML, "fixture.nomedia"),
        Vec::new(),
    )
    .unwrap();
    let xml = edit.revised_xml(owner, &device).unwrap();
    assert!(xml.contains("<datalist count='2'>"));
    assert!(!xml.contains("htmlid='WeNote_1'"));
    assert!(!xml.contains("fixture.video"));
    assert!(!xml.contains("fixture.removed"));
}

#[test]
fn favorites_layout_rejects_unreviewed_rows_wrong_order_and_unacknowledged_assets() {
    let owner = "owner-fixture";
    let prior = layout_prior(owner);
    let prepare = |assets: &[FavoriteNoteLayoutAsset]| {
        FavoriteNoteRevision::prepare_layout(
            &prior,
            owner,
            TWO_ADDITIONS_HTML,
            "",
            NEW_BODY_ID,
            NEW_SUMMARY_ID,
            assets,
        )
    };
    for bad in [
        vec![existing("WeNote_1"), existing("WeNote_1")],
        vec![existing("WeNote_7")],
        vec![addition(
            "WeNote_9",
            NEW_ASSET_ID,
            MixedNoteMediaKind::Image,
        )],
        vec![addition(
            "WeNote_8",
            "55555555555555555555555555555555",
            MixedNoteMediaKind::Video,
        )],
        vec![addition("WeNote_8", NEW_BODY_ID, MixedNoteMediaKind::Image)],
    ] {
        assert!(prepare(&bad).is_err());
    }
    let assets = [
        addition("WeNote_8", NEW_ASSET_ID, MixedNoteMediaKind::Image),
        addition(
            "WeNote_2",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            MixedNoteMediaKind::Video,
        ),
    ];
    let src = || uploaded(&assets[0], "fixture.added", "fixture.added_thumb");
    let other = || uploaded(&assets[1], "fixture.added2", "fixture.added_thumb2");
    for bad in [
        vec![],
        vec![src()],
        vec![other(), src()],
        vec![src(), other(), src()],
        vec![
            src(),
            uploaded(&assets[1], "fixture.removed", "fixture.added_thumb2"),
        ],
        vec![
            src(),
            uploaded(&assets[1], "fixture.added_thumb", "fixture.added_thumb2"),
        ],
    ] {
        assert!(prepare(&assets)
            .unwrap()
            .bind_layout(body_upload(TWO_ADDITIONS_HTML, "fixture.layout"), bad)
            .is_err());
    }
    assert!(prepare(&assets)
        .unwrap()
        .bind_layout(
            body_upload(TWO_ADDITIONS_HTML, "fixture.video"),
            vec![src(), other()]
        )
        .is_err());
    assert!(prepare(&assets)
        .unwrap()
        .bind_layout(
            body_upload(NEW_HTML, "fixture.different"),
            vec![src(), other()]
        )
        .is_err());
    assert!(prepare(&assets)
        .unwrap()
        .bind(body_upload(TWO_ADDITIONS_HTML, "fixture.layout"))
        .is_err());
    assert!(prepare(&assets)
        .unwrap()
        .bind_layout(
            body_upload(TWO_ADDITIONS_HTML, "fixture.layout"),
            vec![src(), other()]
        )
        .is_ok());
    let malformed = String::from_utf8(prior.content.clone())
        .unwrap()
        .replace("fixture.video", "https://example.invalid/clip");
    let prior = Detail {
        content: malformed.into_bytes(),
        ..prior
    };
    assert!(FavoriteNoteRevision::can_edit(&prior, owner));
    assert!(!FavoriteNoteRevision::can_edit_layout(&prior, owner));
}

#[test]
fn favorites_layout_appends_to_a_plain_prior_note_without_inventing_count() {
    let owner = "owner-fixture";
    let prior = prior(owner, "");
    let content = String::from_utf8(prior.content)
        .unwrap()
        .replace("count='3'", "")
        .replace(MEDIA, "")
        .into_bytes();
    let prior = Detail {
        content,
        id: prior.id,
        sequence: prior.sequence,
        updated: prior.updated,
        deleted: prior.deleted,
    };
    let assets = [
        addition("WeNote_8", NEW_ASSET_ID, MixedNoteMediaKind::Image),
        addition(
            "WeNote_2",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            MixedNoteMediaKind::Video,
        ),
    ];
    let plan = FavoriteNoteRevision::prepare_layout(
        &prior,
        owner,
        TWO_ADDITIONS_HTML,
        "",
        NEW_BODY_ID,
        NEW_SUMMARY_ID,
        &assets,
    )
    .unwrap()
    .bind_layout(
        body_upload(TWO_ADDITIONS_HTML, "fixture.layout"),
        vec![
            uploaded(&assets[0], "fixture.image", "fixture.image_thumb"),
            uploaded(&assets[1], "fixture.clip", "fixture.clip_thumb"),
        ],
    )
    .unwrap();
    let xml = plan.revised_xml(owner, &[16; 16]).unwrap();
    assert!(xml.contains("<datalist >"));
    assert!(!xml.contains("count="));
    assert!(xml.find("<datadesc>") < xml.find("fixture.image"));
    assert!(xml.find("fixture.image_thumb") < xml.find("fixture.clip"));
}

#[test]
fn favorite_note_revision_preserves_unrelated_xml_and_binds_readback() {
    let owner = "owner-fixture";
    let device = [13; 16];
    for old_device in ["", "<deviceid>AQEBAQEBAQEBAQEBAQEBAQ==</deviceid>"] {
        let prior = prior(owner, old_device);
        assert!(FavoriteNoteRevision::can_edit(&prior, owner));
        let plan = plan(&prior, owner);
        assert!(plan.matches_prior(&prior));
        let raw = plan.encode(&[8, 5], owner, &device).unwrap();
        assert!(plan.encode(&[8, 5], "other", &device).is_err());
        assert!(plan.encode(&[8, 5], owner, &[0; 15]).is_err());
        let f = p::decode(&raw).unwrap();
        assert_eq!(p::data(&f, 1).unwrap(), [8, 5]);
        assert_eq!(p::scalar(&f, 2).unwrap(), 42);
        assert_eq!(p::scalar(&f, 3).unwrap(), 1);
        assert_eq!(p::data(&f, 4).unwrap(), [8, 1, 16, 0]);
        assert_eq!(p::scalar(&f, 5).unwrap(), 0);
        assert!(p::optional_data(&f, 6).unwrap().is_none());
        let xml = std::str::from_utf8(p::data(&f, 7).unwrap()).unwrap();
        let expected_device = format!("<deviceid>{}</deviceid>", STANDARD.encode(device));
        let old_xml = std::str::from_utf8(&prior.content).unwrap();
        let expected = if old_device.is_empty() {
            old_xml.replacen("<source", &format!("{expected_device}<source"), 1)
        } else {
            old_xml.replace(old_device, &expected_device)
        };
        let key = hex::encode(plan.upload.revision_fields().unwrap().aes_key);
        let expected = expected
            .replace("<version >7</version>", "<version >8</version>")
            .replace("before &amp; note", "after &amp; reviewed")
            .replace("22222222222222222222222222222222", NEW_BODY_ID)
            .replace("33333333333333333333333333333333", NEW_SUMMARY_ID)
            .replace("fixture.old", "fixture.new")
            .replace("01010101010101010101010101010101", &key)
            .replace(
                "<fullsize>148</fullsize>",
                &format!("<fullsize>{}</fullsize>", NEW_HTML.len()),
            )
            .replace(
                "12121212121212121212121212121212",
                &hex::encode(crypto::md5_array(NEW_HTML)),
            )
            .replace(
                "13131313131313131313131313131313",
                &hex::encode(head256(NEW_HTML)),
            );
        assert_eq!(xml, expected);
        assert!(xml.contains(MEDIA));
        assert!(!plan.matches_readback(&prior, owner, &device));
        for (xml, expected) in [
            (
                expected.replace("<datalist count='3'>\n", "<datalist count=\"3\">\n\t "),
                true,
            ),
            (expected.replace("fixture.media", "changed.media"), false),
            (expected.replace("<version >8", "<version >9"), false),
            (expected.replace("after &amp; reviewed", "different"), false),
            (
                expected.replace("preserve &amp; exactly", "removed tag"),
                false,
            ),
            (expected.replace("fixture.new", "not.acknowledged"), false),
        ] {
            let readback = Detail {
                id: prior.id,
                updated: prior.updated + 1,
                sequence: prior.sequence + 1,
                deleted: false,
                content: xml.into_bytes(),
            };
            assert_eq!(plan.matches_readback(&readback, owner, &device), expected);
        }
    }
}

#[test]
fn favorite_note_revision_rejects_wrong_owner_unsupported_shape_or_unbound_receipt() {
    let prior = prior("owner-fixture", "");
    assert!(!FavoriteNoteRevision::can_edit(&prior, "other"));
    let old_xml = std::str::from_utf8(&prior.content).unwrap();
    for (old, new) in [
        (".htm", ".md"),
        ("type='18'", "type='1'"),
        ("sourcetype='6'", "sourcetype='1'"),
        ("<version >7</version>", "<version>4294967295</version>"),
        (
            "<version >7</version>",
            "<version>7</version><version>7</version>",
        ),
        (
            "<version >7</version>",
            "<deviceid>not base64</deviceid><version>7</version>",
        ),
        ("fixture.old", "https://example.invalid/old"),
        ("htmlid='WeNote_1'", "htmlid='-1'"),
        ("<head256md5>", "<other/><head256md5>"),
    ] {
        let content = old_xml.replace(old, new).into_bytes();
        assert!(
            !FavoriteNoteRevision::can_edit(&Detail { content, ..prior }, "owner-fixture"),
            "{new}"
        );
    }
    let digest = crypto::md5_array(NEW_HTML);
    let bytes = NEW_HTML.len() as u32;
    for upload in [
        NoteDocumentUpload::from_completed_transfer("fixture.new".into(), [1; 16], digest, bytes)
            .unwrap(),
        NoteDocumentUpload::from_verified_storage_reply(
            "fixture.new".into(),
            [1; 16],
            digest,
            bytes,
            [0; 32],
        )
        .unwrap(),
        NoteDocumentUpload::from_verified_storage_reply(
            "fixture.old".into(),
            [1; 16],
            digest,
            bytes,
            crypto::sha256_array(NEW_HTML),
        )
        .unwrap(),
    ] {
        assert!(prepare(&prior, "owner-fixture").bind(upload).is_err());
    }
    for bad_id in [
        NEW_SUMMARY_ID,
        "44444444444444444444444444444444",
        "11111111111111111111111111111111",
    ] {
        assert!(FavoriteNoteRevision::prepare(
            &prior,
            "owner-fixture",
            NEW_HTML,
            NEW_SUMMARY,
            bad_id,
            NEW_SUMMARY_ID
        )
        .is_err());
    }
}
