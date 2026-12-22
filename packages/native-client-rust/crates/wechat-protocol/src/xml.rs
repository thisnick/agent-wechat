//! Structured XML serializer backed by `quick-xml::Writer`.
//!
//! Kept `pub(crate)` to avoid adding internal helpers to the published `wechat-protocol` API.
//! Sibling escaping/sanitization rules live in `wechat-core/src/xml_writer.rs` and
//! `wechat-profile/src/recalls.rs`; keep control-character and attribute handling in sync.
use anyhow::{ensure, Result};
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

fn push_escaped_attr(start: &mut BytesStart<'_>, key: &str, value: &str) {
    let escaped = escape_attr_value(value);
    start.push_attribute(Attribute::from((key.as_bytes(), escaped.as_bytes())));
}

fn build_start<'a>(name: &'a str, attrs: &[(&str, &str)]) -> BytesStart<'a> {
    let mut start = BytesStart::new(name);
    for &(key, value) in attrs {
        push_escaped_attr(&mut start, key, value);
    }
    start
}

impl XmlWriter {
    pub(crate) fn new() -> Self {
        Self {
            writer: Writer::new(Vec::new()),
        }
    }

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            writer: Writer::new(Vec::with_capacity(capacity)),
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

    pub(crate) fn text(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let sanitized = sanitize_xml_text(value);
        let escaped = quick_xml::escape::escape(sanitized.as_ref());
        if !escaped.contains('\r') {
            self.write_event(Event::Text(BytesText::from_escaped(escaped.as_ref())));
            return;
        }
        let preserved = escaped.replace('\r', "&#13;");
        self.write_event(Event::Text(BytesText::from_escaped(&preserved)));
    }

    pub(crate) fn text_element(&mut self, name: &str, value: &str) {
        self.write_event(Event::Start(BytesStart::new(name)));
        self.text(value);
        self.write_event(Event::End(BytesEnd::new(name)));
    }

    pub(crate) fn cdata_element(&mut self, name: &str, value: &str) {
        self.write_event(Event::Start(BytesStart::new(name)));
        let sanitized = sanitize_xml_text(value);
        let mut rest = sanitized.as_ref();
        loop {
            match rest.find("]]>") {
                Some(idx) => {
                    let head = &rest[..idx + 2];
                    self.write_event(Event::CData(BytesCData::new(head)));
                    rest = &rest[idx + 2..];
                }
                None => {
                    self.write_event(Event::CData(BytesCData::new(rest)));
                    break;
                }
            }
        }
        self.write_event(Event::End(BytesEnd::new(name)));
    }

    pub(crate) fn text_elements(&mut self, entries: &[(&str, &str)]) {
        for &(name, value) in entries {
            self.text_element(name, value);
        }
    }

