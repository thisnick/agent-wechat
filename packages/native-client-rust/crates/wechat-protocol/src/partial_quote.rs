//! Verified partial-text quote references (`<refermsg><partialtext>`).
//!
//! Official WeChat carries partial-text selections as a verified span descriptor
//! rather than arbitrary caller-supplied text: the first and last Unicode scalar
//! values of the selection (`<start>`, `<end>`, wrapped in CDATA), their zero-based
//! occurrence counts (`<startindex>`, `<endindex>`), and the lowercase hexadecimal
//! MD5 digest of the selected UTF-8 bytes (`<quotemd5>`).
use crate::xml::XmlWriter;
use anyhow::{ensure, Result};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

/// Verified partial-text selection metadata carried inside `<refermsg><partialtext>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartialQuoteText {
    /// First Unicode scalar value of the selected excerpt.
    pub start: char,
    /// Last Unicode scalar value of the selected excerpt.
    pub end: char,
    /// Zero-based count of occurrences of `start` before the selected excerpt.
    pub start_index: u32,
    /// Zero-based occurrence index of `end` at the end of the selected excerpt.
    pub end_index: u32,
    /// Lowercase 32-character hexadecimal MD5 digest of the UTF-8 bytes of the selected excerpt.
    pub quote_md5: String,
}

/// Verified excerpt resolved from a [`PartialQuoteText`] against the quoted message's full text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPartialQuote<'a> {
    /// Exact verified substring within the quoted message text.
    pub text: &'a str,
    /// Inclusive UTF-8 byte start offset of `text` within the quoted message.
    pub start_byte: usize,
    /// Exclusive UTF-8 byte end offset of `text` within the quoted message.
    pub end_byte: usize,
    /// True when the quoted message has text before this excerpt.
    pub truncated_before: bool,
    /// True when the quoted message has text after this excerpt.
    pub truncated_after: bool,
}

fn valid_boundary_char(ch: char) -> bool {
    (!ch.is_control() || matches!(ch, '\t' | '\n' | '\r')) && !matches!(ch, '\u{fffe}' | '\u{ffff}')
}

fn is_lowercase_md5(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn child_unique<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'i>> {
    let mut found = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = found.next()?;
    (found.next().is_none() && first.tag_name().namespace().is_none()).then_some(first)
}

fn leaf_text(node: roxmltree::Node<'_, '_>) -> Option<String> {
    (!node.children().any(|n| n.is_element())).then(|| {
        node.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect::<String>()
    })
}

fn single_scalar(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && valid_boundary_char(ch)).then_some(ch)
}

fn canonical_u32(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    let value = trimmed.parse::<u32>().ok()?;
    (value.to_string() == trimmed).then_some(value)
}

