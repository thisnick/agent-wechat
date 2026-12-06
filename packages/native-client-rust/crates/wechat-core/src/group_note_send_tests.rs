//! The expected XML here was written by hand from the rules the 2026-12-05 capture of the
//! official Linux client (4.1.13.26) showed for a Group Note create and join: the compact
//! `<appmsg>` leaves in the official order, the `<title>` layout, UTF-16 offset-length
//! ranges, `sid`/`loss`, and earlier entries repeated as written. Every value is synthetic.
use super::*;
use crate::group_notes::StoredEntry;

fn entry(user: &str, time: &str, text: &str) -> StoredEntry {
    StoredEntry {
        user: user.into(),
        time: time.into(),
        text: text.into(),
    }
}

const HEAD: &str = "<appmsg appid=\"\" sdkver=\"0\"><title>";
const MIDDLE: &str = "</title><des></des><action></action><type>53</type><showtype>0</showtype><soundtype>0</soundtype><mediatagname></mediatagname><messageext></messageext><messageaction></messageaction><content></content><contentattr>0</contentattr><url></url><lowurl></lowurl><dataurl></dataurl><lowdataurl></lowdataurl><songalbumurl></songalbumurl><songlyric></songlyric><template_id></template_id><appattach><totallen>0</totallen><attachid></attachid><emoticonmd5></emoticonmd5><fileext></fileext><aeskey></aeskey></appattach><extinfo><solitaire_info><![CDATA[";
const TAIL: &str = "]]></solitaire_info></extinfo><sourceusername></sourceusername><sourcedisplayname></sourcedisplayname><thumburl></thumburl><md5></md5><statextstr></statextstr></appmsg><fromusername>wxid_self</fromusername>";

#[test]
fn starting_a_note_builds_the_official_create() {
    let entries = [entry("wxid_self", "1796496495", "Alex 饺子 🥟")];
    let (xml, text) = note_xml(
        "wxid_self",
        &NoteDraft {
            title: "周末 lunch 🍜",
            format: None,
            extra: Some("Reply by Friday ✅"),
            author: "wxid_self",
            note_id: "1796496545965_99",
            starts: true,
            entries: &entries,
        },
    );
    // Title 0..11 (the emoji is two units), entry text 16..26, extra 28..45.
    let title = "周末 lunch 🍜\n\n1. Alex 饺子 🥟\n\nReply by Friday ✅";
    let solitaire = "<solitaire><tt>0-11</tt><ex>0-0</ex><tl>28-17</tl><s>.</s><au>wxid_self</au><hrt>1</hrt><loss>1</loss><sid>1796496545965_99</sid><content><s>1</s><i><u>wxid_self</u><h>0</h><s>.</s><t>1796496495</t><r>16-10</r><c>Alex 饺子 🥟</c></i></content></solitaire>";
    assert_eq!(xml, format!("{HEAD}{title}{MIDDLE}{solitaire}{TAIL}"));
    assert_eq!(text, title);
}

