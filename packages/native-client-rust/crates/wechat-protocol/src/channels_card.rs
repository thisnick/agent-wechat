//! Reading a received Channels post card (app message subtype `51`) from its
//! `<finderFeed>`. A Channels card's own `title` and `url` hold WeChat's upgrade
//! notice for clients that cannot render the post, so the card is read from
//! `finderFeed` instead. Nothing here contacts Channels.
use crate::xml_read::{leaf, only_child};
use crate::ChannelsPost;

/// App-message subtype of a Channels post card.
pub const CHANNELS_POST_SUBTYPE: i32 = 51;

/// A received Channels post card. `Debug` output leaves out the cover URL, which may be signed,
/// and the post identifiers.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChannelsPostCard {
    /// Post description (`desc`).
    pub description: Option<String>,
    /// Publisher name (`nickname`).
    pub publisher: Option<String>,
    /// Video length in seconds (`videoPlayDuration` of the first media item), when positive.
    pub duration_seconds: Option<u32>,
    /// Cover image URL (`coverUrl`, else `thumbUrl`), when it passes the link-thumbnail check.
    pub cover_url: Option<String>,
    /// The post's single video, when the card describes exactly one retrievable video
    /// (`feedType` 4, `mediaCount` 1, `mediaType` 4). Use it with the Channels video lookup.
    pub video: Option<ChannelsPost>,
}

impl std::fmt::Debug for ChannelsPostCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelsPostCard")
            .field("description", &self.description)
            .field("publisher", &self.publisher)
            .field("duration_seconds", &self.duration_seconds)
            .field("cover_url", &self.cover_url.as_ref().map(|_| "[redacted]"))
            .field("video", &self.video)
            .finish()
    }
}

fn text(node: roxmltree::Node<'_, '_>, name: &str, max: usize) -> Option<String> {
    let value = leaf(only_child(node, name)?)?;
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
    .then(|| value.to_owned())
}

fn canonical_u64(value: &str) -> Option<u64> {
    let number = value.parse::<u64>().ok()?;
    (number != 0 && number.to_string() == value).then_some(number)
}

/// Read the post card from an `<appmsg>` node. Kept crate-private so the public API takes text.
fn from_app(app: roxmltree::Node<'_, '_>) -> Option<ChannelsPostCard> {
    let finder = only_child(app, "finderFeed")?;
    let media = only_child(finder, "mediaList").and_then(|list| only_child(list, "media"));
    let number = |node: roxmltree::Node<'_, '_>, name: &str| {
        text(node, name, 20).and_then(|value| value.parse::<u64>().ok())
    };
    let duration_seconds = media
        .and_then(|media| number(media, "videoPlayDuration"))
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| u32::try_from(seconds).ok());
    let description = text(finder, "desc", 16384);
    let publisher = text(finder, "nickname", 1024);
    let video = (|| {
        let object_id = canonical_u64(&text(finder, "objectId", 20)?)?;
        let nonce = text(finder, "objectNonceId", 256)?;
        let prefix = nonce.split('_').next()?;
        if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        prefix.parse::<u64>().ok()?;
        let media = media?;
        let video_shape = number(finder, "feedType") == Some(4)
            && number(finder, "mediaCount") == Some(1)
            && number(media, "mediaType") == Some(4);
        video_shape.then_some(ChannelsPost { object_id, nonce })
    })();
    if description.is_none() && publisher.is_none() && video.is_none() {
        return None;
    }
    let cover_url = media.and_then(|media| {
        ["coverUrl", "thumbUrl"].into_iter().find_map(|name| {
            text(media, name, 8192)
                .filter(|url| crate::media::validate_link_thumbnail_url(url).is_ok())
        })
    });
    Some(ChannelsPostCard {
        description,
        publisher,
        duration_seconds,
        cover_url,
        video,
    })
}

/// Read a Channels post card from a full `<msg><appmsg>` body with subtype `51`, after any
/// group sender prefix has been removed. None for other subtypes, a card with no
/// description, publisher or video, ambiguous XML or oversized input.
pub fn parse_channels_post_card(content: &str) -> Option<ChannelsPostCard> {
    let upper = content.to_ascii_uppercase();
    if content.len() > 256 * 1024 || upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content.trim_start(),
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = only_child(root, "appmsg")?;
    if leaf(only_child(app, "type")?)?.trim().parse::<i32>().ok()? != CHANNELS_POST_SUBTYPE {
        return None;
    }
    from_app(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like a received Channels video card; every value is synthetic.
    const CARD: &str = "<msg><appmsg><type>51</type><title>Upgrade notice</title><url>https://example.invalid/update/</url><finderFeed><objectId>18446744073709551000</objectId><feedType>4</feedType><nickname>Publisher</nickname><desc>Post &amp; description</desc><mediaCount>1</mediaCount><objectNonceId>12345678901234567890_0_38_12_4_private-context</objectNonceId><mediaList><media><thumbUrl>https://example.invalid/private-thumb</thumbUrl><videoPlayDuration>96</videoPlayDuration><url>https://example.invalid/private-video</url><coverUrl>https://example.invalid/private-cover</coverUrl><mediaType>4</mediaType></media></mediaList></finderFeed></appmsg></msg>";

    #[test]
    fn reads_a_single_video_post_from_finder_feed() {
        let card = parse_channels_post_card(CARD).unwrap();
        assert_eq!(card.description.as_deref(), Some("Post & description"));
        assert_eq!(card.publisher.as_deref(), Some("Publisher"));
        assert_eq!(card.duration_seconds, Some(96));
        assert_eq!(
            card.cover_url.as_deref(),
            Some("https://example.invalid/private-cover")
        );
        let video = card.video.unwrap();
        assert_eq!(video.object_id, 18446744073709551000);
        assert_eq!(
            video.nonce,
            "12345678901234567890_0_38_12_4_private-context"
        );
        let printed = format!("{:?}", parse_channels_post_card(CARD).unwrap());
        assert!(!printed.contains("private"), "{printed}");
    }

    #[test]
    fn only_one_retrievable_video_yields_a_post() {
        for xml in [
            CARD.replace("<feedType>4</feedType>", "<feedType>2</feedType>"),
            CARD.replace("<mediaCount>1</mediaCount>", "<mediaCount>2</mediaCount>"),
            CARD.replace("<mediaType>4</mediaType>", "<mediaType>2</mediaType>"),
            CARD.replace("18446744073709551000", "0"),
            CARD.replace("18446744073709551000", "018446744073709551000"),
            CARD.replace("12345678901234567890_", "abc_"),
        ] {
            let card = parse_channels_post_card(&xml).unwrap();
            assert!(card.video.is_none(), "{xml}");
        }
        assert!(
            parse_channels_post_card(&CARD.replace("<type>51</type>", "<type>5</type>")).is_none()
        );
        assert!(parse_channels_post_card(
            &CARD.replace("<finderFeed>", "<finderFeed/><finderFeed>")
        )
        .is_none());
        assert!(parse_channels_post_card(&CARD.replace("finderFeed", "unknownFeed")).is_none());
    }
}
