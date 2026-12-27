use std::{collections::HashMap, sync::LazyLock};

// Shared with the webview; these are display approximations, never send data.
const ALIASES: &str = include_str!("../../../client-ui/src/emoji-aliases.json");
struct Catalog {
    brackets: HashMap<String, String>,
    slashes: Vec<(String, String)>,
    max_bytes: usize,
}
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let entries: HashMap<String, String> =
        serde_json::from_str(ALIASES).expect("Embedded emoji aliases must be valid");
    let max_bytes = entries.keys().map(String::len).max().unwrap_or(0);
    let (brackets, slashes): (HashMap<_, _>, HashMap<_, _>) = entries
        .into_iter()
        .partition(|(alias, _)| alias.starts_with('['));
    let mut slashes: Vec<_> = slashes.into_iter().collect();
    slashes.sort_by_key(|(alias, _)| std::cmp::Reverse(alias.len()));
    Catalog {
        brackets,
        slashes,
        max_bytes,
    }
});

/// The emoji code `text` starts with, as its length in bytes and its emoji.
fn bracket_code(text: &str) -> Option<(usize, &'static String)> {
    if !text.starts_with('[') {
        return None;
    }
    let end = text.as_bytes()[..text.len().min(CATALOG.max_bytes)]
        .iter()
        .position(|byte| *byte == b']')?;
    let emoji = CATALOG.brackets.get(&text[..=end])?;
    Some((end + 1, emoji))
}

/// Whether `text`, inside an address after `before`, starts with an emoji code that is not part of
/// the address. The webview's `codeEndsAddress` has the same rule: `/docs[OK]` ends before the code,
/// while `?q=[OK]` and `?a[OK]=1` contain it.
fn opens_emoji_code(before: char, text: &str) -> bool {
    if matches!(before, '=' | '#' | '_' | '-' | '&') {
        return false;
    }
    bracket_code(text).is_some_and(|(bytes, _)| {
        let mut after = text[bytes..].chars();
        let separator = after
            .next()
            .is_some_and(|c| matches!(c, '/' | '?' | '=' | '&' | '#' | '_' | '-'));
        !(separator && after.next().is_some_and(char::is_alphanumeric))
    })
}

/// Length in bytes of the address `text` starts with, up to whitespace, CJK punctuation or an emoji
/// code. The webview also ends its links where Chinese text follows an address directly. Here that
/// text counts as part of the address, so a code after it such as `/:rose` can stay as text. So can
/// a code after `_https://example.com/a_` or `https://example.com-`, which the webview reads as text.
fn address_length(text: &str) -> usize {
    let mut before = ' ';
    for (index, c) in text.char_indices() {
        if c.is_whitespace()
            || matches!(
                c,
                '<' | '>' | '\u{2018}'..='\u{2027}' | '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}' | '\u{feff}'
            )
            || opens_emoji_code(before, &text[index..])
        {
            return index;
        }
        before = c;
    }
    text.len()
}

pub fn emoji_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut remaining = text;
    while !remaining.is_empty() {
        // Keep URL spellings intact, including bracketed query values.
        if ["https://", "http://", "www."].iter().any(|prefix| {
            remaining
                .get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        }) {
            let end = address_length(remaining);
            output.push_str(&remaining[..end]);
            remaining = &remaining[end..];
            continue;
        }
        let matched = if remaining.starts_with('[') {
            bracket_code(remaining)
        } else if remaining.starts_with('/') {
            CATALOG
                .slashes
                .iter()
                .find(|(alias, _)| remaining.starts_with(alias))
                .map(|(alias, emoji)| (alias.len(), emoji))
        } else {
            None
        };
        if let Some((bytes, emoji)) = matched {
            output.push_str(emoji);
            remaining = &remaining[bytes..];
        } else {
            let character = remaining.chars().next().expect("Nonempty text");
            output.push(character);
            remaining = &remaining[character.len_utf8()..];
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_cases_match_the_webview() {
        let cases: Vec<[String; 2]> = serde_json::from_str(include_str!(
            "../../../client-ui/test/fixtures/emoji-text.json"
        ))
        .unwrap();
        for [input, expected] in cases {
            assert_eq!(emoji_text(&input), expected, "{input}");
        }
    }

    #[test]
    fn every_alias_is_consumed_in_full() {
        let entries: HashMap<String, String> = serde_json::from_str(ALIASES).unwrap();
        for (alias, emoji) in entries {
            assert_eq!(emoji_text(&format!("甲{alias}乙")), format!("甲{emoji}乙"));
        }
    }
}
