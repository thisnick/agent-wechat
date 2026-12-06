//! The XML here follows the shape of the 49/53 rows the official Linux client (4.1.13.26) sent
//! and our daemon stored in the 2026-12-05 lab samples: a tab-indented `<msg>` with
//! self-closed empty elements and the note as CDATA in `<solitaire_info>`. Every value is
//! synthetic, and the expected ranges were counted by hand in UTF-16 code units.
use super::*;
use crate::quotes::app_message;

/// A received Group Note as stored, after the group sender prefix is removed.
fn stored(title: &str, solitaire: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n\t\t<title>{title}</title>\n\t\t<des />\n\t\t<action />\n\t\t<type>53</type>\n\t\t<showtype>0</showtype>\n\t\t<content />\n\t\t<url />\n\t\t<appattach>\n\t\t\t<totallen>0</totallen>\n\t\t\t<attachid />\n\t\t\t<emoticonmd5 />\n\t\t\t<fileext />\n\t\t\t<aeskey />\n\t\t</appattach>\n\t\t<extinfo>\n\t\t\t<solitaire_info><![CDATA[{solitaire}]]></solitaire_info>\n\t\t</extinfo>\n\t\t<sourceusername />\n\t\t<md5 />\n\t</appmsg>\n\t<fromusername>wxid_author</fromusername>\n\t<scene>0</scene>\n\t<appinfo>\n\t\t<version>1</version>\n\t\t<appname></appname>\n\t</appinfo>\n\t<commenturl></commenturl>\n</msg>"
    )
}

fn item(user: &str, time: u64, range: &str, text: &str) -> String {
    format!("<i><u>{user}</u><h>0</h><s>.</s><t>{time}</t><r>{range}</r><c>{text}</c></i>")
}

fn solitaire(tt: &str, ex: &str, tl: &str, loss: u8, items: &[String]) -> String {
    format!(
        "<solitaire><tt>{tt}</tt><ex>{ex}</ex><tl>{tl}</tl><s>.</s><au>wxid_author</au><hrt>1</hrt><loss>{loss}</loss><sid>1796400000000_4321</sid><content><s>{}</s>{}</content></solitaire>",
        items.len(),
        items.concat()
    )
}

const CJK_TITLE: &str = "周末 lunch 🍜\n\n1. Daniel 拉面\n2. Alex 饺子 🥟\n\nReply by Friday ✅";

fn cjk_note() -> String {
    // UTF-16 offsets: title 0..11, entries from 13, "Daniel 拉面" 16..25,
    // "Alex 饺子 🥟" 29..39, extra 41..58. Code points would put the extra at 39.
    stored(
        CJK_TITLE,
        &solitaire(
            "0-11",
            "0-0",
            "41-17",
            0,
            &[
                item("wxid_author", 1_796_400_000, "16-9", "Daniel 拉面"),
                item("wxid_member", 1_796_400_060, "29-10", "Alex 饺子 🥟"),
            ],
        ),
    )
}

#[test]
fn reads_title_extra_and_entries_by_utf16_ranges() {
    let app = app_message(&cjk_note()).unwrap();
    assert_eq!(app.text.as_deref(), Some(CJK_TITLE));
    assert_eq!(
        app.summary,
        Some(MessageSummary::GroupNote {
            note_id: "1796400000000_4321".into(),
            title: Some("周末 lunch 🍜".into()),
            format: None,
            extra: Some("Reply by Friday ✅".into()),
            author_id: Some("wxid_author".into()),
            entries: vec![
                GroupNoteEntry {
                    sender_id: Some("wxid_author".into()),
                    text: "Daniel 拉面".into(),
                    created_at: Some("2026-12-04T16:00:00+00:00".into()),
                },
                GroupNoteEntry {
                    sender_id: Some("wxid_member".into()),
                    text: "Alex 饺子 🥟".into(),
                    created_at: Some("2026-12-04T16:01:00+00:00".into()),
                },
            ],
        })
    );
    let json = serde_json::to_value(app.summary.as_ref().unwrap()).unwrap();
    assert_eq!(json["kind"], "group_note");
    assert_eq!(json["noteId"], "1796400000000_4321");
    assert_eq!(json["entries"][1]["senderId"], "wxid_member");
    assert!(json.get("format").is_none());
}

#[test]
fn reads_the_example_line_and_an_absent_extra() {
    // "lab note" 0..8, "name - dish" 9..20, "Mei noodles" 25..36.
    let title = "lab note\nname - dish\n\n1. Mei noodles";
    let app = app_message(&stored(
        title,
        &solitaire(
            "0-8",
            "9-11",
            "0-0",
            1,
            &[item("wxid_author", 1_796_400_000, "25-11", "Mei noodles")],
        ),
    ))
    .unwrap();
    assert_eq!(app.text.as_deref(), Some(title));
    let Some(MessageSummary::GroupNote {
        title: note_title,
        format,
        extra,
        entries,
        ..
    }) = app.summary
    else {
        panic!("expected a Group Note summary");
    };
    assert_eq!(note_title.as_deref(), Some("lab note"));
    assert_eq!(format.as_deref(), Some("name - dish"));
    assert_eq!(extra, None);
    assert_eq!(entries.len(), 1);
}

