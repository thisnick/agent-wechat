//! Bounded HTML attribute, CSS inline visibility, URL, dimension, duration, and
//! media-format parsers shared by [`super`].
use super::{
    ArticleMediaKind, MAX_DURATION_SECONDS, MAX_ID_CHARS, MAX_PIXEL_DIMENSION, MAX_URL_BYTES,
};
use scraper::ElementRef;
use url::Url;

/// Elements whose entire subtree cannot produce visible article media.
pub(super) fn is_skipped_subtree(element: ElementRef<'_>) -> bool {
    let value = element.value();
    if matches!(
        value.name(),
        "script" | "style" | "noscript" | "template" | "svg" | "head" | "meta" | "link"
    ) {
        return true;
    }
    if value.attr("hidden").is_some() {
        return true;
    }
    value
        .attr("style")
        .is_some_and(|style| css_declaration(style, "display") == Some("none"))
}

pub(super) fn visibility_hidden(element: ElementRef<'_>, inherited: bool) -> bool {
    match element
        .value()
        .attr("style")
        .and_then(|style| css_declaration(style, "visibility"))
    {
        Some("hidden" | "collapse") => true,
        Some("visible") => false,
        _ => inherited,
    }
}

/// Winning value of CSS property `property` in an inline `style` attribute, respecting
/// `!important` precedence over later non-important declarations.
pub(super) fn css_declaration<'a>(style: &'a str, property: &str) -> Option<&'a str> {
    let mut found: Option<(&'a str, bool)> = None;
    for decl in style.split(';') {
        let Some((name, raw_value)) = decl.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case(property) {
            continue;
        }
        let (stripped, important) = split_important(raw_value.trim());
        let value = stripped.trim();
        let canonical = if value.eq_ignore_ascii_case("none") {
            "none"
        } else if value.eq_ignore_ascii_case("hidden") {
            "hidden"
        } else if value.eq_ignore_ascii_case("collapse") {
            "collapse"
        } else if value.eq_ignore_ascii_case("visible") {
            "visible"
        } else {
            ""
        };
        let replace = match found {
            None => true,
            Some((_, prev_important)) => important || !prev_important,
        };
        if replace {
            found = Some((canonical, important));
        }
    }
    found.map(|(value, _)| value)
}

fn split_important(value: &str) -> (&str, bool) {
    if let Some((before, after)) = value.rsplit_once('!') {
        if after.trim().eq_ignore_ascii_case("important") {
            return (before, true);
        }
    }
    (value, false)
}

pub(super) fn has_class_hint(element: ElementRef<'_>, needles: &[&str]) -> bool {
    let Some(class) = element.value().attr("class") else {
        return false;
    };
    class.split_whitespace().any(|token| {
        let lower = token.to_ascii_lowercase();
        needles.iter().any(|needle| lower.contains(needle))
    })
}

/// Normalize a raw URL attribute: upgrade `//` to `https://`, allow only `http` and `https`
/// with a non-empty host and no embedded credentials, and enforce length and control-char bounds.
pub(super) fn web_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return None;
    }
    let full = match raw.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => raw.to_owned(),
    };
    let parsed = Url::parse(&full).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let normalized = String::from(parsed);
    (normalized.len() <= MAX_URL_BYTES && !normalized.chars().any(char::is_control))
        .then_some(normalized)
}

pub(super) fn attr_url(element: ElementRef<'_>, attrs: &[&str]) -> Option<String> {
    attrs
        .iter()
        .find_map(|name| element.value().attr(name).and_then(web_url))
}

