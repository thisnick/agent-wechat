//! The read model of a stored Moments post.
use super::sns_xml::{as_f32, as_i32, as_i64, as_u32, as_u64, Src};
use super::MomentLocalExtra;

/// One address of a stored media item (`<thumb>` or `<url>`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentMediaUrl {
    /// The CDN address.
    pub url: String,
    /// The `type` attribute.
    pub kind: i64,
    /// MD5 of the plain file, when given.
    pub md5: String,
    /// The `key` attribute.
    pub key: u64,
    /// The `enc_idx` attribute.
    pub enc_idx: i32,
    /// The `token` attribute.
    pub token: String,
}

/// `<media><type>` of a video.
pub const MOMENT_MEDIA_VIDEO: i32 = 6;
/// `<enc>` value saying the media is decrypted with `<enc key>`.
pub const MOMENT_MEDIA_ENC_WITH_KEY: i32 = 1;
/// `ContentObject` type of a photo post.
pub const MOMENT_CONTENT_PHOTOS: u32 = 1;
/// `ContentObject` type of a text post.
pub const MOMENT_CONTENT_TEXT: u32 = 2;
/// `ContentObject` type of a shared web page.
pub const MOMENT_CONTENT_LINK: u32 = 3;
/// `ContentObject` type of a video post.
pub const MOMENT_CONTENT_VIDEO: u32 = 15;
/// `ContentObject` type of a shared Channels post.
pub const MOMENT_CONTENT_CHANNELS: u32 = 28;
/// `ContentObject` type of a shared long Channels video, shown like a
/// Channels post.
pub const MOMENT_CONTENT_CHANNELS_MEGA_VIDEO: u32 = 36;

/// One photo or video of a stored post (`<media>`).
#[derive(Clone, Default, PartialEq)]
pub struct MomentMedia {
    /// Media ID, used in the media cache file names.
    pub id: String,
    /// Media type: 2 photo, 6 video.
    pub kind: i32,
    /// Title.
    pub title: String,
    /// Description.
    pub description: String,
    /// Thumbnails, the first being the one shown.
    pub thumbs: Vec<MomentMediaUrl>,
    /// The full photo or the video.
    pub url: Option<MomentMediaUrl>,
    /// Width, when known.
    pub width: u32,
    /// Height, when known.
    pub height: u32,
    /// Advertised size in bytes.
    pub total_size: i32,
    /// Advertised video length in seconds.
    pub video_duration: f32,
    /// `<enc>`'s value.
    pub enc: i32,
    /// `<enc>`'s `key`, used to decrypt when `enc` is 1.
    pub enc_key: u64,
}

impl MomentMedia {
    /// Whether this item is a video.
    pub fn is_video(&self) -> bool {
        self.kind == MOMENT_MEDIA_VIDEO
    }
    /// The `<enc key>` that decrypts the download, when `<enc>` says to use it.
    pub fn enc_key(&self) -> Option<u64> {
        (self.enc == MOMENT_MEDIA_ENC_WITH_KEY).then_some(self.enc_key)
    }
}

/// A stored post's location (`<location>`).
#[derive(Clone, Default, PartialEq)]
pub struct MomentLocation {
    /// City.
    pub city: String,
    /// Place name.
    pub poi_name: String,
    /// Place address.
    pub poi_address: String,
    /// Latitude.
    pub latitude: f32,
    /// Longitude.
    pub longitude: f32,
}

/// A shared Channels post: its `<finderFeed>`, with empty fields when the
/// post has none.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentFinderFeed {
    /// Channels author's name: `<finderFeed>`'s, or for a type-28 post
    /// without one, its live stream's, as the official client names it.
    pub nickname: String,
    /// Channels post text.
    pub desc: String,
}

/// A stored post, read from its `SnsTimeLine.content`.
#[derive(Clone, Default, PartialEq)]
pub struct MomentPost {
    /// Post ID.
    pub id: u64,
    /// Author.
    pub username: String,
    /// Creation time in Unix seconds.
    pub create_time: u32,
    /// Post text.
    pub content_desc: String,
    /// `ContentObject` type: 1 photos, 2 text, 3 link, 15 video, and others.
    pub content_type: u32,
    /// `ContentObject` sub-style.
    pub content_sub_style: u32,
    /// Shared title.
    pub title: String,
    /// Shared description.
    pub description: String,
    /// Shared address.
    pub content_url: String,
    /// Source account's name for a shared article.
    pub source_nickname: String,
    /// Photos and videos.
    pub media: Vec<MomentMedia>,
    /// Location, when the post has one with a place or city.
    pub location: Option<MomentLocation>,
    /// Shared Channels post, for a post of a Channels type (28 or 36) only:
    /// the official client classifies posts by type, so a `<finderFeed>` in
    /// a post of any other type is not read.
    pub finder_feed: Option<MomentFinderFeed>,
    /// Likes, comments and the other stored details.
    pub extra: MomentLocalExtra,
}