#[test]
fn keeps_at_most_200_entries() {
    let items: Vec<String> = (1..=201)
        .map(|n| {
            item(
                "wxid_author",
                1_796_400_000 + n,
                "0-0",
                &format!("entry {n}"),
            )
        })
        .collect();
    let app = app_message(&stored(
        "Big note",
        &solitaire("0-8", "0-0", "0-0", 0, &items),
    ))
    .unwrap();
    let Some(MessageSummary::GroupNote { entries, .. }) = app.summary else {
        panic!("expected a Group Note summary");
    };
    assert_eq!(entries.len(), MAX_ENTRIES);
    assert_eq!(entries[199].text, "entry 200");
}

#[test]
fn notes_without_readable_data_keep_the_body_and_drop_the_summary() {
    let entry = item("wxid_author", 1_796_400_000, "16-9", "Daniel 拉面");
    let note = |solitaire: &str| stored(CJK_TITLE, solitaire);
    for xml in [
        // No solitaire_info at all.
        format!("<msg><appmsg><title>{CJK_TITLE}</title><type>53</type><extinfo /></appmsg></msg>"),
        // Not XML.
        note("not a note"),
        // Another root element.
        note("<other><sid>1</sid></other>"),
        // No note ID.
        note(
            &solitaire("0-11", "0-0", "0-0", 0, std::slice::from_ref(&entry))
                .replace("<sid>1796400000000_4321</sid>", ""),
        ),
    ] {
        let app = app_message(&xml).unwrap();
        assert_eq!(app.text.as_deref(), Some(CJK_TITLE), "{xml}");
        assert!(app.summary.is_none(), "{xml}");
    }
}

#[test]
fn unreadable_parts_and_entries_are_left_out() {
    let good = item("wxid_author", 1_796_400_000, "16-9", "Daniel 拉面");
    // No text and no usable range, then text longer than an entry may be.
    let long = "x".repeat(16 * 1024 + 1);
    let bad = [
        "<i><u>wxid_author</u><r>0-0</r></i>".to_owned(),
        item("wxid_member", 1_796_400_060, "29-10", &long),
    ];
    // A title range past the end, an example range with an offset but no length, and an extra
    // range that splits the noodle emoji's surrogate pair.
    let xml = stored(
        CJK_TITLE,
        &solitaire(
            "0-80",
            "4-0",
            "10-1",
            0,
            &[bad[0].clone(), good, bad[1].clone()],
        ),
    );
    let app = app_message(&xml).unwrap();
    assert_eq!(app.text.as_deref(), Some(CJK_TITLE));
    let Some(MessageSummary::GroupNote {
        title,
        format,
        extra,
        entries,
        ..
    }) = app.summary
    else {
        panic!("expected a Group Note summary");
    };
    assert_eq!((title, format, extra), (None, None, None));
    let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_str()).collect();
    assert_eq!(texts, ["Daniel 拉面"]);
}

#[test]
fn a_long_note_keeps_its_body_and_summary() {
    // 200 entries of about 90 bytes each: a title past the 16 KB other app titles may have.
    let texts: Vec<String> = (0..200)
        .map(|n| format!("张三{n:03} - 红烧肉、米饭两份、荷包蛋一个、青菜一份、紫菜蛋花汤一碗"))
        .collect();
    let title = render("周末聚餐", None, texts.iter().map(String::as_str), None);
    assert!(title.len() > 16 * 1024);
    let mut offset = 4 + 2;
    let items: Vec<String> = texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            if index > 0 {
                offset += 1;
            }
            offset += format!("{}. ", index + 1).len();
            let units = text.encode_utf16().count();
            let range = format!("{offset}-{units}");
            offset += units;
            item("wxid_author", 1_796_400_000, &range, text)
        })
        .collect();
    let app = app_message(&stored(&title, &solitaire("0-4", "0-0", "0-0", 1, &items))).unwrap();
    assert_eq!(app.text.as_deref(), Some(title.as_str()));
    let Some(MessageSummary::GroupNote { title, entries, .. }) = app.summary else {
        panic!("expected a Group Note summary");
    };
    assert_eq!(title.as_deref(), Some("周末聚餐"));
    assert_eq!(entries.len(), 200);
}

#[test]
fn renders_the_title_text_official_clients_write() {
    assert_eq!(
        render(
            "周末 lunch 🍜",
            None,
            ["Daniel 拉面", "Alex 饺子 🥟"],
            Some("Reply by Friday ✅")
        ),
        CJK_TITLE
    );
    assert_eq!(
        render("lab note", Some("name - dish"), ["Mei noodles"], None),
        "lab note\nname - dish\n\n1. Mei noodles"
    );
    let summary = app_message(&cjk_note()).unwrap().summary.unwrap();
    assert_eq!(summary.fallback_body(), CJK_TITLE);
    assert_eq!(summary.fallback_thread_text(), "[Group Note] 周末 lunch 🍜");
    let MessageSummary::GroupNote { entries, title, .. } = summary.bounded_for_thread_preview()
    else {
        panic!("expected a Group Note summary");
    };
    assert!(entries.is_empty());
    assert_eq!(title.as_deref(), Some("周末 lunch 🍜"));
}