impl PartialQuoteText {
    /// Compute `<partialtext>` metadata for a non-empty proper byte range inside `full_text`.
    pub fn from_byte_range(full_text: &str, start_byte: usize, end_byte: usize) -> Result<Self> {
        ensure!(
            start_byte < end_byte
                && end_byte <= full_text.len()
                && !(start_byte == 0 && end_byte == full_text.len())
                && full_text.is_char_boundary(start_byte)
                && full_text.is_char_boundary(end_byte),
            "invalid_quote_partial_text"
        );
        let selected = &full_text[start_byte..end_byte];
        let mut chars = selected.chars();
        let start = chars.next().expect("non-empty range has first char");
        let end = chars.next_back().unwrap_or(start);
        ensure!(
            valid_boundary_char(start) && valid_boundary_char(end),
            "invalid_quote_partial_text"
        );

        let mut start_seen: u32 = 0;
        let mut end_seen: u32 = 0;
        let mut start_index = None;
        let mut end_index = None;
        for (byte_idx, ch) in full_text.char_indices() {
            if byte_idx == start_byte {
                start_index = Some(start_seen);
            }
            if ch == start {
                start_seen = start_seen
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("invalid_quote_partial_text"))?;
            }
            if ch == end {
                let current_end_idx = end_seen;
                end_seen = end_seen
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("invalid_quote_partial_text"))?;
                if byte_idx + ch.len_utf8() == end_byte {
                    end_index = Some(current_end_idx);
                    break;
                }
            }
        }
        let (Some(start_index), Some(end_index)) = (start_index, end_index) else {
            anyhow::bail!("invalid_quote_partial_text");
        };
        let quote_md5 = hex::encode(Md5::digest(selected.as_bytes()));
        let partial = Self {
            start,
            end,
            start_index,
            end_index,
            quote_md5,
        };
        partial.validate()?;
        Ok(partial)
    }

    /// Validate that boundary characters and MD5 format conform to WeChat's `<partialtext>` rules.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            valid_boundary_char(self.start)
                && valid_boundary_char(self.end)
                && is_lowercase_md5(&self.quote_md5),
            "invalid_quote_partial_text"
        );
        Ok(())
    }

    /// Parse a `<partialtext>...</partialtext>` XML fragment, returning `None` if malformed or
    /// incomplete.
    pub fn parse_xml(xml: &str) -> Option<Self> {
        if xml.len() > 8 * 1024
            || xml.to_ascii_uppercase().contains("<!DOCTYPE")
            || xml.to_ascii_uppercase().contains("<!ENTITY")
        {
            return None;
        }
        let doc = roxmltree::Document::parse_with_options(
            xml.trim(),
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 64,
                ..Default::default()
            },
        )
        .ok()?;
        let node = doc.root_element();
        if node.tag_name().name() != "partialtext" || node.tag_name().namespace().is_some() {
            return None;
        }
        let start = single_scalar(&leaf_text(child_unique(node, "start")?)?)?;
        let end = single_scalar(&leaf_text(child_unique(node, "end")?)?)?;
        let start_index = canonical_u32(&leaf_text(child_unique(node, "startindex")?)?)?;
        let end_index = canonical_u32(&leaf_text(child_unique(node, "endindex")?)?)?;
        let quote_md5 = leaf_text(child_unique(node, "quotemd5")?)?
            .trim()
            .to_owned();
        let partial = Self {
            start,
            end,
            start_index,
            end_index,
            quote_md5,
        };
        partial.validate().ok()?;
        Some(partial)
    }

    /// Verify and resolve this partial selection against `full_text`.
    /// Returns `None` if indices are out of range, inverted, or the UTF-8 MD5 does not match.
    pub fn resolve<'a>(&self, full_text: &'a str) -> Option<ResolvedPartialQuote<'a>> {
        self.validate().ok()?;
        let mut start_seen: u32 = 0;
        let mut end_seen: u32 = 0;
        let mut start_byte = None;
        let mut end_byte = None;
        for (byte_idx, ch) in full_text.char_indices() {
            if ch == self.start {
                if start_seen == self.start_index {
                    start_byte = Some(byte_idx);
                }
                start_seen = start_seen.checked_add(1)?;
            }
            if ch == self.end {
                if end_seen == self.end_index {
                    end_byte = Some(byte_idx + ch.len_utf8());
                }
                end_seen = end_seen.checked_add(1)?;
            }
            if start_byte.is_some() && end_byte.is_some() {
                break;
            }
        }
        let (start_byte, end_byte) = (start_byte?, end_byte?);
        if start_byte >= end_byte {
            return None;
        }
        let text = full_text.get(start_byte..end_byte)?;
        let digest = hex::encode(Md5::digest(text.as_bytes()));
        if digest != self.quote_md5 {
            return None;
        }
        Some(ResolvedPartialQuote {
            text,
            start_byte,
            end_byte,
            truncated_before: start_byte > 0,
            truncated_after: end_byte < full_text.len(),
        })
    }

    pub(crate) fn write_xml(&self, w: &mut XmlWriter) {
        let mut start_buf = [0u8; 4];
        let mut end_buf = [0u8; 4];
        let start = self.start.encode_utf8(&mut start_buf);
        let end = self.end.encode_utf8(&mut end_buf);
        let start_index = self.start_index.to_string();
        let end_index = self.end_index.to_string();
        w.element("partialtext", &[], |w| {
            // XML 1.0 §2.11 normalizes raw CR inside CDATA to LF; emit `&#13;` for CR boundaries.
            if self.start == '\r' {
                w.text_element("start", start);
            } else {
                w.cdata_element("start", start);
            }
            if self.end == '\r' {
                w.text_element("end", end);
            } else {
                w.cdata_element("end", end);
            }
            w.text_element("startindex", &start_index);
            w.text_element("endindex", &end_index);
            w.text_element("quotemd5", &self.quote_md5);
        });
    }

    pub(crate) fn to_xml_string(&self) -> String {
        let mut w = XmlWriter::new();
        self.write_xml(&mut w);
        w.into_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_and_resolves_ascii_cjk_emoji_and_repeated_chars() {
        let full = "Let's meet Tuesday at 3pm, or Tuesday at 5pm 🙂!";
        let start = full.rfind("Tuesday").unwrap();
        let end = start + "Tuesday at 5pm 🙂".len();
        let partial = PartialQuoteText::from_byte_range(full, start, end).unwrap();
        assert_eq!(partial.start, 'T');
        assert_eq!(partial.end, '🙂');
        assert_eq!(partial.start_index, 1);
        assert_eq!(partial.end_index, 0);

        let xml = partial.to_xml_string();
        assert!(xml.contains("<start><![CDATA[T]]></start>"));
        assert!(xml.contains("<end><![CDATA[🙂]]></end>"));
        assert!(xml.contains("<startindex>1</startindex>"));
        assert!(xml.contains("<endindex>0</endindex>"));

        let parsed = PartialQuoteText::parse_xml(&xml).unwrap();
        assert_eq!(parsed, partial);

        let resolved = parsed.resolve(full).unwrap();
        assert_eq!(resolved.text, "Tuesday at 5pm 🙂");
        assert!(resolved.truncated_before);
        assert!(resolved.truncated_after);
    }

    #[test]
    fn supports_single_code_point_and_xml_special_boundaries() {
        let full = "a < b & c";
        let lt = full.find('<').unwrap();
        let single = PartialQuoteText::from_byte_range(full, lt, lt + 1).unwrap();
        assert_eq!(single.start, '<');
        assert_eq!(single.end, '<');
        assert_eq!(single.start_index, 0);
        assert_eq!(single.end_index, 0);
        let xml = single.to_xml_string();
        assert!(xml.contains("<start><![CDATA[<]]></start>"));
        let resolved = PartialQuoteText::parse_xml(&xml)
            .unwrap()
            .resolve(full)
            .unwrap();
        assert_eq!(resolved.text, "<");
        assert!(resolved.truncated_before);
        assert!(resolved.truncated_after);

        // Literal space boundary preserved through CDATA.
        let spaced = PartialQuoteText::from_byte_range(full, 1, 4).unwrap();
        assert_eq!(spaced.start, ' ');
        assert_eq!(spaced.end, ' ');
        assert_eq!(spaced.start_index, 0);
        assert_eq!(spaced.end_index, 1);
        let spaced_xml = spaced.to_xml_string();
        let resolved = PartialQuoteText::parse_xml(&spaced_xml)
            .unwrap()
            .resolve(full)
            .unwrap();
        assert_eq!(resolved.text, " < ");

        // CR boundaries and CRLF excerpts survive XML 1.0 §2.11 normalization.
        let crlf_full = "line1\r\nline2\r\nline3";
        let crlf_partial = PartialQuoteText::from_byte_range(crlf_full, 5, 13).unwrap();
        assert_eq!(crlf_partial.start, '\r');
        assert_eq!(crlf_partial.end, '\r');
        let crlf_xml = crlf_partial.to_xml_string();
        assert!(crlf_xml.contains("<start>&#13;</start>"), "{crlf_xml}");
        assert!(crlf_xml.contains("<end>&#13;</end>"), "{crlf_xml}");
        let crlf_resolved = PartialQuoteText::parse_xml(&crlf_xml)
            .unwrap()
            .resolve(crlf_full)
            .unwrap();
        assert_eq!(crlf_resolved.text, "\r\nline2\r");
    }

    #[test]
    fn rejects_empty_full_tampered_and_inverted_selections() {
        let full = "hello world";
        assert!(PartialQuoteText::from_byte_range(full, 0, 0).is_err());
        assert!(PartialQuoteText::from_byte_range(full, 0, full.len()).is_err());
        assert!(PartialQuoteText::from_byte_range(full, 5, 2).is_err());

        let mut partial = PartialQuoteText::from_byte_range(full, 0, 5).unwrap();
        assert!(!partial.resolve(full).unwrap().truncated_before);
        assert!(partial.resolve(full).unwrap().truncated_after);

        // Tampered MD5 fails verification.
        partial.quote_md5 = "0".repeat(32);
        assert!(partial.resolve(full).is_none());

        // Uppercase hex MD5 rejected.
        let mut upper = PartialQuoteText::from_byte_range(full, 0, 5).unwrap();
        upper.quote_md5 = upper.quote_md5.to_ascii_uppercase();
        assert!(upper.validate().is_err());
        assert!(upper.resolve(full).is_none());

        // Inverted indices rejected.
        let inverted = PartialQuoteText {
            start: 'w',
            end: 'h',
            start_index: 0,
            end_index: 0,
            quote_md5: hex::encode(Md5::digest(b"hello")),
        };
        assert!(inverted.resolve(full).is_none());
    }

    /// Parses hand-authored wire `<partialtext>` XML (not produced by our own encoder) matching
    /// the verified desktop/mobile `<refermsg><partialtext>` layout, including CDATA boundary
    /// characters, pretty-printed whitespace, and independently computed UTF-8 MD5 digests.
    #[test]
    fn parses_and_verifies_independent_wire_xml_fixture() {
        let full = "Meet Tuesday at 3pm, or Tuesday at 5pm — 周二下午五点见";
        let ascii_wire = "\
<partialtext>\n\
  <start><![CDATA[T]]></start>\n\
  <end><![CDATA[m]]></end>\n\
  <startindex>1</startindex>\n\
  <endindex>1</endindex>\n\
  <quotemd5>e1fc1051ab9e1cd3ad7c0e14b5e42ad0</quotemd5>\n\
</partialtext>";
        let parsed = PartialQuoteText::parse_xml(ascii_wire).unwrap();
        assert_eq!(parsed.start, 'T');
        assert_eq!(parsed.end, 'm');
        assert_eq!(parsed.start_index, 1);
        assert_eq!(parsed.end_index, 1);
        assert_eq!(parsed.quote_md5, "e1fc1051ab9e1cd3ad7c0e14b5e42ad0");
        let resolved = parsed.resolve(full).unwrap();
        assert_eq!(resolved.text, "Tuesday at 5pm");
        assert!(resolved.truncated_before);
        assert!(resolved.truncated_after);

        let cjk_wire = "<partialtext><start>周</start><end>点</end>\
            <startindex>0</startindex><endindex>0</endindex>\
            <quotemd5>7feb0b82e177a2a6b74688455bd32e96</quotemd5></partialtext>";
        let cjk_resolved = PartialQuoteText::parse_xml(cjk_wire)
            .unwrap()
            .resolve(full)
            .unwrap();
        assert_eq!(cjk_resolved.text, "周二下午五点");
        assert!(cjk_resolved.truncated_before);
        assert!(cjk_resolved.truncated_after);
    }
}