pub(super) fn attr_poster(element: ElementRef<'_>, attrs: &[&str]) -> Option<String> {
    attrs.iter().find_map(|name| {
        let raw = element.value().attr(name)?.trim();
        web_url(raw).or_else(|| {
            if raw.len() > MAX_URL_BYTES * 3 {
                return None;
            }
            let encoded_http = raw
                .as_bytes()
                .get(..13)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"http%3a%2f%2f"));
            let encoded_https = raw
                .as_bytes()
                .get(..14)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"https%3a%2f%2f"));
            if encoded_http || encoded_https {
                percent_decode_utf8(raw).and_then(|decoded| web_url(&decoded))
            } else {
                None
            }
        })
    })
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hi = hex_nibble(*bytes.get(index + 1)?)?;
            let lo = hex_nibble(*bytes.get(index + 2)?)?;
            out.push((hi << 4) | lo);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn clean_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut gap = false;
    let mut count = 0usize;
    for ch in raw.chars() {
        if ch.is_whitespace() || matches!(ch, '\u{200b}' | '\u{feff}') {
            gap = !out.is_empty();
        } else if ch.is_control() {
            // Never emit terminal or other control characters.
        } else {
            if gap {
                if count >= max_chars {
                    break;
                }
                out.push(' ');
                count += 1;
                gap = false;
            }
            if count >= max_chars {
                break;
            }
            out.push(ch);
            count += 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

pub(super) fn attr_text(
    element: ElementRef<'_>,
    attrs: &[&str],
    max_chars: usize,
) -> Option<String> {
    attrs.iter().find_map(|name| {
        element
            .value()
            .attr(name)
            .and_then(|v| clean_text(v, max_chars))
    })
}

pub(super) fn url_query_id(url: &str, keys: &[&str]) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    for key in keys {
        if let Some((_, value)) = parsed
            .query_pairs()
            .find(|(k, v)| k.eq_ignore_ascii_case(key) && !v.trim().is_empty())
        {
            if let Some(cleaned) = clean_text(&value, MAX_ID_CHARS) {
                return Some(cleaned);
            }
        }
    }
    None
}

pub(super) fn parse_pixels(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let numeric = if bytes.len() >= 2 && bytes[bytes.len() - 2..].eq_ignore_ascii_case(b"px") {
        trimmed[..trimmed.len() - 2].trim()
    } else {
        trimmed
    };
    if numeric.is_empty() || !numeric.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = numeric.parse::<u32>().ok()?;
    (1..=MAX_PIXEL_DIMENSION).contains(&value).then_some(value)
}

pub(super) fn attr_pixels(element: ElementRef<'_>, attrs: &[&str]) -> Option<u32> {
    attrs
        .iter()
        .find_map(|name| element.value().attr(name).and_then(parse_pixels))
}

fn parse_clock_seconds(raw: &str) -> Option<u32> {
    let parts: Vec<&str> = raw.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut total: u64 = 0;
    for (index, part) in parts.iter().enumerate() {
        let part = part.trim();
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value = part.parse::<u64>().ok()?;
        if index > 0 && value >= 60 {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(value)?;
    }
    let seconds = u32::try_from(total).ok()?;
    (1..=MAX_DURATION_SECONDS)
        .contains(&seconds)
        .then_some(seconds)
}

fn parse_seconds(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        return parse_clock_seconds(trimmed);
    }
    let value = if let Some((whole, frac)) = trimmed.split_once('.') {
        if whole.is_empty()
            || frac.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || !frac.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let base = whole.parse::<u64>().ok()?;
        let round_up = u64::from(frac.as_bytes()[0] >= b'5');
        base.checked_add(round_up)?
    } else {
        if !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        trimmed.parse::<u64>().ok()?
    };
    let seconds = u32::try_from(value).ok()?;
    (1..=MAX_DURATION_SECONDS)
        .contains(&seconds)
        .then_some(seconds)
}

pub(super) fn attr_seconds(element: ElementRef<'_>, attrs: &[&str]) -> Option<u32> {
    attrs
        .iter()
        .find_map(|name| element.value().attr(name).and_then(parse_seconds))
}

pub(super) fn attr_clock_seconds(element: ElementRef<'_>, attrs: &[&str]) -> Option<u32> {
    attrs.iter().find_map(|name| {
        let raw = element.value().attr(name)?.trim();
        raw.contains(':')
            .then(|| parse_clock_seconds(raw))
            .flatten()
    })
}

pub(super) fn attr_millis_or_clock_seconds(element: ElementRef<'_>, attrs: &[&str]) -> Option<u32> {
    attrs.iter().find_map(|name| {
        let raw = element.value().attr(name)?.trim();
        if raw.contains(':') {
            return parse_clock_seconds(raw);
        }
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let millis = raw.parse::<u64>().ok()?;
        if millis == 0 {
            return None;
        }
        let rounded = millis.saturating_add(500) / 1000;
        let seconds = u32::try_from(rounded.max(1)).ok()?;
        (1..=MAX_DURATION_SECONDS)
            .contains(&seconds)
            .then_some(seconds)
    })
}

pub(super) fn detect_format(
    kind: ArticleMediaKind,
    url: Option<&str>,
    mime_type: Option<&str>,
    data_type: Option<&str>,
) -> Option<String> {
    if let Some(url) = url {
        if let Ok(parsed) = Url::parse(url) {
            if let Some((_, fmt)) = parsed
                .query_pairs()
                .find(|(k, _)| k.eq_ignore_ascii_case("wx_fmt"))
            {
                if let Some(normalized) = normalize_format(kind, &fmt) {
                    return Some(normalized);
                }
            }
        }
    }
    if let Some(raw) = data_type {
        if let Some(normalized) = normalize_format(kind, raw) {
            return Some(normalized);
        }
    }
    if let Some(raw) = mime_type {
        if let Some(normalized) = normalize_format(kind, raw) {
            return Some(normalized);
        }
    }
    url.and_then(|url| extension_format(kind, url))
}

pub(super) fn has_known_extension(url: &str, kind: ArticleMediaKind) -> bool {
    extension_format(kind, url).is_some()
}

fn extension_format(kind: ArticleMediaKind, url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let segment = parsed.path_segments()?.next_back()?;
    let (_, ext) = segment.rsplit_once('.')?;
    normalize_format(kind, ext)
}

fn normalize_format(kind: ArticleMediaKind, raw: &str) -> Option<String> {
    let token = raw.split(';').next()?.trim().to_ascii_lowercase();
    let sub = token.split_once('/').map_or(token.as_str(), |(_, s)| s);
    let canonical = match kind {
        ArticleMediaKind::Image => match sub {
            "jpg" | "jpeg" | "pjpeg" => "jpeg",
            "png" => "png",
            "gif" => "gif",
            "webp" => "webp",
            "bmp" => "bmp",
            "svg" | "svg+xml" => "svg",
            "avif" => "avif",
            "heic" => "heic",
            "heif" => "heif",
            "ico" | "x-icon" => "ico",
            "tif" | "tiff" => "tiff",
            _ => return None,
        },
        ArticleMediaKind::Video => match sub {
            "mp4" => "mp4",
            "webm" => "webm",
            "m3u8" | "vnd.apple.mpegurl" | "x-mpegurl" => "m3u8",
            "mov" | "quicktime" => "mov",
            "ogv" | "ogg" => "ogv",
            "mkv" | "x-matroska" => "mkv",
            "flv" | "x-flv" => "flv",
            "ts" | "mp2t" => "ts",
            "avi" | "x-msvideo" => "avi",
            "3gp" | "3gpp" => "3gp",
            _ => return None,
        },
        ArticleMediaKind::Audio => match sub {
            "mp3" | "mpeg" => "mp3",
            "m4a" | "mp4" | "x-m4a" => "m4a",
            "aac" | "x-aac" => "aac",
            "ogg" | "oga" => "ogg",
            "wav" | "x-wav" | "wave" => "wav",
            "webm" => "webm",
            "flac" => "flac",
            "amr" => "amr",
            "silk" => "silk",
            "opus" => "opus",
            "wma" | "x-ms-wma" => "wma",
            _ => return None,
        },
    };
    Some(canonical.to_owned())
}
