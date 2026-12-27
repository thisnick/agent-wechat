//! The XML rules the official Linux 4.1.13.26 client uses for
//! `SnsTimeLine.content`: pugixml's raw format (no declaration, indentation
//! or line breaks), its escaping and number formats, and the way its readers
//! turn element text into numbers.
//!
//! - `text().set("")` writes `<tag></tag>`; an element with no children writes
//!   `<tag/>`, or `<tag a="1"/>` with attributes.
//! - Text escapes `&`, `<`, `>` and control characters other than tab, line
//!   feed and carriage return, as `&#NN;`. Attributes escape `&`, `<`, `"` and
//!   every control character, `>` and `'` excepted.
//! - Integers are decimal; floats are `%.9g`; booleans are `0` or `1`.
//! - pugixml reads a character reference to any character, such as `&#1;`,
//!   which an XML 1.0 parser refuses; see [`parseable`].
use std::borrow::Cow;
use std::fmt::Write as _;

/// The first of the 32 noncharacters U+FDD0 to U+FDEF. While post XML is
/// parsed to be written again, `PLACEHOLDER + n` stands for a reference to
/// control character `n`, which [`Xml`] then writes as pugixml writes that
/// character.
const PLACEHOLDER: u32 = 0xFDD0;

fn placeholder(c: char) -> Option<u32> {
    let code = c as u32;
    (PLACEHOLDER..PLACEHOLDER + 32)
        .contains(&code)
        .then(|| code - PLACEHOLDER)
}

/// The control character `c` stands for when it is written: itself below
/// U+0020, or with `controls` a placeholder's character.
fn control(c: char, controls: bool) -> Option<u32> {
    match c as u32 {
        code if code < 32 => Some(code),
        _ if controls => placeholder(c),
        _ => None,
    }
}

