//! The Moments payloads a post or a deletion takes and returns. The job a
//! post runs as is `wechat_store::MomentPostJob`.
use crate::moments_post_card_types::{
    MomentChannelsMedia, MomentCover, MomentNoteItem, MomentPhotoSet,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A post to publish to Moments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename_all = "camelCase")]
pub struct MomentPostRequest {
    /// What the post holds.
    pub content: MomentContent,
    /// Who may see it; everyone when absent, as the official composer starts.
    #[ts(optional)]
    #[serde(default)]
    pub visibility: Option<MomentVisibility>,
    /// WeChat IDs of up to 10 people to mention. Not allowed with `only_me`.
    #[ts(optional, as = "Option<Vec<String>>")]
    #[serde(default)]
    pub mentions: Vec<String>,
}

/// What a post holds. More kinds may be added; a client must accept them in
/// replies it reads back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum MomentContent {
    /// Text only.
    Text {
        /// The post text; not empty.
        text: String,
    },
    /// One to nine photos (JPEG, PNG or BMP) and optional text.
    Images {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// IDs of the photos uploaded with `POST /uploads`, in post order.
        sources: Vec<String>,
    },
    /// One video of more than 1 and at most 30 seconds (MP4, MOV or 3GP) and
    /// optional text.
    Video {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// ID of the video uploaded with `POST /uploads`.
        source: String,
    },
    /// A web page, shared as the official client shares one from its web
    /// view: a card with the page's title and an optional cover.
    #[serde(rename_all = "camelCase")]
    Link {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The card's title; not empty.
        title: String,
        /// The page's `https://` or `http://` address.
        url: String,
        /// The card's cover; none shows the card without an image.
        #[ts(optional)]
        #[serde(default)]
        cover: Option<MomentCover>,
        /// The WeChat app ID of the app sharing the page, shown as the card's
        /// source; usually absent.
        #[ts(optional)]
        #[serde(default)]
        app_id: Option<String>,
    },
    /// An Official Account article, shared as the official client shares one
    /// from its article view. With `photoSet` it is a photo-set article.
    #[serde(rename_all = "camelCase")]
    Article {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The article's title; not empty.
        title: String,
        /// The article's `https://` or `http://` address.
        url: String,
        /// The Official Account's WeChat ID (`gh_…`), written as the post's
        /// source. The official client leaves it empty when the article view
        /// gives none.
        #[ts(optional)]
        #[serde(default)]
        account: Option<String>,
        /// The Official Account's name.
        #[ts(optional)]
        #[serde(default)]
        account_name: Option<String>,
        /// The account's brand type (`publicBrandContactType`) as the article
        /// view reports it; 6 is a public photo account.
        #[ts(optional)]
        #[serde(default)]
        brand_type: Option<u32>,
        /// The article's cover.
        #[ts(optional)]
        #[serde(default)]
        cover: Option<MomentCover>,
        /// For a photo-set article, its photo count and photo-set cover. Give
        /// `cover` too: clients show the photo set only when the post has
        /// both images, and a plain article card otherwise.
        #[ts(optional)]
        #[serde(default)]
        photo_set: Option<MomentPhotoSet>,
        /// The WeChat app ID of the app sharing the article; usually absent.
        #[ts(optional)]
        #[serde(default)]
        app_id: Option<String>,
    },
    /// A Channels post, shared as the official Channels player shares one.
    /// Its addresses are kept as given; nothing is uploaded.
    #[serde(rename_all = "camelCase")]
    ChannelsVideo {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The Channels post's object ID.
        object_id: String,
        /// The Channels post's object nonce ID.
        object_nonce_id: String,
        /// Channels feed type.
        #[ts(optional)]
        #[serde(default)]
        feed_type: Option<u32>,
        /// The author's Channels name.
        #[ts(optional)]
        #[serde(default)]
        nickname: Option<String>,
        /// The author's avatar address.
        #[ts(optional)]
        #[serde(default)]
        avatar: Option<String>,
        /// The Channels post's description.
        #[ts(optional)]
        #[serde(default)]
        description: Option<String>,
        /// How many photos or videos the Channels post has.
        #[ts(optional)]
        #[serde(default)]
        media_count: Option<u32>,
        /// The author's live stream ID, when live.
        #[ts(optional)]
        #[serde(default)]
        live_id: Option<String>,
        /// The author's Channels ID (`…@finder`).
        #[ts(optional)]
        #[serde(default)]
        username: Option<String>,
        /// The author's linked Official Account.
        #[ts(optional)]
        #[serde(default)]
        biz_username: Option<String>,
        /// The author's verification icon type.
        #[ts(optional)]
        #[serde(default)]
        auth_icon_type: Option<i64>,
        /// The author's verification icon address.
        #[ts(optional)]
        #[serde(default)]
        auth_icon_url: Option<String>,
        /// The Channels post's videos or photos.
        #[ts(optional, as = "Option<Vec<MomentChannelsMedia>>")]
        #[serde(default)]
        media: Vec<MomentChannelsMedia>,
    },
    /// A Channels live stream, shared as the official Channels player shares
    /// one. Its addresses are kept as given; nothing is uploaded.
    #[serde(rename_all = "camelCase")]
    ChannelsLive {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The live stream's ID (`finderLiveID`).
        live_id: String,
        /// The host's Channels ID (`finderUsername`).
        username: String,
        /// The live stream's object ID (`finderObjectID`).
        object_id: String,
        /// The live stream's nonce ID (`finderNonceID`).
        nonce_id: String,
        /// The live stream's cover address.
        #[ts(optional)]
        #[serde(default)]
        cover_url: Option<String>,
        /// The host's Channels name.
        #[ts(optional)]
        #[serde(default)]
        nickname: Option<String>,
        /// The host's avatar address.
        #[ts(optional)]
        #[serde(default)]
        head_url: Option<String>,
        /// The live stream's title.
        #[ts(optional)]
        #[serde(default)]
        description: Option<String>,
        /// The live status as the player reports it.
        #[ts(optional)]
        #[serde(default)]
        live_status: Option<u32>,
        /// The host's verification icon address.
        #[ts(optional)]
        #[serde(default)]
        auth_icon_url: Option<String>,
        /// The cover's width in pixels.
        #[ts(optional)]
        #[serde(default)]
        width: Option<i32>,
        /// The cover's height in pixels.
        #[ts(optional)]
        #[serde(default)]
        height: Option<i32>,
    },
    /// A LiteApp page, shared as the official client shares one from its web
    /// view.
    #[serde(rename_all = "camelCase")]
    LiteApp {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The card's title; not empty.
        title: String,
        /// The page's `https://` or `http://` web address.
        #[ts(optional)]
        #[serde(default)]
        url: Option<String>,
        /// The LiteApp's ID.
        lite_app_id: String,
        /// The page path inside the LiteApp.
        #[ts(optional)]
        #[serde(default)]
        path: Option<String>,
        /// The page's query string.
        #[ts(optional)]
        #[serde(default)]
        query: Option<String>,
        /// The LiteApp source value (`<liteApp><source>`). Named apart from
        /// the video kind's `source` upload ID.
        #[ts(optional)]
        #[serde(default)]
        lite_app_source: Option<String>,
        /// The lowest LiteApp version that opens the page.
        #[ts(optional)]
        #[serde(default)]
        min_version: Option<String>,
        /// The WeChat app ID shown as the card's source.
        #[ts(optional)]
        #[serde(default)]
        app_id: Option<String>,
        /// The card's cover.
        #[ts(optional)]
        #[serde(default)]
        cover: Option<MomentCover>,
    },
    /// A note from Favorites, shared as the official Favorites viewer shares
    /// one. Its items keep their Favorites addresses; only the cover is
    /// uploaded.
    #[serde(rename_all = "camelCase")]
    Note {
        /// The post text; may be empty.
        #[ts(optional, as = "Option<String>")]
        #[serde(default)]
        text: String,
        /// The note's title; not empty.
        title: String,
        /// The note's Favorites ID (`favlocalid`).
        #[ts(type = "number")]
        favorite_id: u64,
        /// The note's items, at most 200.
        items: Vec<MomentNoteItem>,
        /// The note's author.
        #[ts(optional)]
        #[serde(default)]
        author: Option<String>,
        /// Who last edited the note.
        #[ts(optional)]
        #[serde(default)]
        editor: Option<String>,
        /// When the note was last edited, in Unix seconds.
        #[ts(optional)]
        #[serde(default)]
        edit_time: Option<i64>,
        /// The WeChat ID that last edited the note.
        #[ts(optional)]
        #[serde(default)]
        edit_user: Option<String>,
        /// The card's cover.
        #[ts(optional)]
        #[serde(default)]
        cover: Option<MomentCover>,
    },
}