    pub(crate) fn empty_text_elements(&mut self, names: &[&str]) {
        for &name in names {
            self.text_element(name, "");
        }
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

    pub(crate) fn try_element(
        &mut self,
        name: &str,
        attrs: &[(&str, &str)],
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.write_event(Event::Start(build_start(name, attrs)));
        body(self)?;
        self.write_event(Event::End(BytesEnd::new(name)));
        Ok(())
    }

    pub(crate) fn len(&self) -> usize {
        self.writer.get_ref().len()
    }

    /// Re-serialize a validated `roxmltree` element subtree without CDATA sections,
    /// encoding all character data as XML-escaped PCDATA while enforcing `max_bytes`
    /// incrementally so entity expansion cannot allocate unboundedly.
    pub(crate) fn write_roxml_without_cdata(
        &mut self,
        node: roxmltree::Node<'_, '_>,
        max_bytes: usize,
        namespace_err: &'static str,
    ) -> Result<()> {
        if !node.is_element() {
            return Ok(());
        }
        ensure!(node.tag_name().namespace().is_none(), "{namespace_err}");
        let name = node.tag_name().name();
        let mut start = BytesStart::new(name);
        for attr in node.attributes() {
            ensure!(attr.namespace().is_none(), "{namespace_err}");
            push_escaped_attr(&mut start, attr.name(), attr.value());
        }
        let has_content = node
            .children()
            .any(|child| child.is_element() || child.is_text());
        if !has_content {
            self.write_event(Event::Empty(start));
            ensure!(self.len() <= max_bytes, "forward_payload_too_large");
            return Ok(());
        }
        self.write_event(Event::Start(start));
        ensure!(self.len() <= max_bytes, "forward_payload_too_large");
        for child in node.children() {
            if child.is_element() {
                self.write_roxml_without_cdata(child, max_bytes, namespace_err)?;
            } else if child.is_text() {
                if let Some(text) = child.text() {
                    self.text(text);
                    ensure!(self.len() <= max_bytes, "forward_payload_too_large");
                }
            }
        }
        self.write_event(Event::End(BytesEnd::new(name)));
        ensure!(self.len() <= max_bytes, "forward_payload_too_large");
        Ok(())
    }

    pub(crate) fn into_string(self) -> String {
        String::from_utf8(self.writer.into_inner()).expect("quick-xml produces valid UTF-8")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text_attributes_and_strips_invalid_control_chars() {
        let mut w = XmlWriter::new();
        w.decl_1_0();
        w.raw("\n");
        w.element(
            "root",
            &[("attr", "a & \"b\" <c>\nline\t2\r\x00\u{fffe}")],
            |w| {
                w.text_element("text", "x < y & 'z' \"q\" ]]> \x01\x0b\n\tok");
                w.text_element("empty", "");
                w.empty_element("leaf", &[("k", "v")]);
            },
        );
        let xml = w.into_string();
        assert_eq!(
            xml,
            concat!(
                "<?xml version=\"1.0\"?>\n",
                "<root attr=\"a &amp; &quot;b&quot; &lt;c&gt;&#10;line&#9;2&#13;\">",
                "<text>x &lt; y &amp; &apos;z&apos; &quot;q&quot; ]]&gt; \n\tok</text>",
                "<empty></empty>",
                "<leaf k=\"v\"/>",
                "</root>"
            )
        );
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        assert_eq!(root.attribute("attr"), Some("a & \"b\" <c>\nline\t2\r"));
        let text = root.children().find(|n| n.has_tag_name("text")).unwrap();
        assert_eq!(text.text(), Some("x < y & 'z' \"q\" ]]> \n\tok"));
    }

    #[test]
    fn reserializes_roxml_tree_without_cdata_preserving_special_chars() {
        let input = concat!(
            "<finderFeed tag=\"a &amp; &quot;b&quot;&#10;line&#9;2&#13;\">",
            "<!-- top comment must be dropped -->",
            "<objectId><![CDATA[12345]]></objectId>",
            "<mediaList><media label=\"x &lt; y\">",
            "<thumbUrl><![CDATA[https://example.invalid/img?a=1&b=2&c=<3>]]></thumbUrl>",
            "<extra>Hello<!-- hidden comment --> <![CDATA[json {\"k\":\"v\",\"end\":\"]]]]\"}]]></extra>",
            "</media></mediaList>",
            "<empty/>",
            "</finderFeed>"
        );
        let doc = roxmltree::Document::parse(input).unwrap();
        let mut w = XmlWriter::new();
        w.write_roxml_without_cdata(doc.root_element(), 64 * 1024, "invalid_forward_xml")
            .unwrap();
        let normalized = w.into_string();
        assert!(!normalized.contains("<![CDATA["));
        assert!(!normalized.contains("]]>"));
        assert!(!normalized.contains("comment"));
        assert!(normalized.contains("&#10;"));
        assert!(normalized.contains("&#9;"));
        assert!(normalized.contains("&#13;"));
        let reparsed = roxmltree::Document::parse(&normalized).unwrap();
        let root = reparsed.root_element();
        assert_eq!(root.attribute("tag"), Some("a & \"b\"\nline\t2\r"));
        let media = reparsed
            .descendants()
            .find(|n| n.has_tag_name("media"))
            .unwrap();
        assert_eq!(media.attribute("label"), Some("x < y"));
        let thumb = reparsed
            .descendants()
            .find(|n| n.has_tag_name("thumbUrl"))
            .unwrap();
        assert_eq!(
            thumb.text(),
            Some("https://example.invalid/img?a=1&b=2&c=<3>")
        );
        let extra = reparsed
            .descendants()
            .find(|n| n.has_tag_name("extra"))
            .unwrap();
        assert_eq!(extra.text(), Some(r#"Hello json {"k":"v","end":"]]]]"}"#));

        // Reject namespaced attributes.
        let ns_attr_doc =
            roxmltree::Document::parse(r#"<finderFeed xmlns:ns="urn:test" ns:attr="1"/>"#).unwrap();
        let mut w_ns = XmlWriter::new();
        assert_eq!(
            w_ns.write_roxml_without_cdata(
                ns_attr_doc.root_element(),
                64 * 1024,
                "invalid_forward_xml"
            )
            .unwrap_err()
            .to_string(),
            "invalid_forward_xml"
        );

        // Enforce incremental max_bytes cap before full tree serialization.
        let big = format!(
            "<finderFeed><desc><![CDATA[{}]]></desc></finderFeed>",
            "&".repeat(200)
        );
        let big_doc = roxmltree::Document::parse(&big).unwrap();
        let mut w_cap = XmlWriter::new();
        assert_eq!(
            w_cap
                .write_roxml_without_cdata(big_doc.root_element(), 256, "invalid_forward_xml")
                .unwrap_err()
                .to_string(),
            "forward_payload_too_large"
        );
    }
}