/// Whether XML 1.0 allows this character.
fn xml_char(c: u32) -> bool {
    matches!(c, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// Make post XML parseable by an XML 1.0 parser: replace each character
/// reference to a character XML does not allow, such as `&#1;`.
///
/// With `keep_controls`, a reference to a control character from U+0001 to
/// U+001F becomes its placeholder, and the returned flag says placeholders
/// were used: a writer with `controls` set writes them back as pugixml writes
/// the character the server's reference stands for (`&#1;` as `&#01;`). Any
/// other such reference, and every one without `keep_controls` or in text
/// that already holds a placeholder character, becomes U+FFFD. Other text is
/// unchanged.
pub(crate) fn parseable(content: &str, keep_controls: bool) -> (Cow<'_, str>, bool) {
    if !content.contains("&#") {
        return (Cow::Borrowed(content), false);
    }
    let keep = keep_controls && !content.chars().any(|c| placeholder(c).is_some());
    let mut used = false;
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let (radix, digits) = match after.strip_prefix(['x', 'X']) {
            Some(hex) => (16, hex),
            None => (10, after),
        };
        let end = digits.find(';');
        let value = end
            .filter(|end| *end > 0 && *end <= 8)
            .and_then(|end| u32::from_str_radix(&digits[..end], radix).ok());
        match (value, end) {
            (Some(value), Some(end)) if !xml_char(value) => {
                let kept = (keep && (1..32).contains(&value))
                    .then(|| char::from_u32(PLACEHOLDER + value))
                    .flatten();
                used |= kept.is_some();
                out.push(kept.unwrap_or('\u{FFFD}'));
                rest = &digits[end + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (Cow::Owned(out), used)
}

/// `value` with each placeholder turned back into its control character.
pub(crate) fn with_controls(value: &str) -> String {
    value
        .chars()
        .map(|c| placeholder(c).and_then(char::from_u32).unwrap_or(c))
        .collect()
}

/// A raw-format pugixml document being written.
#[derive(Default)]
pub(crate) struct Xml {
    pub(crate) out: String,
    /// Whether placeholders in the text written stand for control characters
    /// (see [`parseable`]).
    pub(crate) controls: bool,
}

impl Xml {
    pub(crate) fn open(&mut self, tag: &str) {
        let _ = write!(self.out, "<{tag}>");
    }
    pub(crate) fn close(&mut self, tag: &str) {
        let _ = write!(self.out, "</{tag}>");
    }
    /// An element with no children: `<tag/>`.
    pub(crate) fn empty(&mut self, tag: &str) {
        let _ = write!(self.out, "<{tag}/>");
    }
    /// An element holding what `write` adds, or `<tag/>` when it adds
    /// nothing, as pugixml writes an element without children.
    pub(crate) fn parent(&mut self, tag: &str, write: impl FnOnce(&mut Self)) {
        let before = self.out.len();
        self.open(tag);
        let opened = self.out.len();
        write(self);
        if self.out.len() == opened {
            self.out.truncate(before);
            self.empty(tag);
        } else {
            self.close(tag);
        }
    }
    /// `text().set(value)`: `<tag>value</tag>`, also when `value` is empty.
    pub(crate) fn text(&mut self, tag: &str, value: &str) {
        self.open(tag);
        escape_text(&mut self.out, value, self.controls);
        self.close(tag);
    }
    /// A text child written only when not empty.
    pub(crate) fn text_if(&mut self, tag: &str, value: &str) {
        if !value.is_empty() {
            self.text(tag, value);
        }
    }
    pub(crate) fn number(&mut self, tag: &str, value: impl std::fmt::Display) {
        self.text(tag, &value.to_string());
    }
    pub(crate) fn flag(&mut self, tag: &str, value: bool) {
        self.number(tag, i32::from(value));
    }
    pub(crate) fn float(&mut self, tag: &str, value: f32) {
        self.text(tag, &format_f32(value));
    }
    /// An element with attributes, and text when `text` is given.
    pub(crate) fn element(&mut self, tag: &str, attributes: &Attributes, text: Option<&str>) {
        let _ = write!(self.out, "<{tag}");
        for (name, value) in &attributes.0 {
            let _ = write!(self.out, " {name}=\"");
            escape_attribute(&mut self.out, value, self.controls);
            self.out.push('"');
        }
        match text {
            Some(text) => {
                self.out.push('>');
                escape_text(&mut self.out, text, self.controls);
                self.close(tag);
            }
            None => self.out.push_str("/>"),
        }
    }
}

/// Attributes in the order they are added.
#[derive(Default)]
pub(crate) struct Attributes(Vec<(&'static str, String)>);

impl Attributes {
    pub(crate) fn add(&mut self, name: &'static str, value: impl std::fmt::Display) -> &mut Self {
        self.0.push((name, value.to_string()));
        self
    }
    pub(crate) fn add_if(&mut self, name: &'static str, value: &str) -> &mut Self {
        if !value.is_empty() {
            self.add(name, value);
        }
        self
    }
    pub(crate) fn float(&mut self, name: &'static str, value: f32) -> &mut Self {
        self.add(name, format_f32(value))
    }
}

fn escape_text(out: &mut String, value: &str, controls: bool) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c => match control(c, controls) {
                Some(code) => {
                    let _ = write!(out, "&#{code:02};");
                }
                None => out.push(c),
            },
        }
    }
}

fn escape_attribute(out: &mut String, value: &str, controls: bool) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            c => match control(c, controls) {
                Some(code) => {
                    let _ = write!(out, "&#{code:02};");
                }
                None => out.push(c),
            },
        }
    }
}

/// C `printf("%.9g", (double)value)`.
pub(crate) fn format_f32(value: f32) -> String {
    let x = f64::from(value);
    if x.is_nan() {
        return if x.is_sign_negative() { "-nan" } else { "nan" }.into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.into();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.into();
    }
    const PRECISION: i32 = 9;
    let scientific = format!("{:.*e}", (PRECISION - 1) as usize, x);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if !(-4..PRECISION).contains(&exponent) {
        let mantissa = trim_zeros(mantissa);
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exponent.abs())
    } else {
        let decimals = (PRECISION - 1 - exponent).max(0) as usize;
        trim_zeros(&format!("{x:.decimals$}")).to_owned()
    }
}

fn trim_zeros(value: &str) -> &str {
    if value.contains('.') {
        value.trim_end_matches('0').trim_end_matches('.')
    } else {
        value
    }
}