fn media_url(u: Src<'_, '_>) -> MomentMediaUrl {
    MomentMediaUrl {
        url: u.text().to_owned(),
        kind: as_i64(u.attr("type")),
        md5: u.attr("md5").to_owned(),
        key: as_u64(u.attr("key")),
        enc_idx: as_i32(u.attr("enc_idx")),
        token: u.attr("token").to_owned(),
    }
}

/// Read a stored `<SnsDataItem>` (or a bare `<TimelineObject>`) with `read`,
/// which is given its `<TimelineObject>` and `<LocalExtraInfo>`.
pub(super) fn read_item<T>(
    content: &str,
    read: impl FnOnce(Src<'_, '_>, Src<'_, '_>) -> T,
) -> crate::Result<T> {
    if content.len() > super::MAX_MOMENT_CONTENT_BYTES {
        return Err(crate::ProfileError::ResourceLimit);
    }
    // The official writer stores control characters as `&#NN;`, which an
    // XML 1.0 parser refuses; read them as U+FFFD instead.
    let (content, _) = super::sns_xml::parseable(content, false);
    let doc =
        roxmltree::Document::parse(&content).map_err(|_| crate::ProfileError::InvalidMetadata)?;
    let (t, l) = super::split_item(&doc)?;
    Ok(read(t, l))
}

/// The ID of the place a stored post names. Empty when it names none.
pub(super) fn place_id(content: &str) -> crate::Result<String> {
    read_item(content, |t, _| {
        t.child("location").attr("poiClassifyId").to_owned()
    })
}

impl MomentPost {
    /// Read a stored `<SnsDataItem>` (or a bare `<TimelineObject>`).
    pub fn parse(content: &str) -> crate::Result<Self> {
        read_item(content, Self::read)
    }

    fn read(t: Src<'_, '_>, l: Src<'_, '_>) -> Self {
        let c = t.child("ContentObject");
        let media = c
            .child("mediaList")
            .children("media")
            .map(|m| {
                let size = m.child("size");
                let enc = m.child("enc");
                MomentMedia {
                    id: m.str("id").to_owned(),
                    kind: as_i32(m.str("type")),
                    title: m.str("title").to_owned(),
                    description: m.str("description").to_owned(),
                    thumbs: m.children("thumb").map(media_url).collect(),
                    url: m.child("url").present().then(|| media_url(m.child("url"))),
                    width: as_u32(size.attr("width")),
                    height: as_u32(size.attr("height")),
                    total_size: as_i32(size.attr("totalSize")),
                    video_duration: as_f32(m.str("videoDuration")),
                    enc: as_i32(enc.text()),
                    enc_key: as_u64(enc.attr("key")),
                }
            })
            .collect();
        let l_node = t.child("location");
        let location = Some(MomentLocation {
            city: l_node.attr("city").to_owned(),
            poi_name: l_node.attr("poiName").to_owned(),
            poi_address: l_node.attr("poiAddress").to_owned(),
            latitude: as_f32(l_node.attr("latitude")),
            longitude: as_f32(l_node.attr("longitude")),
        })
        .filter(|l| !l.city.is_empty() || !l.poi_name.is_empty());
        let content_type = as_u32(c.either("contentStyle", "type").text());
        let finder = c.child("finderFeed");
        let channels = matches!(
            content_type,
            MOMENT_CONTENT_CHANNELS | MOMENT_CONTENT_CHANNELS_MEGA_VIDEO
        );
        // For type 28 the official client names the author from
        // `<finderFeed>` when the post has one, else from its live stream.
        let author = if finder.present() || content_type != MOMENT_CONTENT_CHANNELS {
            finder.str("nickname")
        } else {
            c.either("finderLiveInvite", "finderLive").str("nickname")
        };
        let source_nickname = Some(t.str("sourceNickName"))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| t.str("publicPhotoAccountNickName"));
        Self {
            id: as_u64(t.str("id")),
            username: t.str("username").to_owned(),
            create_time: as_u32(t.str("createTime")),
            content_desc: t.str("contentDesc").to_owned(),
            content_type,
            content_sub_style: as_u32(c.str("contentSubStyle")),
            title: c.str("title").to_owned(),
            description: c.str("description").to_owned(),
            content_url: c.str("contentUrl").to_owned(),
            source_nickname: source_nickname.to_owned(),
            media,
            location,
            finder_feed: channels.then(|| MomentFinderFeed {
                nickname: author.to_owned(),
                desc: finder.str("desc").to_owned(),
            }),
            extra: MomentLocalExtra::parse(l),
        }
    }
}
