use super::*;

// The pat system message as the official 4.1.13.26 client receives it: the
// sender's copy captured from a CGI 849 reply has exactly this layout (four
// blank lines either side of <template>, CDATA suffix and template), and the
// receive path parses the same elements. Identities are synthetic.
fn sysmsg(from: &str, chat: &str, patted: &str, template: &str) -> String {
    format!(
        "<sysmsg type=\"pat\">\n<pat>\n  <fromusername>{from}</fromusername>\n  <chatusername>{chat}</chatusername>\n  <pattedusername>{patted}</pattedusername>\n  <patsuffix><![CDATA[]]></patsuffix>\n  <patsuffixversion>0</patsuffixversion>\n\n\n\n\n  <template><![CDATA[{template}]]></template>\n\n\n\n\n</pat>\n</sysmsg>"
    )
}

fn add_message(from: &str, to: &str, content: &str) -> AddMessage {
    let outgoing = from == "synthetic_self";
    AddMessage {
        from: from.into(),
        to: to.into(),
        peer: if outgoing { to.into() } else { from.into() },
        sender_id: (!from.ends_with("@chatroom")).then(|| from.into()),
        outgoing,
        server_message_id: Some("7000000000000000001".into()),
        numbered1: 1,
        message_type: 10002,
        content: content.as_bytes().to_vec(),
        content_text: Some(content.into()),
        numbered6: 3,
        numbered7: 0,
        inline_data: vec![],
        created_at: 1_800_000_000,
        msgsource: Some(b"<msgsource><tmp_node/></msgsource>".to_vec()),
        opaque11: None,
        numbered13: Some(9),
        server_sequence: Some(9),
        raw: vec![],
    }
}

#[test]
fn sysmsg_parses_direct_and_group_prefixed_forms() {
    let xml = sysmsg(
        "wxid_peer",
        "synthetic_self",
        "synthetic_self",
        "\"${wxid_peer}\" tickled me",
    );
    let info = parse_sysmsg(&xml).unwrap();
    assert_eq!(
        info,
        PatInfo {
            from: "wxid_peer".into(),
            chat: "synthetic_self".into(),
            patted: "synthetic_self".into(),
            suffix: String::new(),
            suffix_version: "0".into(),
            template: "\"${wxid_peer}\" tickled me".into(),
        }
    );
    // The official loader skips document text before the root element, so a
    // member prefix or a room prefix is not read as the sender.
    for prefix in ["wxid_member:\n", "1234@chatroom:\n", ""] {
        assert_eq!(parse_sysmsg(&format!("{prefix}{xml}")).unwrap(), info);
    }
    for bad in [
        xml.replace("type=\"pat\"", "type=\"revokemsg\""),
        xml.replace("<fromusername>wxid_peer</fromusername>", ""),
        xml.replace("wxid_peer</fromusername>", "two words</fromusername>"),
        xml.replace("<patsuffixversion>0", "<patsuffixversion>x"),
        xml.replace("</pat>", "</pat><pat/>"),
        format!("{}:\n{xml}", "x".repeat(600)),
        format!("<!DOCTYPE sysmsg>{xml}"),
    ] {
        assert!(parse_sysmsg(&bad).is_none(), "{bad}");
    }
}

#[test]
fn incoming_pat_derives_the_official_row_identities() {
    let direct = sysmsg("wxid_peer", "synthetic_self", "synthetic_self", "x");
    let pat = incoming_pat(
        &add_message("wxid_peer", "synthetic_self", &direct),
        "synthetic_self",
    )
    .unwrap();
    assert_eq!(
        (
            pat.thread.as_str(),
            pat.from.as_str(),
            pat.to.as_str(),
            pat.sender.as_str()
        ),
        ("wxid_peer", "wxid_peer", "synthetic_self", "wxid_peer")
    );
    let group = format!(
        "wxid_member:\n{}",
        sysmsg("wxid_member", "1234@chatroom", "synthetic_self", "x")
    );
    let pat = incoming_pat(
        &add_message("1234@chatroom", "synthetic_self", &group),
        "synthetic_self",
    )
    .unwrap();
    // A group pat row has no sender, and both endpoints are the room.
    assert_eq!(
        (
            pat.thread.as_str(),
            pat.from.as_str(),
            pat.to.as_str(),
            pat.sender.as_str()
        ),
        ("1234@chatroom", "1234@chatroom", "1234@chatroom", "")
    );
    // The account's own pat from another device goes in chatusername's table.
    let own = sysmsg("synthetic_self", "1234@chatroom", "wxid_member", "x");
    let pat = incoming_pat(
        &add_message("synthetic_self", "1234@chatroom", &own),
        "synthetic_self",
    )
    .unwrap();
    assert_eq!(
        (pat.thread.as_str(), pat.sender.as_str()),
        ("1234@chatroom", "synthetic_self")
    );
    let mut missing_sequence = add_message("wxid_peer", "synthetic_self", &direct);
    missing_sequence.server_sequence = None;
    assert!(incoming_pat(&missing_sequence, "synthetic_self").is_none());
    let mut other_type = add_message("wxid_peer", "synthetic_self", &direct);
    other_type.message_type = 10000;
    assert!(incoming_pat(&other_type, "synthetic_self").is_none());
}

