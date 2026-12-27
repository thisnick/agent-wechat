//! Structured XML serializer backed by `quick-xml::Writer`.
//!
//! Mirrors the private `wechat-protocol/src/xml.rs` helper (which stays `pub(crate)` to avoid
//! expanding a published crate's API): outgoing methods (`text_element`, attributes) keep the
//! strict control-character filter so outgoing requests like quote sends stay consistent with
//! `wechat-protocol`.
//!
//! `is_xml_1_0_char` and `cdata_element_xml_1_0` implement XML 1.0 production `[2] Char` for
//! incoming local notices; `wechat-profile/src/recalls.rs` and
//! `wechat-protocol/src/contact_requests.rs` keep private copies so those published crates do
//! not expand their public APIs.
use quick_xml::{
    events::{
        attributes::Attribute, BytesCData, BytesDecl, BytesEnd, BytesStart, BytesText, Event,
    },
    Writer,
};
use std::borrow::Cow;

pub(crate) struct XmlWriter {
    writer: Writer<Vec<u8>>,
}

/// Whether `ch` is allowed by XML 1.0 production `[2] Char`:
/// `#x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]`.
///
/// This accepts `U+007F..=U+009F` (which `char::is_control()` treats as
/// controls) and refuses other C0 controls (`U+0000..=U+0008`, `U+000B`,
/// `U+000C`, `U+000E..=U+001F`) plus `U+FFFE` and `U+FFFF`.
pub(crate) fn is_xml_1_0_char(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | '\r'
            | '\u{20}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}'
    )
}

fn is_invalid_xml_char(ch: char) -> bool {
    (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r')) || matches!(ch, '\u{fffe}' | '\u{ffff}')
}

fn sanitize_xml_text(value: &str) -> Cow<'_, str> {
    if !value.chars().any(is_invalid_xml_char) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(
        value
            .chars()
            .filter(|&ch| !is_invalid_xml_char(ch))
            .collect(),
    )
}

fn sanitize_xml_1_0_text(value: &str) -> Cow<'_, str> {
    if value.chars().all(is_xml_1_0_char) {
        return Cow::Borrowed(value);
    }
    Cow::Owned(value.chars().filter(|&ch| is_xml_1_0_char(ch)).collect())
}

fn escape_attr_value(value: &str) -> Cow<'_, str> {
    if !value.chars().any(|ch| {
        matches!(ch, '&' | '<' | '>' | '"' | '\'' | '\n' | '\r' | '\t') || is_invalid_xml_char(ch)
    }) {
        return Cow::Borrowed(value);
    }
    let sanitized = sanitize_xml_text(value);
    let escaped = quick_xml::escape::escape(sanitized.as_ref());
    if !escaped.contains(['\n', '\r', '\t']) {
        return Cow::Owned(escaped.into_owned());
    }
    let mut out = String::with_capacity(escaped.len() + 16);
    for ch in escaped.chars() {
        match ch {
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}

fn build_start<'a>(name: &'a str, attrs: &[(&str, &str)]) -> BytesStart<'a> {
    let mut start = BytesStart::new(name);
    for &(key, value) in attrs {
        let escaped = escape_attr_value(value);
        start.push_attribute(Attribute::from((key.as_bytes(), escaped.as_bytes())));
    }
    start
}

impl XmlWriter {
    pub(crate) fn new() -> Self {
        Self {
            writer: Writer::new(Vec::new()),
        }
    }

    fn write_event(&mut self, event: Event<'_>) {
        self.writer
            .write_event(event)
            .expect("in-memory XML write cannot fail");
    }

    pub(crate) fn decl_1_0(&mut self) {
        self.write_event(Event::Decl(BytesDecl::new("1.0", None, None)));
    }

    pub(crate) fn raw(&mut self, fragment: &str) {
        self.writer.get_mut().extend_from_slice(fragment.as_bytes());
    }

