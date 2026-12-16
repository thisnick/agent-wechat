//! Extracts structured metadata for visible media items inside an Official Account
//! article's `#js_content` container, in document order.
//!
//! Only metadata declared in the HTML is read: scripts are never run, media URLs are
//! never fetched, and playback URLs are never synthesized from ID-only references.
#[path = "article_media_parse.rs"]
mod parse;

use parse::{
    attr_clock_seconds, attr_millis_or_clock_seconds, attr_pixels, attr_poster, attr_seconds,
    attr_text, attr_url, detect_format, has_class_hint, has_known_extension, is_skipped_subtree,
    url_query_id, visibility_hidden,
};
use scraper::{ElementRef, Node};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum DOM nesting depth walked while scanning `#js_content`.
const MAX_DEPTH: usize = 200;
/// Maximum media items extracted from a single article page.
const MAX_MEDIA_ITEMS: usize = 500;
/// Maximum normalized URL byte length accepted for media or poster URLs.
const MAX_URL_BYTES: usize = 8192;
/// Maximum characters retained for `alt` or `title` metadata.
const MAX_TEXT_CHARS: usize = 512;
/// Maximum characters retained for `media_id` metadata.
const MAX_ID_CHARS: usize = 256;
/// Maximum pixel width or height accepted as a declared dimension.
const MAX_PIXEL_DIMENSION: u32 = 100_000;
/// Maximum playback duration accepted (7 days, in seconds).
const MAX_DURATION_SECONDS: u32 = 86_400 * 7;

/// Kind of visible media item declared inside an Official Account article body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArticleMediaKind {
    /// An image element (`<img>`).
    Image,
    /// A video element, embedded video player, or video reference.
    Video,
    /// An audio element, embedded audio/music player, or audio reference.
    Audio,
}

/// How the article page references a media item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArticleMediaSourceKind {
    /// A direct media resource URL declared by the page.
    Direct,
    /// An embedded player URL declared by the page (such as a video `<iframe>`).
    Player,
    /// A media identifier declared by the page without a direct media or player URL.
    Reference,
}

/// One visible media item declared in an Official Account article's body (`#js_content`),
/// in document order. Contains only metadata declared in the HTML; never requests media
/// or synthesizes playback addresses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArticleMedia {
    /// Whether this item is an image, video, or audio entry.
    pub kind: ArticleMediaKind,
    /// Whether `url` is a direct media resource, an embedded player, or absent (`reference`).
    pub source_kind: ArticleMediaSourceKind,
    /// Normalized `http://` or `https://` media or player URL declared on the element.
    /// Omitted when the page gives only a media ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Declared image or media format (for example `gif`, `png`, `jpeg`, `webp`, `mp4`, `mp3`),
    /// when the element or its URL declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub format: Option<String>,
    /// Normalized `http://` or `https://` poster or cover image URL declared on the element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub poster_url: Option<String>,
    /// Alternative text declared on an image (`alt`), if non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alt: Option<String>,
    /// Title or name declared on the media element, if non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Declared pixel width, when the element specifies a positive integer pixel width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    /// Declared pixel height, when the element specifies a positive integer pixel height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
    /// Declared playback duration in whole seconds, when the element specifies one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_seconds: Option<u32>,
    /// Media identifier declared on the element (such as `voice_encode_fileid`, `vid`, `mid`,
    /// or `data-mpvid`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub media_id: Option<String>,
}

/// Extract visible media items from `#js_content` in document order.
///
/// `#js_content` itself commonly carries `visibility: hidden; opacity: 0;` in raw WeChat HTML
/// before page scripts unhide it, so visibility checks apply only to its descendants.
pub(crate) fn extract(body: ElementRef<'_>) -> Vec<ArticleMedia> {
    let mut items = Vec::new();
    walk_children(body, 0, false, &mut items);
    items
}

fn walk_children(
    parent: ElementRef<'_>,
    depth: usize,
    inherited_hidden: bool,
    out: &mut Vec<ArticleMedia>,
) {
    if depth > MAX_DEPTH || out.len() >= MAX_MEDIA_ITEMS {
        return;
    }
    for child in parent.children() {
        if out.len() >= MAX_MEDIA_ITEMS {
            return;
        }
        let Node::Element(_) = child.value() else {
            continue;
        };
        let Some(element) = ElementRef::wrap(child) else {
            continue;
        };
        if is_skipped_subtree(element) {
            continue;
        }
        let hidden = visibility_hidden(element, inherited_hidden);
        let name = element.value().name();
        if is_media_tag(name) {
            if !hidden {
                if let Some(item) = extract_element(element) {
                    out.push(item);
                }
            }
            // Do not descend into media/custom tags (fallback HTML or `<source>` children).
            continue;
        }
        if name.starts_with("mp-") || matches!(name, "object" | "embed" | "canvas") {
            continue;
        }
        walk_children(element, depth + 1, hidden, out);
    }
}