#[test]
fn joining_repeats_earlier_entries_and_recomputes_every_range() {
    // An earlier entry by another member, kept exactly as written, then ours.
    let entries = [
        entry("wxid_author", "1796496000", "Daniel 拉面"),
        entry("wxid_self", "1796496595", "Mei & <Lin> 🍙"),
    ];
    let (xml, text) = note_xml(
        "wxid_self",
        &NoteDraft {
            title: "周末 lunch",
            format: Some("name - dish"),
            extra: Some("Reply by Friday"),
            author: "wxid_author",
            note_id: "1796496545965_99",
            starts: false,
            entries: &entries,
        },
    );
    // Title 0..8, example 9..20, "Daniel 拉面" 25..34, "Mei & <Lin> 🍙" 38..52, extra 54..69.
    let title =
        "周末 lunch\nname - dish\n\n1. Daniel 拉面\n2. Mei &amp; &lt;Lin&gt; 🍙\n\nReply by Friday";
    let solitaire = "<solitaire><tt>0-8</tt><ex>9-11</ex><tl>54-15</tl><s>.</s><au>wxid_author</au><hrt>1</hrt><loss>0</loss><sid>1796496545965_99</sid><content><s>2</s><i><u>wxid_author</u><h>0</h><s>.</s><t>1796496000</t><r>25-9</r><c>Daniel 拉面</c></i><i><u>wxid_self</u><h>0</h><s>.</s><t>1796496595</t><r>38-14</r><c>Mei &amp; &lt;Lin&gt; 🍙</c></i></content></solitaire>";
    assert_eq!(xml, format!("{HEAD}{title}{MIDDLE}{solitaire}{TAIL}"));
    assert_eq!(
        text,
        "周末 lunch\nname - dish\n\n1. Daniel 拉面\n2. Mei & <Lin> 🍙\n\nReply by Friday"
    );
}

#[test]
fn a_built_note_reads_back_as_the_same_note() {
    let entries = [
        entry("wxid_author", "1796496000", "Daniel 拉面"),
        entry("wxid_self", "1796496595", "Mei & <Lin> 🍙"),
    ];
    let (xml, _) = note_xml(
        "wxid_self",
        &NoteDraft {
            title: "周末 lunch",
            format: Some("name - dish"),
            extra: Some("Reply\nby Friday"),
            author: "wxid_author",
            note_id: "1796496545965_99",
            starts: false,
            entries: &entries,
        },
    );
    let app = crate::quotes::app_message(&crate::xml_writer::wrap_msg(&xml)).unwrap();
    let Some(crate::MessageSummary::GroupNote {
        note_id,
        title,
        format,
        extra,
        author_id,
        entries,
    }) = app.summary
    else {
        panic!("expected a Group Note summary");
    };
    assert_eq!(note_id, "1796496545965_99");
    assert_eq!(title.as_deref(), Some("周末 lunch"));
    assert_eq!(format.as_deref(), Some("name - dish"));
    assert_eq!(extra.as_deref(), Some("Reply\nby Friday"));
    assert_eq!(author_id.as_deref(), Some("wxid_author"));
    let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_str()).collect();
    assert_eq!(texts, ["Daniel 拉面", "Mei & <Lin> 🍙"]);
}

#[test]
fn a_stored_copy_keeps_each_entry_as_written() {
    // A received copy as our daemon stores it: group prefix, tab indentation, self-closed leaves.
    let solitaire = "<solitaire><tt>0-8</tt><ex>9-11</ex><tl>0-0</tl><s>.</s><au>wxid_author</au><hrt>1</hrt><loss>1</loss><sid>1796496545965_99</sid><content><s>1</s><i><u>wxid_author</u><h>0</h><s>.</s><t>1796496000</t><r>25-9</r><c>Daniel 拉面</c></i></content></solitaire>";
    let content = format!(
        "wxid_author:\n<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title>周末 lunch\nname - dish\n\n1. Daniel 拉面</title>\n\t\t<des />\n\t\t<type>53</type>\n\t\t<extinfo>\n\t\t\t<solitaire_info><![CDATA[{solitaire}]]></solitaire_info>\n\t\t</extinfo>\n\t</appmsg>\n\t<fromusername>wxid_author</fromusername>\n</msg>"
    );
    let mut message = wechat_profile::Message {
        id: wechat_profile::SourceMessageId {
            database: "message/message_0.db".into(),
            table: "Msg_synthetic".into(),
            local_id: "7".into(),
        },
        server_message_id: Some("100".into()),
        server_id_signed: None,
        peer: Some("123@chatroom".into()),
        sender: Some("wxid_author".into()),
        outgoing: Some(false),
        message_type: 49,
        local_type: ((53u64 << 32) | 49).to_string(),
        create_time: 1_796_496_001,
        sort_seq: None,
        content: wechat_profile::DecodedField {
            text: Some(content),
            state: wechat_profile::DecodeState::Utf8,
            compression_flag: None,
        },
        source: wechat_profile::DecodedField {
            text: None,
            state: wechat_profile::DecodeState::Null,
            compression_flag: None,
        },
        raw_fields: Default::default(),
    };
    let note = stored_note(&message).unwrap();
    assert_eq!(note.note_id, "1796496545965_99");
    assert_eq!(note.author.as_deref(), Some("wxid_author"));
    assert_eq!(note.title.as_deref(), Some("周末 lunch"));
    assert_eq!(note.format.as_deref(), Some("name - dish"));
    assert_eq!(
        (
            note.entries[0].user.as_str(),
            note.entries[0].time.as_str(),
            note.entries[0].text.as_str()
        ),
        ("wxid_author", "1796496000", "Daniel 拉面")
    );
    assert!(note.complete);
    // A copy with an entry that can't be read still has a summary, but a join would lose that
    // entry, so it is not complete.
    let text = message.content.text.clone().unwrap();
    message.content.text = Some(text.replace(
        "</i></content>",
        "</i><i><u>wxid_other</u><r>0-0</r></i></content>",
    ));
    let partial = stored_note(&message).unwrap();
    assert_eq!(partial.entries.len(), 1);
    assert!(!partial.complete);
    // Another app subtype is not a note.
    message.local_type = ((5u64 << 32) | 49).to_string();
    assert!(stored_note(&message).is_none());
}