    pub(crate) fn text_element(&mut self, name: &str, value: &str) {
        self.write_event(Event::Start(BytesStart::new(name)));
        if !value.is_empty() {
            let sanitized = sanitize_xml_text(value);
            let escaped = quick_xml::escape::escape(sanitized.as_ref());
            self.write_event(Event::Text(BytesText::from_escaped(escaped.as_ref())));
        }
        self.write_event(Event::End(BytesEnd::new(name)));
    }

    /// Write a CDATA element preserving all XML 1.0 `Char` values (including
    /// `U+007F..=U+009F`), for local storage of incoming server notices.
    pub(crate) fn cdata_element_xml_1_0(&mut self, name: &str, value: &str) {
        self.write_event(Event::Start(BytesStart::new(name)));
        let sanitized = sanitize_xml_1_0_text(value);
        for chunk in BytesCData::escaped(sanitized.as_ref()) {
            self.write_event(Event::CData(chunk));
        }
        self.write_event(Event::End(BytesEnd::new(name)));
    }

    pub(crate) fn empty_element(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.write_event(Event::Empty(build_start(name, attrs)));
    }

    pub(crate) fn element(
        &mut self,
        name: &str,
        attrs: &[(&str, &str)],
        body: impl FnOnce(&mut Self),
    ) {
        self.write_event(Event::Start(build_start(name, attrs)));
        body(self);
        self.write_event(Event::End(BytesEnd::new(name)));
    }

    pub(crate) fn into_string(self) -> String {
        String::from_utf8(self.writer.into_inner()).expect("quick-xml produces valid UTF-8")
    }
}