fn is_media_tag(name: &str) -> bool {
    matches!(
        name,
        "img"
            | "iframe"
            | "video"
            | "audio"
            | "mpvoice"
            | "qqmusic"
            | "mpvideo"
            | "mp-common-mpaudio"
            | "mp-common-video"
            | "mp-common-videosnap"
    )
}

fn extract_element(element: ElementRef<'_>) -> Option<ArticleMedia> {
    match element.value().name() {
        "img" => extract_img(element),
        "iframe" => extract_iframe(element),
        "video" => extract_html_media(element, ArticleMediaKind::Video),
        "audio" => extract_html_media(element, ArticleMediaKind::Audio),
        "mpvoice" | "mp-common-mpaudio" => extract_mpvoice(element),
        "qqmusic" => extract_qqmusic(element),
        "mp-common-videosnap" => extract_videosnap(element),
        "mp-common-video" | "mpvideo" => extract_mpvideo(element),
        _ => None,
    }
}

fn extract_img(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let url = attr_url(element, &["data-src", "src"])?;
    let format = detect_format(
        ArticleMediaKind::Image,
        Some(&url),
        element.value().attr("type"),
        element.value().attr("data-type"),
    );
    Some(ArticleMedia {
        kind: ArticleMediaKind::Image,
        source_kind: ArticleMediaSourceKind::Direct,
        url: Some(url),
        format,
        poster_url: None,
        alt: attr_text(element, &["alt"], MAX_TEXT_CHARS),
        title: attr_text(element, &["title"], MAX_TEXT_CHARS),
        width: attr_pixels(element, &["data-w", "width"]),
        height: attr_pixels(element, &["data-h", "height"]),
        duration_seconds: None,
        media_id: None,
    })
}

fn extract_iframe(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let url = attr_url(element, &["data-src", "src"]);
    let audio_url = attr_url(element, &["data-audiourl", "audiourl"]);
    let video_id = attr_text(
        element,
        &["data-mpvid", "mpvid", "data-vid", "vid"],
        MAX_ID_CHARS,
    )
    .or_else(|| {
        url.as_deref()
            .and_then(|u| url_query_id(u, &["mpvid", "vid"]))
    });
    // Classify audio iframes only on unambiguous audio/music signals: `?mid=` alone also
    // appears on non-media WeChat embeds such as polls (`newappmsgvote?mid=...`).
    let voice_id = attr_text(
        element,
        &["voice_encode_fileid", "data-voice-id"],
        MAX_ID_CHARS,
    )
    .or_else(|| {
        url.as_deref()
            .and_then(|u| url_query_id(u, &["voice_encode_fileid"]))
    });
    let has_voice_id = voice_id.is_some();
    let explicit_audio_id = voice_id.or_else(|| attr_text(element, &["musicid"], MAX_ID_CHARS));

    let is_video = has_class_hint(element, &["video"]) || video_id.is_some();
    let is_audio = has_class_hint(element, &["audio", "voice", "music"])
        || audio_url.is_some()
        || explicit_audio_id.is_some();

    if is_video {
        let (source_kind, chosen_url) = match url {
            Some(url) => (ArticleMediaSourceKind::Player, Some(url)),
            None if video_id.is_some() => (ArticleMediaSourceKind::Reference, None),
            None => return None,
        };
        let format = detect_format(
            ArticleMediaKind::Video,
            chosen_url.as_deref(),
            element.value().attr("type"),
            element.value().attr("data-type"),
        );
        return Some(ArticleMedia {
            kind: ArticleMediaKind::Video,
            source_kind,
            url: chosen_url,
            format,
            poster_url: attr_poster(element, &["data-cover", "cover", "data-poster", "poster"]),
            alt: None,
            title: attr_text(
                element,
                &["title", "data-title", "name", "data-name"],
                MAX_TEXT_CHARS,
            ),
            width: attr_pixels(element, &["data-w", "width"]),
            height: attr_pixels(element, &["data-h", "height"]),
            duration_seconds: attr_seconds(element, &["data-duration", "duration"]),
            media_id: video_id,
        });
    }

    if is_audio {
        let audio_id = explicit_audio_id
            .or_else(|| attr_text(element, &["mid", "data-mid", "songmid"], MAX_ID_CHARS))
            .or_else(|| url.as_deref().and_then(|u| url_query_id(u, &["mid"])));
        let (source_kind, chosen_url) = if let Some(direct) = audio_url {
            (ArticleMediaSourceKind::Direct, Some(direct))
        } else if let Some(player) = url {
            (ArticleMediaSourceKind::Player, Some(player))
        } else if audio_id.is_some() {
            (ArticleMediaSourceKind::Reference, None)
        } else {
            return None;
        };
        // Only WeChat voice embeds reliably encode bare numeric `play_length` in milliseconds;
        // QQ Music and other embeds vary across templates, so require explicit `duration` or
        // unambiguous `MM:SS` clock text there.
        let is_music_embed = has_class_hint(element, &["qqmusic", "music"])
            || element.value().attr("musicid").is_some()
            || element.value().attr("songmid").is_some()
            || element.value().attr("music_name").is_some()
            || element.value().attr("albumurl").is_some();
        let is_voice_embed =
            !is_music_embed && (has_voice_id || has_class_hint(element, &["voice"]));
        let duration_seconds =
            attr_seconds(element, &["duration", "data-duration"]).or_else(|| {
                if is_voice_embed {
                    attr_millis_or_clock_seconds(element, &["play_length", "data-play-length"])
                } else {
                    attr_clock_seconds(element, &["play_length", "data-play-length"])
                }
            });
        let format = detect_format(
            ArticleMediaKind::Audio,
            chosen_url.as_deref(),
            element.value().attr("type"),
            element.value().attr("data-type"),
        );
        return Some(ArticleMedia {
            kind: ArticleMediaKind::Audio,
            source_kind,
            url: chosen_url,
            format,
            poster_url: attr_poster(
                element,
                &["albumurl", "data-cover", "cover", "data-poster", "poster"],
            ),
            alt: None,
            title: attr_text(
                element,
                &["music_name", "name", "data-name", "title", "data-title"],
                MAX_TEXT_CHARS,
            ),
            width: attr_pixels(element, &["data-w", "width"]),
            height: attr_pixels(element, &["data-h", "height"]),
            duration_seconds,
            media_id: audio_id,
        });
    }

    None
}

