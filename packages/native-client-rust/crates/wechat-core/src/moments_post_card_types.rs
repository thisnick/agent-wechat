//! The parts of a shared post's content: a cover image, a photo-set article's
//! photos, a Channels post's media and a note's items.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// A shared post's cover image: an upload, or an image address the daemon
/// downloads. Give exactly one. It is uploaded to WeChat as a photo, as the
/// official client uploads the cover it downloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentCover {
    /// ID of an image (JPEG, PNG or BMP) uploaded with `POST /uploads`.
    #[ts(optional)]
    #[serde(default)]
    pub source: Option<String>,
    /// An `https://` image address (JPEG, PNG or BMP) on a public host, of at
    /// most 20 MiB. An `http://` address is fetched as `https://`.
    #[ts(optional)]
    #[serde(default)]
    pub url: Option<String>,
}

/// A photo-set article's photos: their number and the set's cover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentPhotoSet {
    /// How many photos the article has; at least 1.
    pub count: u32,
    /// The photo set's cover.
    pub cover: MomentCover,
}

/// One video or photo of a shared Channels post, as the Channels player
/// describes it. Addresses are kept as given.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentChannelsMedia {
    /// Channels media type (`mediaType`), such as 4 for a video.
    #[ts(optional)]
    #[serde(default)]
    pub media_type: Option<u32>,
    /// Media address.
    #[ts(optional)]
    #[serde(default)]
    pub url: Option<String>,
    /// Thumbnail address.
    #[ts(optional)]
    #[serde(default)]
    pub thumb_url: Option<String>,
    /// Width in pixels.
    #[ts(optional)]
    #[serde(default)]
    pub width: Option<u32>,
    /// Height in pixels.
    #[ts(optional)]
    #[serde(default)]
    pub height: Option<u32>,
    /// Cover address.
    #[ts(optional)]
    #[serde(default)]
    pub cover_url: Option<String>,
    /// Full-size cover address.
    #[ts(optional)]
    #[serde(default)]
    pub full_cover_url: Option<String>,
    /// Play length in seconds (`videoPlayDuration`).
    #[ts(optional)]
    #[serde(default)]
    pub duration: Option<u32>,
}

/// One item of a shared Favorites note (`<dataitem>`), with its Favorites
/// CDN addresses kept as given.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentNoteItem {
    /// Favorites item type (`datatype`), such as 1 for text and 2 for an image.
    pub data_type: i32,
    /// Item ID (`dataid`).
    #[ts(optional)]
    #[serde(default)]
    pub data_id: Option<String>,
    /// Source item ID (`datasourceid`).
    #[ts(optional)]
    #[serde(default)]
    pub data_source_id: Option<String>,
    /// The note's HTML element ID (`htmlid`).
    #[ts(optional)]
    #[serde(default)]
    pub html_id: Option<String>,
    /// The item's values by Favorites field name, such as `datadesc`,
    /// `datafmt`, `cdndataurl`, `cdndatakey`, `cdnthumburl`, `cdnthumbkey`,
    /// `fullmd5` and `datasize`. Only the official note serializer's plain
    /// fields are accepted; nested records are not.
    #[ts(optional, as = "Option<BTreeMap<String, String>>")]
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}