pub(crate) fn wrap_msg(fragment: &str) -> String {
    let mut w = XmlWriter::new();
    w.element("msg", &[], |w| w.raw(fragment));
    w.into_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::forward::{combine_record_xml, CombineRecordPayload, RecordDataItem};

    #[test]
    fn xml_writer_escapes_text_attributes_and_cdata_splits() {
        let mut w = XmlWriter::new();
        w.decl_1_0();
        w.raw("\n");
        w.element("sysmsg", &[("type", "paymsg")], |w| {
            w.cdata_element_xml_1_0("content", "before ]]> after");
            w.text_element("plain", "a & b < c > \"d\" 'e'");
            w.empty_element("item", &[("k", "v\n2")]);
        });
        let xml = w.into_string();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        let content = root.children().find(|n| n.has_tag_name("content")).unwrap();
        let combined: String = content.children().filter_map(|n| n.text()).collect();
        assert_eq!(combined, "before ]]> after");
        let plain = root.children().find(|n| n.has_tag_name("plain")).unwrap();
        assert_eq!(plain.text(), Some("a & b < c > \"d\" 'e'"));
        let item = root.children().find(|n| n.has_tag_name("item")).unwrap();
        assert_eq!(item.attribute("k"), Some("v\n2"));
    }

    #[test]
    fn xml_1_0_char_boundaries_match_specification_and_writer_preserves_them() {
        for ch in [
            '\t',
            '\n',
            '\r',
            ' ',
            '\u{7e}',
            '\u{7f}',
            '\u{80}',
            '\u{85}',
            '\u{9f}',
            '\u{a0}',
            '\u{d7ff}',
            '\u{e000}',
            '\u{fffd}',
            '\u{10000}',
            '\u{10ffff}',
        ] {
            assert!(
                is_xml_1_0_char(ch),
                "expected XML 1.0 char U+{:04X}",
                ch as u32
            );
            let doc = format!("<r>{ch}</r>");
            assert!(
                roxmltree::Document::parse(&doc).is_ok(),
                "roxmltree should accept U+{:04X}",
                ch as u32
            );
        }
        for ch in [
            '\u{0000}', '\u{0001}', '\u{0008}', '\u{000b}', '\u{000c}', '\u{000e}', '\u{001f}',
            '\u{fffe}', '\u{ffff}',
        ] {
            assert!(
                !is_xml_1_0_char(ch),
                "expected non-XML 1.0 char U+{:04X}",
                ch as u32
            );
            let doc = format!("<r>{ch}</r>");
            assert!(
                roxmltree::Document::parse(&doc).is_err(),
                "roxmltree should refuse U+{:04X}",
                ch as u32
            );
        }

        let input = "a\u{7f}b\u{85}c\u{9f}d\x00\x01\x0b\x0c\x1f\u{fffe}\u{ffff}";
        let mut w = XmlWriter::new();
        w.element("sysmsg", &[], |w| {
            w.text_element("outgoing_plain", input);
            w.cdata_element_xml_1_0("incoming_notice", input);
        });
        let xml = w.into_string();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        for (tag, expected) in [
            ("outgoing_plain", "abcd"),
            ("incoming_notice", "a\u{7f}b\u{85}c\u{9f}d"),
        ] {
            let node = root.children().find(|n| n.has_tag_name(tag)).unwrap();
            let text: String = node.children().filter_map(|n| n.text()).collect();
            assert_eq!(text, expected, "{tag}");
        }
    }

    #[test]
    fn combine_forward_with_cdata_finder_feed_renders_all_items_and_matches_echo() {
        let payload = CombineRecordPayload {
            title: "Chat History for Alice and Bob".into(),
            description: "Alice: First\nAlice: [Channels]\nAlice: Fourth".into(),
            is_chat_room: false,
            fav_create_time: 1_700_000_000,
            items: vec![
                RecordDataItem {
                    datatype: 1,
                    data_id: "a1".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:00".into(),
                    data_desc: Some("First message".into()),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 22,
                    data_id: "a2".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:01".into(),
                    data_title: Some("Synthetic Channels Video".into()),
                    preserved_child_xml: Some(
                        "<finderFeed><objectId><![CDATA[123]]></objectId><desc><![CDATA[Clip & title]]></desc></finderFeed>"
                            .into(),
                    ),
                    ..Default::default()
                },
                RecordDataItem {
                    datatype: 1,
                    data_id: "a3".into(),
                    source_name: "Alice".into(),
                    source_time: "2026-12-01 10:00:02".into(),
                    data_desc: Some("Fourth message".into()),
                    ..Default::default()
                },
            ],
        };
        let wire = combine_record_xml("wxid_alice", &payload).unwrap();
        let stored = wrap_msg(&wire);
        let rendered = crate::forwarded::render(&stored).unwrap();
        assert!(rendered.contains("First message"), "{rendered}");
        assert!(rendered.contains("Synthetic Channels Video"), "{rendered}");
        assert!(rendered.contains("Fourth message"), "{rendered}");
        let server_echo = concat!(
            "<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n",
            "\t\t<title>Chat History for Alice and Bob</title>\n",
            "\t\t<des>Alice: First\nAlice: [Channels]\nAlice: Fourth</des>\n",
            "\t\t<type>19</type>\n",
            "\t\t<recorditem><![CDATA[<recordinfo><title>Chat History for Alice and Bob</title>",
            "<datalist count=\"3\">",
            "<dataitem datatype=\"1\"><sourcename>Alice</sourcename><datadesc>First message</datadesc></dataitem>",
            "<dataitem datatype=\"22\"><sourcename>Alice</sourcename><datatitle>Synthetic Channels Video</datatitle></dataitem>",
            "<dataitem datatype=\"1\"><sourcename>Alice</sourcename><datadesc>Fourth message</datadesc></dataitem>",
            "</datalist></recordinfo>]]></recorditem>\n",
            "\t</appmsg>\n\t<extcommoninfo><media_expire_at>2000000000</media_expire_at></extcommoninfo>\n</msg>"
        );
        assert!(crate::runtime::forwards::app_msg_echo_matches(
            "wxid_bob",
            Some("wxid_alice"),
            &stored,
            Some("wxid_alice"),
            server_echo,
        ));
    }
}