#[test]
fn requests_start_or_join_and_refuse_untested_text() {
    let request =
        |join: Option<&str>, title: Option<&str>, text: &str| GroupNoteSendRequest::GroupNote {
            thread_id: "123@chatroom".into(),
            join_message_id: join.map(Into::into),
            title: title.map(Into::into),
            format: None,
            extra: None,
            text: text.into(),
        };
    assert!(request(None, Some("Lunch 🍜"), "Alex 饺子")
        .validate()
        .is_ok());
    assert!(request(Some("msg"), None, "Alex 饺子").validate().is_ok());
    for bad in [
        request(None, None, "Alex"),
        request(Some("msg"), Some("Lunch"), "Alex"),
        request(None, Some("Lunch"), "   "),
        request(None, Some("Lunch"), "two\nlines"),
        request(None, Some("Lunch"), "ends ]]> here"),
        request(None, Some("Lunch ]]>"), "Alex"),
        request(None, Some(&"x".repeat(201)), "Alex"),
    ] {
        assert!(
            codes::INVALID_GROUP_NOTE_REQUEST.is(&bad.validate().unwrap_err()),
            "{bad:?}"
        );
    }
    let direct = GroupNoteSendRequest::GroupNote {
        thread_id: "wxid_peer".into(),
        join_message_id: None,
        title: Some("Lunch".into()),
        format: None,
        extra: None,
        text: "Alex".into(),
    };
    assert!(direct.validate().is_err());
    let json: GroupNoteSendRequest = serde_json::from_value(serde_json::json!({
        "kind": "group_note", "threadId": "123@chatroom", "title": "Lunch", "format": "name - dish",
        "extra": "Reply by\nFriday", "text": "Alex"
    }))
    .unwrap();
    assert!(json.validate().is_ok());
    assert!(serde_json::from_value::<GroupNoteSendRequest>(serde_json::json!({
        "kind": "group_note", "threadId": "123@chatroom", "title": "Lunch", "text": "Alex", "other": 1
    }))
    .is_err());
}

#[test]
fn a_new_note_id_is_milliseconds_and_a_small_random_number() {
    let id = new_note_id(1_796_496_545_965);
    let (ms, random) = id.split_once('_').unwrap();
    assert_eq!(ms, "1796496545965");
    assert!(random.parse::<u32>().unwrap() < 10_000);
}