/// pugixml's `string_to_integer`: leading XML whitespace, an optional sign,
/// decimal or `0x` hexadecimal digits up to the first other character,
/// saturating at the bounds. Empty or non-numeric text is zero.
fn parse_integer(value: &str, min: i128, max: i128) -> i128 {
    let s = value.trim_start_matches([' ', '\t', '\r', '\n']);
    let (negative, s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (radix, digits) = match s.get(..2) {
        Some("0x" | "0X") => (16, &s[2..]),
        _ => (10, s),
    };
    let mut result: i128 = 0;
    let mut overflow = false;
    for c in digits.chars() {
        let Some(digit) = c.to_digit(radix) else {
            break;
        };
        result = result * i128::from(radix) + i128::from(digit);
        if result > u64::MAX as i128 {
            overflow = true;
            result = u64::MAX as i128;
        }
    }
    if negative {
        if overflow || result > -min {
            min
        } else {
            -result
        }
    } else if overflow || result > max {
        max
    } else {
        result
    }
}

pub(crate) fn as_i32(value: &str) -> i32 {
    parse_integer(value, i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}
pub(crate) fn as_u32(value: &str) -> u32 {
    parse_integer(value, 0, i128::from(u32::MAX)) as u32
}
pub(crate) fn as_i64(value: &str) -> i64 {
    parse_integer(value, i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}
pub(crate) fn as_u64(value: &str) -> u64 {
    parse_integer(value, 0, i128::from(u64::MAX)) as u64
}
/// pugixml's `as_bool`: true when the first character is `1`, `t`, `T`, `y` or `Y`.
pub(crate) fn as_bool(value: &str) -> bool {
    matches!(value.chars().next(), Some('1' | 't' | 'T' | 'y' | 'Y'))
}
/// `strtod` on the longest numeric prefix, as a 32-bit float; zero when none.
pub(crate) fn as_f32(value: &str) -> f32 {
    let s = value.trim_start_matches([' ', '\t', '\r', '\n']);
    let end = s
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
        .map(|(i, c)| i + c.len_utf8())
        .last()
        .unwrap_or(0);
    let candidate = &s[..end];
    (1..=candidate.len())
        .rev()
        .find_map(|n| candidate[..n].parse::<f64>().ok())
        .unwrap_or(0.0) as f32
}

/// A source element (or its absence) read with pugixml's rules.
#[derive(Clone, Copy)]
pub(crate) struct Src<'a, 'i>(pub(crate) Option<roxmltree::Node<'a, 'i>>);

impl<'a, 'i> Src<'a, 'i> {
    pub(crate) fn present(self) -> bool {
        self.0.is_some()
    }
    /// The first child element named `tag`.
    pub(crate) fn child(self, tag: &str) -> Self {
        Self(
            self.0
                .and_then(|n| n.children().find(|c| c.is_element() && c.has_tag_name(tag))),
        )
    }
    /// The first of these child elements that exists.
    pub(crate) fn either(self, first: &str, second: &str) -> Self {
        let found = self.child(first);
        if found.present() {
            found
        } else {
            self.child(second)
        }
    }
    /// Every child element named `tag`.
    pub(crate) fn children(self, tag: &'a str) -> impl Iterator<Item = Src<'a, 'i>> + 'a {
        self.0
            .into_iter()
            .flat_map(|n| n.children())
            .filter(move |c| c.is_element() && c.has_tag_name(tag))
            .map(|c| Src(Some(c)))
    }
    /// The element's text: its first text child that is not only whitespace
    /// (pugixml drops whitespace-only text), or empty.
    pub(crate) fn text(self) -> &'a str {
        self.0
            .and_then(|n| {
                n.children()
                    .filter(|c| c.is_text())
                    .filter_map(|c| c.text())
                    .find(|t| !t.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')))
            })
            .unwrap_or("")
    }
    /// The text of the first child element named `tag`.
    pub(crate) fn str(self, tag: &str) -> &'a str {
        self.child(tag).text()
    }
    pub(crate) fn attr(self, name: &str) -> &'a str {
        self.0.and_then(|n| n.attribute(name)).unwrap_or("")
    }
}

/// What [`copy_subtree`] still has to write.
enum Copy<'a, 'i> {
    Node(roxmltree::Node<'a, 'i>),
    Close(&'i str),
}

/// Write a subtree as received, for parts whose official serializer is not
/// known: element names, attributes in source order, text and child elements,
/// with pugixml's escaping. The nesting comes from received data and has no
/// limit, so this keeps its own list of what is left instead of calling itself.
pub(crate) fn copy_subtree(x: &mut Xml, node: roxmltree::Node<'_, '_>) {
    let mut left = vec![Copy::Node(node)];
    while let Some(next) = left.pop() {
        let node = match next {
            Copy::Close(tag) => {
                x.close(tag);
                continue;
            }
            Copy::Node(node) => node,
        };
        if !node.is_element() {
            escape_text(&mut x.out, node.text().unwrap_or(""), x.controls);
            continue;
        }
        let tag = node.tag_name().name();
        let _ = write!(x.out, "<{tag}");
        for attribute in node.attributes() {
            let _ = write!(x.out, " {}=\"", attribute.name());
            escape_attribute(&mut x.out, attribute.value(), x.controls);
            x.out.push('"');
        }
        let end = left.len();
        left.push(Copy::Close(tag));
        left.extend(
            node.children()
                .rev()
                .filter(|c| {
                    c.is_element()
                        || c.text().is_some_and(|t| {
                            !t.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
                        })
                })
                .map(Copy::Node),
        );
        if left.len() == end + 1 {
            left.pop();
            x.out.push_str("/>");
        } else {
            x.out.push('>');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copied(xml: &str) -> String {
        let doc = roxmltree::Document::parse(xml).unwrap();
        let mut out = Xml::default();
        copy_subtree(&mut out, doc.root_element());
        out.out
    }

    #[test]
    fn a_copied_subtree_keeps_its_order_and_drops_only_blank_text() {
        assert_eq!(
            copied(
                "<item b=\"1\" a=\"x &amp; y\">\n <one>first<two/> then <three> </three></one>\
                 last<![CDATA[ <4>]]> </item>"
            ),
            "<item b=\"1\" a=\"x &amp; y\"><one>first<two/> then <three/></one>\
             last &lt;4&gt; </item>"
        );
    }

    /// A post's sender decides how deeply its parts are nested. Reading and copying one level
    /// inside another must not use the stack for each level: running out of it stops the daemon.
    #[test]
    fn a_very_deeply_nested_subtree_is_copied() {
        const LEVELS: usize = 50_000;
        let xml = format!("{}x{}", "<a>".repeat(LEVELS), "</a>".repeat(LEVELS));
        assert!(copied(&xml) == xml, "the copy differs from the original");
    }

    #[test]
    fn floats_follow_printf_g9() {
        for (value, expected) in [
            (0.0f32, "0"),
            (12.5, "12.5"),
            (22.543_097, "22.5430965"),
            (113.94, "113.940002"),
            (-0.000_012_5, "-1.24999997e-05"),
            (1.0e10, "1e+10"),
            (123_456_790.0, "123456792"),
        ] {
            assert_eq!(format_f32(value), expected, "{value}");
        }
    }

    #[test]
    fn integers_parse_like_pugixml() {
        assert_eq!(as_u32("1280.000000"), 1280);
        assert_eq!(as_u32("  42"), 42);
        assert_eq!(as_u32("-5"), 0);
        assert_eq!(as_u32("99999999999"), u32::MAX);
        assert_eq!(as_i32("-7x"), -7);
        assert_eq!(as_i32("0x1F"), 31);
        assert_eq!(as_u64("18446744073709551615"), u64::MAX);
        assert_eq!(as_u64("18446744073709551616"), u64::MAX);
        assert_eq!(as_i64(""), 0);
        assert!(as_bool("true") && as_bool("1") && !as_bool("0") && !as_bool(" 1"));
        assert_eq!(as_f32("1280.5abc"), 1280.5);
        assert_eq!(as_f32("x"), 0.0);
    }

    #[test]
    fn text_and_attributes_escape_like_pugixml() {
        let mut x = Xml::default();
        x.text("t", "a&b<c>d\"e'f\tg\u{1}h");
        let mut attributes = Attributes::default();
        attributes.add("v", "a&b<c>d\"e'f\tg\u{1}h");
        x.element("e", &attributes, None);
        x.element("u", &Attributes::default(), Some(""));
        assert_eq!(
            x.out,
            "<t>a&amp;b&lt;c&gt;d\"e'f\tg&#01;h</t><e v=\"a&amp;b&lt;c>d&quot;e'f&#09;g&#01;h\"/><u></u>"
        );
    }
}