fn extract_html_media(element: ElementRef<'_>, kind: ArticleMediaKind) -> Option<ArticleMedia> {
    let mut url = attr_url(element, &["data-src", "src"]);
    let mut source_type = element.value().attr("type");
    if url.is_none() {
        for child in element.children().filter_map(ElementRef::wrap) {
            if child.value().name() != "source" {
                continue;
            }
            if let Some(candidate) = attr_url(child, &["data-src", "src"]) {
                url = Some(candidate);
                if source_type.is_none() {
                    source_type = child.value().attr("type");
                }
                break;
            }
        }
    }
    let id_attrs: &[&str] = match kind {
        ArticleMediaKind::Video => &["data-mpvid", "mpvid", "data-vid", "vid", "data-media-id"],
        ArticleMediaKind::Audio => &[
            "voice_encode_fileid",
            "data-voice-id",
            "data-media-id",
            "mid",
        ],
        ArticleMediaKind::Image => &[],
    };
    let media_id = attr_text(element, id_attrs, MAX_ID_CHARS);
    let source_kind = if url.is_some() {
        ArticleMediaSourceKind::Direct
    } else if media_id.is_some() {
        ArticleMediaSourceKind::Reference
    } else {
        return None;
    };
    let format = detect_format(
        kind,
        url.as_deref(),
        source_type,
        element.value().attr("data-type"),
    );
    Some(ArticleMedia {
        kind,
        source_kind,
        url,
        format,
        poster_url: attr_poster(element, &["poster", "data-poster", "data-cover", "cover"]),
        alt: None,
        title: attr_text(
            element,
            &["title", "data-title", "name", "data-name"],
            MAX_TEXT_CHARS,
        ),
        width: attr_pixels(element, &["data-w", "width"]),
        height: attr_pixels(element, &["data-h", "height"]),
        duration_seconds: attr_seconds(element, &["data-duration", "duration"]),
        media_id,
    })
}

fn extract_mpvoice(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let media_id = attr_text(
        element,
        &[
            "voice_encode_fileid",
            "data-voice-id",
            "data-fileid",
            "fileid",
            "mid",
        ],
        MAX_ID_CHARS,
    );
    let (source_kind, url) = if let Some(direct) = attr_url(element, &["audiourl", "data-audiourl"])
    {
        (ArticleMediaSourceKind::Direct, Some(direct))
    } else if let Some(candidate) = attr_url(element, &["data-src", "src"]) {
        if has_known_extension(&candidate, ArticleMediaKind::Audio) {
            (ArticleMediaSourceKind::Direct, Some(candidate))
        } else {
            (ArticleMediaSourceKind::Player, Some(candidate))
        }
    } else if media_id.is_some() {
        (ArticleMediaSourceKind::Reference, None)
    } else {
        return None;
    };
    let duration_seconds = attr_seconds(element, &["duration", "data-duration"])
        .or_else(|| attr_millis_or_clock_seconds(element, &["play_length", "data-play-length"]));
    let format = detect_format(
        ArticleMediaKind::Audio,
        url.as_deref(),
        element.value().attr("type"),
        element.value().attr("data-type"),
    );
    Some(ArticleMedia {
        kind: ArticleMediaKind::Audio,
        source_kind,
        url,
        format,
        poster_url: attr_poster(element, &["cover", "data-cover", "poster", "data-poster"]),
        alt: None,
        title: attr_text(
            element,
            &["name", "data-name", "title", "data-title"],
            MAX_TEXT_CHARS,
        ),
        width: None,
        height: None,
        duration_seconds,
        media_id,
    })
}

