//! Media and single-video playback metadata of stored Channels Moments posts
//! (`ContentObject` types 28 and 36), read from `<finderFeed>` and, for type 36,
//! `<finderMegaVideo>`.
//!
//! Values are returned as stored. Cover addresses are not checked here; callers
//! decide which addresses they accept. Single-video playback identifiers are
//! returned only when `<finderFeed>` unambiguously describes one retrievable
//! video (`feedType` 4, `mediaCount` 1, `mediaType` 4) with a canonical nonzero
//! `objectId` and a valid `objectNonceId`.
use super::post::read_item;
use super::sns_xml::{as_u32, Src};
use super::{MOMENT_CONTENT_CHANNELS, MOMENT_CONTENT_CHANNELS_MEGA_VIDEO};

/// Retrievable single-video identifiers of a stored Channels Moments post
/// (`<finderFeed>`). `Debug` output leaves out the identifiers.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MomentChannelsVideo {
    /// Canonical nonzero Channels object ID (`objectId`).
    pub object_id: u64,
    /// Channels object nonce (`objectNonceId`).
    pub object_nonce_id: String,
}

impl std::fmt::Debug for MomentChannelsVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MomentChannelsVideo(<redacted>)")
    }
}

/// Media and playback metadata of a stored Channels Moments post (types 28 and
/// 36). `Debug` output leaves out the cover address and video identifiers.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MomentChannelsPost {
    /// Cover image address (`coverUrl`, else `thumbUrl`), empty when absent.
    /// Callers decide which addresses they accept.
    pub cover_url: String,
    /// Width in pixels, or 0 when absent or not positive.
    pub width: u32,
    /// Height in pixels, or 0 when absent or not positive.
    pub height: u32,
    /// Video length in seconds (`videoPlayDuration`), or 0 when absent or not
    /// positive.
    pub duration_seconds: u32,
    /// The post's single retrievable video, when `<finderFeed>` matches the
    /// single-video shape (`feedType` 4, `mediaCount` 1, `mediaType` 4) with
    /// valid `objectId` and `objectNonceId`.
    pub video: Option<MomentChannelsVideo>,
}

impl std::fmt::Debug for MomentChannelsPost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MomentChannelsPost")
            .field(
                "cover_url",
                &(!self.cover_url.is_empty()).then_some("[redacted]"),
            )
            .field("width", &self.width)
            .field("height", &self.height)
            .field("duration_seconds", &self.duration_seconds)
            .field("video", &self.video)
            .finish()
    }
}

impl MomentChannelsPost {
    /// Read the Channels media metadata of a stored `<SnsDataItem>` (or a bare
    /// `<TimelineObject>`): `None` when its `ContentObject` type is not a
    /// Channels post (28 or 36), or when it holds no cover, dimensions,
    /// duration or retrievable video.
    pub fn parse(content: &str) -> crate::Result<Option<Self>> {
        read_item(content, |t, _| Self::read(t))
    }

    fn read(t: Src<'_, '_>) -> Option<Self> {
        let c = t.child("ContentObject");
        let content_type = as_u32(c.either("contentStyle", "type").text());
        if !matches!(
            content_type,
            MOMENT_CONTENT_CHANNELS | MOMENT_CONTENT_CHANNELS_MEGA_VIDEO
        ) {
            return None;
        }
        let feed = c.child("finderFeed");
        let feed_media = feed.child("mediaList").child("media");
        let mega_media = if content_type == MOMENT_CONTENT_CHANNELS_MEGA_VIDEO {
            c.child("finderMegaVideo").child("mediaList").child("media")
        } else {
            Src(None)
        };
        let feed_cover = media_cover(feed_media);
        let mega_cover = media_cover(mega_media);
        let (selected, cover_url) = if !feed_cover.is_empty() {
            (feed_media, feed_cover)
        } else if !mega_cover.is_empty() {
            (mega_media, mega_cover)
        } else if feed_media.present() {
            (feed_media, String::new())
        } else {
            (mega_media, String::new())
        };
        let width = as_u32(selected.str("width"));
        let height = as_u32(selected.str("height"));
        let duration_seconds = positive_duration(selected.str("videoPlayDuration"));
        let video = c.0.and_then(parse_video);
        if cover_url.is_empty()
            && width == 0
            && height == 0
            && duration_seconds == 0
            && video.is_none()
        {
            return None;
        }
        Some(Self {
            cover_url,
            width,
            height,
            duration_seconds,
            video,
        })
    }
}

fn media_cover(media: Src<'_, '_>) -> String {
    [media.str("coverUrl"), media.str("thumbUrl")]
        .into_iter()
        .map(str::trim)
        .find(|v| !v.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn positive_duration(raw: &str) -> u32 {
    raw.trim()
        .parse::<u64>()
        .ok()
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| u32::try_from(seconds).ok())
        .unwrap_or(0)
}

fn only_child<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'i>> {
    let mut matches = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = matches.next()?;
    (matches.next().is_none() && first.tag_name().namespace().is_none()).then_some(first)
}

fn leaf(node: roxmltree::Node<'_, '_>) -> Option<String> {
    if node.children().any(|n| n.is_element()) {
        return None;
    }
    Some(
        node.children()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect(),
    )
}

fn strict_text(node: roxmltree::Node<'_, '_>, name: &str, max: usize) -> Option<String> {
    let value = leaf(only_child(node, name)?)?;
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
    .then(|| value.to_owned())
}

fn strict_number(node: roxmltree::Node<'_, '_>, name: &str) -> Option<u64> {
    strict_text(node, name, 20).and_then(|value| value.parse::<u64>().ok())
}

fn canonical_u64(value: &str) -> Option<u64> {
    let number = value.parse::<u64>().ok()?;
    (number != 0 && number.to_string() == value).then_some(number)
}

/// Extract single-video playback identifiers from `<ContentObject>`'s
/// `<finderFeed>`, matching `wechat-protocol`'s chat Channels card rules.
fn parse_video(content: roxmltree::Node<'_, '_>) -> Option<MomentChannelsVideo> {
    let finder = only_child(content, "finderFeed")?;
    let media = only_child(finder, "mediaList").and_then(|list| only_child(list, "media"))?;
    let object_id = canonical_u64(&strict_text(finder, "objectId", 20)?)?;
    let object_nonce_id = strict_text(finder, "objectNonceId", 256)?;
    let prefix = object_nonce_id.split('_').next()?;
    if prefix.is_empty() || prefix.len() > 20 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    prefix.parse::<u64>().ok()?;
    let video_shape = strict_number(finder, "feedType") == Some(4)
        && strict_number(finder, "mediaCount") == Some(1)
        && strict_number(media, "mediaType") == Some(4);
    video_shape.then_some(MomentChannelsVideo {
        object_id,
        object_nonce_id,
    })
}