impl MomentContent {
    /// The post text.
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text }
            | Self::Images { text, .. }
            | Self::Video { text, .. }
            | Self::Link { text, .. }
            | Self::Article { text, .. }
            | Self::ChannelsVideo { text, .. }
            | Self::ChannelsLive { text, .. }
            | Self::LiteApp { text, .. }
            | Self::Note { text, .. } => text,
        }
    }

    /// A shared post's covers, in post order: the cover, then a photo-set
    /// article's photo-set cover.
    pub fn covers(&self) -> Vec<&MomentCover> {
        match self {
            Self::Link { cover, .. } | Self::LiteApp { cover, .. } | Self::Note { cover, .. } => {
                cover.iter().collect()
            }
            Self::Article {
                cover, photo_set, ..
            } => cover
                .iter()
                .chain(photo_set.iter().map(|set| &set.cover))
                .collect(),
            _ => vec![],
        }
    }

    /// The uploads holding the post's photos, video or covers, in post order.
    pub fn sources(&self) -> Vec<String> {
        match self {
            Self::Text { .. } => vec![],
            Self::Images { sources, .. } => sources.clone(),
            Self::Video { source, .. } => vec![source.clone()],
            _ => self
                .covers()
                .into_iter()
                .filter_map(|cover| cover.source.clone())
                .collect(),
        }
    }
}

/// Who may see a post: the official composer's four choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum MomentVisibility {
    /// Everyone who may see this account's Moments.
    Everyone,
    /// Only this account.
    OnlyMe,
    /// Only these people and the contacts with these labels.
    #[serde(rename_all = "camelCase")]
    VisibleTo {
        /// WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
    /// Everyone but these people and the contacts with these labels.
    #[serde(rename_all = "camelCase")]
    HiddenFrom {
        /// WeChat IDs.
        #[serde(default)]
        users: Vec<String>,
        /// Contact label IDs, from `GET /contact-labels`.
        #[serde(default)]
        label_ids: Vec<u32>,
    },
}

/// The outcome of deleting this account's own post.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentDeletion {
    /// The deleted post's ID.
    pub id: String,
    /// Why the profile could not be updated after WeChat deleted the post;
    /// null when it was. The next album read updates it.
    pub profile_error: Option<String>,
}