#[test]
fn render_fills_placeholders_like_the_official_pattern() {
    let names = |id: &str| format!("<{id}>");
    assert_eq!(
        render("\"${a}\" 拍了拍 \"${b}\" 的头", names),
        "\"<a>\" 拍了拍 \"<b>\" 的头"
    );
    assert_eq!(render("I tickled ${wxid_x}", names), "I tickled <wxid_x>");
    // `.+?` needs a character and stays on one line.
    assert_eq!(render("${} and ${a\n}", names), "${} and ${a\n}");
    assert_eq!(render("${}} end", names), "<}> end");
    assert_eq!(render("no placeholders", names), "no placeholders");
    assert_eq!(render("unclosed ${a", names), "unclosed ${a");
}

// The expected document is the official stored row's content from the
// receive-storage analysis (§1.4), every leaf in the official order, with the
// placeholders filled in by hand. It is not produced by our writer.
#[test]
fn content_document_matches_the_official_row() {
    let info = PatInfo {
        from: "wxid_a".into(),
        chat: "1234@chatroom".into(),
        patted: "wxid_b".into(),
        suffix: "的头".into(),
        suffix_version: "2".into(),
        template: "\"${wxid_a}\" 拍了拍 \"${wxid_b}\" 的头".into(),
    };
    let expected = "<msg><appmsg appid=\"\" sdkver=\"0\"><title>\"Ann &amp; Co\" 拍了拍 \"Bo\" 的头</title><des></des><action></action><type>62</type><showtype>0</showtype><soundtype>0</soundtype><mediatagname></mediatagname><messageext></messageext><messageaction></messageaction><content></content><contentattr>0</contentattr><url></url><lowurl></lowurl><dataurl></dataurl><lowdataurl></lowdataurl><songalbumurl></songalbumurl><songlyric></songlyric><template_id></template_id><appattach><totallen>0</totallen><attachid></attachid><emoticonmd5></emoticonmd5><fileext></fileext><aeskey></aeskey></appattach><extinfo></extinfo><sourceusername></sourceusername><sourcedisplayname></sourcedisplayname><thumburl></thumburl><md5></md5><statextstr></statextstr><patinfo><fromusername>wxid_a</fromusername><chatusername>1234@chatroom</chatusername><pattedusername>wxid_b</pattedusername><patsuffix>的头</patsuffix><patsuffixversion>2</patsuffixversion><template>\"${wxid_a}\" 拍了拍 \"${wxid_b}\" 的头</template></patinfo></appmsg><fromusername></fromusername><appinfo><version>0</version><appname></appname><isforceupdate>0</isforceupdate></appinfo></msg>";
    let built = content_document("\"Ann & Co\" 拍了拍 \"Bo\" 的头", &info);
    assert_eq!(built, expected);
    // Our reader parses it back, and empty leaves are left out.
    assert_eq!(stored_patinfo(&built).unwrap(), info);
    let bare = PatInfo {
        chat: String::new(),
        suffix: String::new(),
        suffix_version: "0".into(),
        template: String::new(),
        ..info
    };
    let built = content_document("", &bare);
    assert!(built.contains("<patinfo><fromusername>wxid_a</fromusername><pattedusername>wxid_b</pattedusername><patsuffixversion>0</patsuffixversion></patinfo>"));
    let app = crate::quotes::app_message(&built).unwrap();
    assert_eq!(app.subtype, PAT_APP_SUBTYPE);
}

#[test]
fn summary_names_both_members_and_whether_this_account_was_patted() {
    let info = PatInfo {
        from: "wxid_a".into(),
        chat: "wxid_a".into(),
        patted: "synthetic_self".into(),
        suffix: String::new(),
        suffix_version: "0".into(),
        template: "\"${wxid_a}\" tickled me".into(),
    };
    let content = content_document("\"Ann\" tickled me", &info);
    let app = crate::quotes::app_message_with_context(
        &content,
        Some("synthetic_self"),
        Some(false),
        false,
    )
    .unwrap();
    assert_eq!(app.text.as_deref(), Some("\"Ann\" tickled me"));
    let summary = serde_json::to_value(app.summary.unwrap()).unwrap();
    assert_eq!(
        summary,
        serde_json::json!({"kind":"pat","fromId":"wxid_a","pattedId":"synthetic_self","targetsSelf":true,"template":"\"${wxid_a}\" tickled me"})
    );
}

#[test]
fn recall_window_is_120_seconds_for_pats_only() {
    let message = |local_type: u64| wechat_profile::Message {
        id: SourceMessageId {
            database: "message/message_0.db".into(),
            table: "Msg_synthetic".into(),
            local_id: "1".into(),
        },
        server_message_id: Some("1".into()),
        server_id_signed: None,
        peer: Some("peer".into()),
        sender: Some("synthetic_self".into()),
        outgoing: Some(true),
        message_type: (local_type & 0x7fff_ffff) as i64,
        local_type: local_type.to_string(),
        create_time: 1_000,
        sort_seq: None,
        content: wechat_profile::DecodedField {
            text: None,
            state: wechat_profile::DecodeState::Null,
            compression_flag: None,
        },
        source: wechat_profile::DecodedField {
            text: None,
            state: wechat_profile::DecodeState::Null,
            compression_flag: None,
        },
        raw_fields: Default::default(),
    };
    let pat = message(PAT_LOCAL_TYPE);
    assert!(!recall_window_closed(&pat, 1_120));
    assert!(recall_window_closed(&pat, 1_121));
    assert!(!recall_window_closed(&message(1), 9_999));
}