fn extract_qqmusic(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let media_id = attr_text(
        element,
        &["mid", "musicid", "data-mid", "songmid"],
        MAX_ID_CHARS,
    );
    let (source_kind, url) = if let Some(direct) = attr_url(element, &["audiourl", "data-audiourl"])
    {
        (ArticleMediaSourceKind::Direct, Some(direct))
    } else if let Some(player) = attr_url(element, &["data-src", "src"]) {
        (ArticleMediaSourceKind::Player, Some(player))
    } else if media_id.is_some() {
        (ArticleMediaSourceKind::Reference, None)
    } else {
        return None;
    };
    let format = detect_format(
        ArticleMediaKind::Audio,
        url.as_deref(),
        element.value().attr("type"),
        element.value().attr("data-type"),
    );
    Some(ArticleMedia {
        kind: ArticleMediaKind::Audio,
        source_kind,
        url,
        format,
        poster_url: attr_poster(
            element,
            &["albumurl", "cover", "data-cover", "poster", "data-poster"],
        ),
        alt: None,
        title: attr_text(
            element,
            &["music_name", "name", "title", "data-title"],
            MAX_TEXT_CHARS,
        ),
        width: None,
        height: None,
        // Bare numeric `play_length` units on `<qqmusic>` vary across templates, so omit
        // `duration_seconds` unless an explicit `duration` or unambiguous `MM:SS` value is given.
        duration_seconds: attr_seconds(element, &["duration", "data-duration"])
            .or_else(|| attr_clock_seconds(element, &["play_length", "data-play-length"])),
        media_id,
    })
}

fn extract_videosnap(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let media_id = attr_text(
        element,
        &["data-id", "data-feed-id", "data-mpvid", "data-nonceid"],
        MAX_ID_CHARS,
    )?;
    Some(ArticleMedia {
        kind: ArticleMediaKind::Video,
        source_kind: ArticleMediaSourceKind::Reference,
        url: None,
        format: None,
        poster_url: attr_poster(element, &["data-cover", "data-poster", "data-url"]),
        alt: None,
        title: attr_text(
            element,
            &["data-title", "data-desc", "title"],
            MAX_TEXT_CHARS,
        ),
        width: attr_pixels(element, &["data-width", "data-w", "width"]),
        height: attr_pixels(element, &["data-height", "data-h", "height"]),
        duration_seconds: attr_seconds(element, &["data-duration", "duration"]),
        media_id: Some(media_id),
    })
}

fn extract_mpvideo(element: ElementRef<'_>) -> Option<ArticleMedia> {
    let media_id = attr_text(
        element,
        &["data-mpvid", "mpvid", "data-vid", "vid", "data-id"],
        MAX_ID_CHARS,
    );
    let (source_kind, url) = if let Some(candidate) = attr_url(element, &["data-src", "src"]) {
        if has_known_extension(&candidate, ArticleMediaKind::Video) {
            (ArticleMediaSourceKind::Direct, Some(candidate))
        } else {
            (ArticleMediaSourceKind::Player, Some(candidate))
        }
    } else if media_id.is_some() {
        (ArticleMediaSourceKind::Reference, None)
    } else {
        return None;
    };
    let format = detect_format(
        ArticleMediaKind::Video,
        url.as_deref(),
        element.value().attr("type"),
        element.value().attr("data-type"),
    );
    Some(ArticleMedia {
        kind: ArticleMediaKind::Video,
        source_kind,
        url,
        format,
        poster_url: attr_poster(element, &["data-cover", "cover", "poster", "data-poster"]),
        alt: None,
        title: attr_text(element, &["data-title", "title", "name"], MAX_TEXT_CHARS),
        width: attr_pixels(element, &["data-w", "width"]),
        height: attr_pixels(element, &["data-h", "height"]),
        duration_seconds: attr_seconds(element, &["data-duration", "duration"]),
        media_id,
    })
}

#[cfg(test)]
#[path = "article_media_tests.rs"]
mod tests;
