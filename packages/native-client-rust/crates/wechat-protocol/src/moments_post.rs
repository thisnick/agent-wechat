//! Moments publishing (`mmsnspost`, CGI 209): `TimelineObject` XML builders
//! and `micromsg.SnsPostRequest` / `SnsPostResponse` codecs for links,
//! official-account articles, Channels videos/live streams, music, and other
//! official content styles.
use super::object::{Message, SnsObject, MAX_OBJECT_DESC_BYTES};
use crate::{protobuf as p, AccountState};
use anyhow::{bail, ensure, Context, Result};
use std::fmt::Write as _;

/// CGI number of the Moments post request (`mmsnspost`).
pub const POST_CGI: u16 = 209;
/// Path of the Moments post request.
pub const POST_PATH: &str = "/cgi-bin/micromsg-bin/mmsnspost";

/// `contentStyle` for a shared web page or official-account article.
pub const CONTENT_STYLE_LINK: u32 = 3;
/// `contentStyle` for a classic music card (`<musicInfo>`).
pub const CONTENT_STYLE_MUSIC: u32 = 4;
/// `contentStyle` for an external video link.
pub const CONTENT_STYLE_VIDEO_LINK: u32 = 5;
/// `contentStyle` for a WeChat note (`<noteinfo>`).
pub const CONTENT_STYLE_NOTE: u32 = 26;
/// `contentStyle` for a Channels video (`<finderFeed>`).
pub const CONTENT_STYLE_CHANNELS_VIDEO: u32 = 28;
/// `contentStyle` for a Mini Program card (`<weappInfo>`).
pub const CONTENT_STYLE_MINI_PROGRAM: u32 = 30;
/// `contentStyle` for a Channels live stream (`<finderLive>` or `<finderLiveInvite>`).
pub const CONTENT_STYLE_CHANNELS_LIVE: u32 = 34;
/// `contentStyle` for a Channels long video (`<finderMegaVideo>`).
pub const CONTENT_STYLE_CHANNELS_MEGA_VIDEO: u32 = 36;
/// `contentStyle` for a LiteApp card (`<liteApp>`).
pub const CONTENT_STYLE_LITE_APP: u32 = 41;
/// `contentStyle` for a music share card (`<musicShareItem>`).
pub const CONTENT_STYLE_MUSIC_SHARE: u32 = 42;
/// `contentStyle` for a Ting audio item (`<tingListenItem>`).
pub const CONTENT_STYLE_TING_LISTEN: u32 = 47;
/// `contentStyle` for a Ting category or playlist (`<tingCategoryItem>`).
pub const CONTENT_STYLE_TING_CATEGORY: u32 = 48;
/// `contentStyle` for a chatbot history card (`<chatbothistory>`).
pub const CONTENT_STYLE_CHATBOT_HISTORY: u32 = 60;

/// Maximum users or tags in a visibility or mention list.
const MAX_VISIBILITY_ITEMS: usize = 1_000;
const MAX_MEDIA_ITEMS: usize = 16;

/// Who can see a published Moments post.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SnsPostVisibility {
    /// Visible to all friends.
    #[default]
    Public,
    /// Visible only to the author (`Privacy = 1`, `<private>1</private>`).
    Private,
    /// Visible only to the listed users and contact tag IDs.
    Include {
        /// Allowed friend WeChat IDs (`GroupUser`, field 17).
        users: Vec<String>,
        /// Allowed contact tag IDs (`GroupContactTagIdList`, field 39).
        tag_ids: Vec<u32>,
    },
    /// Hidden from the listed users and contact tag IDs.
    Exclude {
        /// Blocked friend WeChat IDs (`BlackList`, field 14).
        users: Vec<String>,
        /// Blocked contact tag IDs (`BlackContactTagIdList`, field 37).
        tag_ids: Vec<u32>,
    },
}

/// Location attached to a Moments post (`<location>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnsPostLocation {
    /// City name.
    pub city: String,
    /// Latitude.
    pub latitude: f64,
    /// Longitude.
    pub longitude: f64,
    /// Place name (`poiName`).
    pub poi_name: String,
    /// Place address (`poiAddress`).
    pub poi_address: String,
    /// POI scale (`poiScale`).
    pub poi_scale: f32,
    /// POI info URL (`poiInfoUrl`).
    pub poi_info_url: String,
    /// POI classify ID (`poiClassifyId`).
    pub poi_classify_id: String,
    /// POI classify type (`poiClassifyType`).
    pub poi_classify_type: i32,
    /// POI clickable status (`poiClickableStatus`).
    pub poi_clickable_status: i32,
    /// Country name (`country`).
    pub country: String,
    /// Short address name (`poiAddressName`).
    pub poi_address_name: String,
}

/// Source app metadata (`<appInfo>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsPostAppInfo {
    /// App ID (`id`).
    pub id: String,
    /// App display name (`appName`).
    pub app_name: String,
    /// App version (`version`).
    pub version: String,
    /// Install URL (`installUrl`).
    pub install_url: String,
    /// Source URL (`fromUrl`).
    pub from_url: String,
    /// Whether an update is forced (`isForceUpdate`).
    pub is_force_update: i32,
    /// Whether the app badge is clickable (`clickable`).
    pub clickable: i32,
}

/// One media entry (`<media>`) inside `<ContentObject><mediaList>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnsPostMediaItem {
    /// Media ID (`id`).
    pub id: String,
    /// Media type (`type`: 2 image/thumb, 3 audio, 6 video).
    pub media_type: i32,
    /// Title (`title`).
    pub title: String,
    /// Description (`description`).
    pub description: String,
    /// Opaque user data (`userData`).
    pub user_data: String,
    /// Subtype (`subType`).
    pub sub_type: i32,
    /// Primary URL (`<url>`).
    pub url: String,
    /// `type` attribute on `<url>`.
    pub url_type: i64,
    /// `md5` attribute on `<url>`.
    pub url_md5: String,
    /// Low-bandwidth URL (`<lowBandUrl>`).
    pub low_band_url: String,
    /// `type` attribute on `<lowBandUrl>`.
    pub low_band_url_type: i64,
    /// Thumbnail URL (`<thumb>`).
    pub thumb_url: String,
    /// `type` attribute on `<thumb>`.
    pub thumb_type: i64,
    /// Width in pixels (`<size width="...">`).
    pub width: f32,
    /// Height in pixels (`<size height="...">`).
    pub height: f32,
    /// Total byte size (`<size totalSize="...">`).
    pub total_size: i32,
    /// Video duration in seconds (`<videoDuration>`).
    pub video_duration: f32,
}

/// Official-account article metadata (`<mmreadershare>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsReaderShare {
    /// Reader item show type (`itemshowtype`).
    pub item_show_type: u32,
    /// Native page flag (`nativepage`).
    pub native_page: i32,
    /// Article digest (`digest`).
    pub digest: String,
    /// Cover image URL (`cover`).
    pub cover: String,
    /// Publish timestamp string (`pubtime`).
    pub pub_time: String,
    /// Video/audio duration in seconds (`duration`).
    pub duration: u32,
    /// Cover width (`width`).
    pub width: u32,
    /// Cover height (`height`).
    pub height: u32,
    /// Video ID (`vid`).
    pub vid: String,
    /// Function flag (`funcflag`).
    pub func_flag: u32,
    /// Cover pic image URL (`cover_pic_image_url`).
    pub cover_pic_image_url: String,
    /// Cover pic local path (`cover_pic_image_local_path`).
    pub cover_pic_image_local_path: String,
    /// Picture count (`piccount`).
    pub pic_count: u32,
    /// Cover pic width (`cover_pic_width`).
    pub cover_pic_width: u32,
    /// Cover pic height (`cover_pic_height`).
    pub cover_pic_height: u32,
    /// Whether this article is pay-to-subscribe (`ispaysubscribe`).
    pub is_pay_subscribe: bool,
}

/// One media entry inside a Channels feed or mega-video (`<media>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderMedia {
    /// Channels media type (`mediaType`, e.g. `"2"` photo, `"4"` video).
    pub media_type: String,
    /// Media URL (`url`).
    pub url: String,
    /// Thumbnail URL (`thumbUrl`).
    pub thumb_url: String,
    /// Width (`width`).
    pub width: String,
    /// Height (`height`).
    pub height: String,
    /// Cover URL (`coverUrl`).
    pub cover_url: String,
    /// Full cover URL (`fullCoverUrl`).
    pub full_cover_url: String,
    /// Video duration in seconds (`videoPlayDuration`).
    pub video_play_duration: String,
}

/// Reference to a Channels object (`<megaVideo>` or `<finder_info>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderObjectRef {
    /// Object ID (`objectId`).
    pub object_id: String,
    /// Object nonce ID (`objectNonceId`).
    pub object_nonce_id: String,
}

/// Shared Channels video/feed (`<finderFeed>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderFeed {
    /// Channels object ID (`objectId`).
    pub object_id: String,
    /// Local ID (`local_id`).
    pub local_id: String,
    /// Timeline thumb name (`timeLine_thumb_name`).
    pub timeline_thumb_name: String,
    /// Channels object nonce ID (`objectNonceId`).
    pub object_nonce_id: String,
    /// Feed type (`feedType`).
    pub feed_type: String,
    /// Channels author nickname (`nickname`).
    pub nickname: String,
    /// Channels author avatar URL (`avatar`).
    pub avatar: String,
    /// Channels post description (`desc`).
    pub desc: String,
    /// Media count (`mediaCount`).
    pub media_count: String,
    /// Live ID (`liveId`).
    pub live_id: String,
    /// Channels username (`username`).
    pub username: String,
    /// Biz username (`bizUsername`).
    pub biz_username: String,
    /// Auth icon type (`authIconType`).
    pub auth_icon_type: i64,
    /// Auth icon URL (`authIconUrl`).
    pub auth_icon_url: String,
    /// Media items (`mediaList`).
    pub media: Vec<SnsFinderMedia>,
    /// Optional mega-video reference (`megaVideo`).
    pub mega_video: Option<SnsFinderObjectRef>,
}

/// Shared Channels long video (`<finderMegaVideo>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderMegaVideo {
    /// Mega-video object ID (`objectId`).
    pub object_id: String,
    /// Mega-video object nonce ID (`objectNonceId`).
    pub object_nonce_id: String,
    /// Author nickname (`nickname`).
    pub nickname: String,
    /// Author avatar URL (`avatar`).
    pub avatar: String,
    /// Video description (`desc`).
    pub desc: String,
    /// Media count (`mediaCount`).
    pub media_count: String,
    /// Author username (`username`).
    pub username: String,
    /// Media items (`mediaList`).
    pub media: Vec<SnsFinderMedia>,
    /// Optional finder feed reference (`finder_info`).
    pub finder_info: Option<SnsFinderObjectRef>,
}

/// Media dimensions for a Channels live cover (`<media>` inside `<finderLive>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderLiveMedia {
    /// Cover URL (`coverUrl`).
    pub cover_url: String,
    /// Width (`width`).
    pub width: u32,
    /// Height (`height`).
    pub height: u32,
}

/// Shared Channels live stream (`<finderLive>` or `<finderLiveInvite>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsFinderLive {
    /// Emit `<finderLiveInvite>` instead of `<finderLive>` when true.
    pub as_invite: bool,
    /// Live ID (`finderLiveID`).
    pub finder_live_id: String,
    /// Channels username (`finderUsername`).
    pub finder_username: String,
    /// Object ID (`finderObjectID`).
    pub finder_object_id: String,
    /// Object nonce ID (`finderNonceID`).
    pub finder_nonce_id: String,
    /// Cover URL (`coverUrl`).
    pub cover_url: String,
    /// Host nickname (`nickname`).
    pub nickname: String,
    /// Host avatar URL (`headUrl`).
    pub head_url: String,
    /// Live description (`desc`).
    pub desc: String,
    /// Live status string (`liveStatus`).
    pub live_status: String,
    /// Extension flag string (`extFlag`).
    pub ext_flag: String,
    /// Live source type string (`liveSourceTypeStr`).
    pub live_source_type_str: String,
    /// E-commerce source (`ecSource`).
    pub ec_source: String,
    /// Auth icon type string (`authIconTypeStr`).
    pub auth_icon_type_str: String,
    /// Auth icon URL (`authIconUrl`).
    pub auth_icon_url: String,
    /// Optional cover media (`media`).
    pub media: Option<SnsFinderLiveMedia>,
    /// Live mic ID (`liveMicId`).
    pub live_mic_id: String,
    /// Live mic SDK user ID (`liveMicSdkUserId`).
    pub live_mic_sdk_user_id: String,
}

/// Classic music card metadata (`<TimelineObject><musicInfo>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsMusicInfo {
    /// Song title (`title`).
    pub title: String,
    /// Singer name (`singer`).
    pub singer: String,
    /// Web page URL (`webUrl`).
    pub web_url: String,
    /// Audio stream URL (`dataUrl`).
    pub data_url: String,
    /// Low-bandwidth audio URL (`lowBandUrl`).
    pub low_band_url: String,
    /// Source app ID (`appId`).
    pub app_id: String,
    /// Cover image URL (`nsCoverImg`).
    pub cover_img: String,
    /// HD cover image URL (`nsCoverImgHD`).
    pub cover_img_hd: String,
}

/// Music share metadata (`<ContentObject><musicShareItem>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsMusicShareItem {
    /// Music video Channels object ID (`mvObjectId`).
    pub mv_object_id: String,
    /// Music video Channels nonce ID (`mvNonceId`).
    pub mv_nonce_id: String,
    /// Cover URL (`mvCoverUrl`).
    pub mv_cover_url: String,
    /// MV maker nickname (`mvMakerFinderNickname`).
    pub mv_maker_finder_nickname: String,
    /// MV maker username (`mvMakerFinderUsername`).
    pub mv_maker_finder_username: String,
    /// Singer name (`mvSingerName`).
    pub mv_singer_name: String,
    /// Album name (`mvAlbumName`).
    pub mv_album_name: String,
    /// Music genre (`mvMusicGenre`).
    pub mv_music_genre: String,
    /// Identification (`mvIdentification`).
    pub mv_identification: String,
    /// Extra info (`mvExtInfo`).
    pub mv_ext_info: String,
    /// Duration in milliseconds or seconds (`musicDuration`).
    pub music_duration: u32,
    /// Operation URL (`mvOperationUrl`).
    pub mv_operation_url: String,
    /// Music ID (`mid`).
    pub mid: String,
    /// App ID for source display (`appIdForSourceDisplay`).
    pub app_id_for_source_display: String,
}

/// Ting audio item (`<ContentObject><tingListenItem>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsTingListenItem {
    /// Item type (`type`).
    pub item_type: u32,
    /// Listen ID (`listenId`).
    pub listen_id: String,
    /// Base64/serialized listen item (`listenItem`).
    pub listen_item: String,
}

/// Ting category/playlist item (`<ContentObject><tingCategoryItem>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsTingCategoryItem {
    /// Category type (`type`).
    pub item_type: u32,
    /// Category ID (`categoryId`).
    pub category_id: String,
    /// Base64/serialized category item (`categoryItem`).
    pub category_item: String,
}

/// WeChat note metadata (`<ContentObject><noteinfo>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsNoteInfo {
    /// Note author (`noteauthor`).
    pub note_author: String,
    /// Note editor (`noteeditor`).
    pub note_editor: String,
    /// Edit timestamp (`edittime`).
    pub edit_time: u64,
    /// Editor username (`editusr`).
    pub edit_usr: String,
    /// Favorite local ID (`favlocalid`).
    pub fav_local_id: i64,
    /// Item count (`<datalist count="...">`).
    pub data_list_count: u64,
    /// Validated `<dataitem>` XML elements placed inside `<datalist>`.
    pub raw_data_items_xml: String,
}

/// Mini Program card metadata (`<TimelineObject><weappInfo>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsWeappInfo {
    /// Mini Program username (`appUserName`, e.g. `gh_...@app`).
    pub app_username: String,
    /// Target page path (`pagePath`).
    pub page_path: String,
    /// Version (`version`).
    pub version: u32,
    /// Debug mode (`debugMode`).
    pub debug_mode: u32,
    /// Share action ID (`shareActionId`).
    pub share_action_id: String,
    /// Message extra data (`messageExtraData`).
    pub message_extra_data: String,
    /// Subtype (`subType`).
    pub sub_type: u32,
    /// Whether this is a Mini Game (`isGame`).
    pub is_game: u32,
    /// Preload resources (`preloadResources`).
    pub preload_resources: String,
}

/// LiteApp card metadata (`<TimelineObject><liteApp>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsLiteAppInfo {
    /// LiteApp ID (`appId`).
    pub app_id: String,
    /// Target path (`path`).
    pub path: String,
    /// Query string (`query`).
    pub query: String,
    /// Source (`source`).
    pub source: String,
    /// Minimum version (`minversion`).
    pub min_version: String,
    /// Whether transparent (`istransparent`).
    pub is_transparent: String,
    /// Whether icon is hidden (`hideicon`).
    pub hide_icon: String,
    /// Thumbnail URL (`thumburl`).
    pub thumb_url: String,
    /// Source ID (`srcid`).
    pub src_id: String,
}

/// Chatbot history card (`<ContentObject><chatbothistory>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsChatbotHistory {
    /// Format (`format`).
    pub format: String,
    /// Version (`version`).
    pub version: String,
    /// File ID (`fileid`).
    pub file_id: String,
    /// AES key (`aeskey`).
    pub aes_key: String,
    /// File type (`filetype`).
    pub file_type: u32,
    /// App type (`apptype`).
    pub app_type: u32,
    /// File MD5 (`md5`).
    pub md5: String,
    /// Summary text (`summary`).
    pub summary: String,
}

/// Content payload for a non-photo/non-video Moments post.
#[derive(Clone, Debug, PartialEq)]
pub enum SnsPostContent {
    /// Shared web link or official-account article (`contentStyle = 3`).
    Link {
        /// Card title.
        title: String,
        /// Card description.
        description: String,
        /// Target HTTP/HTTPS URL.
        url: String,
        /// Optional thumbnail/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional official-account reader metadata (`<mmreadershare>`).
        reader_share: Option<SnsReaderShare>,
        /// Optional source account username (`sourceUserName`).
        source_username: String,
        /// Optional source account display name (`sourceNickName`).
        source_nickname: String,
        /// Optional public brand contact type (`publicBrandContactType`).
        public_brand_contact_type: u32,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// External video link (`contentStyle = 5`).
    VideoLink {
        /// Card title.
        title: String,
        /// Card description.
        description: String,
        /// Target HTTP/HTTPS URL.
        url: String,
        /// Optional thumbnail/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// Shared Channels video (`contentStyle = 28`).
    ChannelsVideo {
        /// Optional outer title.
        title: String,
        /// Optional outer description.
        description: String,
        /// Optional outer URL.
        url: String,
        /// Channels feed metadata (`<finderFeed>`).
        feed: SnsFinderFeed,
    },
    /// Shared Channels long video (`contentStyle = 36`).
    ChannelsMegaVideo {
        /// Optional outer title.
        title: String,
        /// Optional outer description.
        description: String,
        /// Optional outer URL.
        url: String,
        /// Channels mega-video metadata (`<finderMegaVideo>`).
        mega_video: SnsFinderMegaVideo,
    },
    /// Shared Channels live stream (`contentStyle = 34`).
    ChannelsLive {
        /// Optional outer title.
        title: String,
        /// Optional outer description.
        description: String,
        /// Optional outer URL.
        url: String,
        /// Channels live metadata (`<finderLive>` or `<finderLiveInvite>`).
        live: SnsFinderLive,
    },
    /// Classic music card (`contentStyle = 4`).
    Music {
        /// Song title.
        title: String,
        /// Singer/subtitle.
        description: String,
        /// Web URL.
        url: String,
        /// Music metadata (`<musicInfo>`).
        music_info: SnsMusicInfo,
        /// Optional audio/cover media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// Music share card (`contentStyle = 42`).
    MusicShare {
        /// Song title.
        title: String,
        /// Singer/subtitle.
        description: String,
        /// Web URL.
        url: String,
        /// Music share metadata (`<musicShareItem>`).
        share: SnsMusicShareItem,
        /// Optional audio/cover media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// Ting audio card (`contentStyle = 47`).
    TingListen {
        /// Title.
        title: String,
        /// Description.
        description: String,
        /// Optional web URL.
        url: String,
        /// Ting listen metadata (`<tingListenItem>`).
        listen: SnsTingListenItem,
        /// Optional cover/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// Ting category/playlist card (`contentStyle = 48`).
    TingCategory {
        /// Title.
        title: String,
        /// Description.
        description: String,
        /// Optional web URL.
        url: String,
        /// Ting category metadata (`<tingCategoryItem>`).
        category: SnsTingCategoryItem,
        /// Optional cover/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// WeChat note card (`contentStyle = 26`).
    Note {
        /// Title.
        title: String,
        /// Description.
        description: String,
        /// Optional URL.
        url: String,
        /// Note metadata (`<noteinfo>`).
        note: SnsNoteInfo,
    },
    /// Mini Program card (`contentStyle = 30`).
    MiniProgram {
        /// Card title.
        title: String,
        /// Card description.
        description: String,
        /// Fallback web URL.
        url: String,
        /// Mini Program metadata (`<weappInfo>`).
        weapp: SnsWeappInfo,
        /// Optional thumbnail/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// LiteApp card (`contentStyle = 41`).
    LiteApp {
        /// Card title.
        title: String,
        /// Card description.
        description: String,
        /// Fallback web URL.
        url: String,
        /// LiteApp metadata (`<liteApp>`).
        lite_app: SnsLiteAppInfo,
        /// Optional thumbnail/media entries.
        media: Vec<SnsPostMediaItem>,
        /// Optional source app metadata (`<appInfo>`).
        app_info: Option<SnsPostAppInfo>,
    },
    /// Chatbot history card (`contentStyle = 60`).
    ChatbotHistory {
        /// Title.
        title: String,
        /// Description.
        description: String,
        /// History metadata (`<chatbothistory>`).
        history: SnsChatbotHistory,
    },
}

impl SnsPostContent {
    /// Returns the official `contentStyle` integer for this post content.
    pub fn content_style(&self) -> u32 {
        match self {
            Self::Link { .. } => CONTENT_STYLE_LINK,
            Self::Music { .. } => CONTENT_STYLE_MUSIC,
            Self::VideoLink { .. } => CONTENT_STYLE_VIDEO_LINK,
            Self::Note { .. } => CONTENT_STYLE_NOTE,
            Self::ChannelsVideo { .. } => CONTENT_STYLE_CHANNELS_VIDEO,
            Self::MiniProgram { .. } => CONTENT_STYLE_MINI_PROGRAM,
            Self::ChannelsLive { .. } => CONTENT_STYLE_CHANNELS_LIVE,
            Self::ChannelsMegaVideo { .. } => CONTENT_STYLE_CHANNELS_MEGA_VIDEO,
            Self::LiteApp { .. } => CONTENT_STYLE_LITE_APP,
            Self::MusicShare { .. } => CONTENT_STYLE_MUSIC_SHARE,
            Self::TingListen { .. } => CONTENT_STYLE_TING_LISTEN,
            Self::TingCategory { .. } => CONTENT_STYLE_TING_CATEGORY,
            Self::ChatbotHistory { .. } => CONTENT_STYLE_CHATBOT_HISTORY,
        }
    }
}

/// Request parameters for publishing a Moments post (`mmsnspost`, CGI 209).
#[derive(Clone, Debug, PartialEq)]
pub struct SnsPostRequest {
    /// Author's WeChat ID written into `<TimelineObject><username>`.
    pub username: String,
    /// Post caption (`<contentDesc>`).
    pub caption: String,
    /// Post content card.
    pub content: SnsPostContent,
    /// Optional location (`<location>`).
    pub location: Option<SnsPostLocation>,
    /// Post visibility (`<private>`, `Privacy`, `BlackList`, `GroupUser`, tags).
    pub visibility: SnsPostVisibility,
    /// Mentioned friends (`WithUserList`, field 4).
    pub with_users: Vec<String>,
    /// Client deduplication identifier (`ClientId`, field 7).
    pub client_id: String,
    /// Creation timestamp in Unix seconds (`<createTime>`).
    pub create_time: u32,
    /// Optional `<contentSubStyle>` integer (written when non-zero).
    pub content_sub_style: u32,
    /// Optional `<contentDescScene>` integer (0 or 3 in official client).
    pub content_desc_scene: u32,
    /// Optional `ClientCheckData` (field 28).
    pub client_check_data: Vec<u8>,
}

fn check_xml_text(value: &str, field: &str) -> Result<()> {
    ensure!(
        !value
            .bytes()
            .any(|b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))),
        "{field} contains illegal XML control character"
    );
    Ok(())
}

fn check_http_url(value: &str, field: &str) -> Result<()> {
    check_xml_text(value, field)?;
    ensure!(
        value.len() <= 8192 && !value.chars().any(char::is_whitespace),
        "{field} must be a valid HTTP/HTTPS URL"
    );
    let parsed = url::Url::parse(value).with_context(|| format!("{field} is not a valid URL"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some(),
        "{field} must use http or https scheme"
    );
    Ok(())
}

fn check_optional_http_url(value: &str, field: &str) -> Result<()> {
    if !value.is_empty() {
        check_http_url(value, field)?;
    }
    Ok(())
}

fn escape_into(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

fn push_tag_str(out: &mut String, tag: &str, value: &str) -> Result<()> {
    check_xml_text(value, tag)?;
    out.push('<');
    out.push_str(tag);
    out.push('>');
    escape_into(out, value);
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
    Ok(())
}

fn push_tag_str_if(out: &mut String, tag: &str, value: &str) -> Result<()> {
    if !value.is_empty() {
        push_tag_str(out, tag, value)?;
    }
    Ok(())
}

fn push_tag_num<T: std::fmt::Display>(out: &mut String, tag: &str, value: T) {
    let _ = write!(out, "<{tag}>{value}</{tag}>");
}

fn push_attr_str(out: &mut String, name: &str, value: &str) -> Result<()> {
    check_xml_text(value, name)?;
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_into(out, value);
    out.push('"');
    Ok(())
}

fn check_media_urls(media: &[SnsPostMediaItem]) -> Result<()> {
    ensure!(media.len() <= MAX_MEDIA_ITEMS, "Too many media items");
    for item in media {
        check_optional_http_url(&item.url, "media.url")?;
        check_optional_http_url(&item.low_band_url, "media.lowBandUrl")?;
        check_optional_http_url(&item.thumb_url, "media.thumb")?;
    }
    Ok(())
}

fn check_finder_media_urls(media: &[SnsFinderMedia], label: &str) -> Result<()> {
    ensure!(
        media.len() <= MAX_MEDIA_ITEMS,
        "Too many {label} media items"
    );
    for item in media {
        check_optional_http_url(&item.url, "finderMedia.url")?;
        check_optional_http_url(&item.thumb_url, "finderMedia.thumbUrl")?;
        check_optional_http_url(&item.cover_url, "finderMedia.coverUrl")?;
        check_optional_http_url(&item.full_cover_url, "finderMedia.fullCoverUrl")?;
    }
    Ok(())
}

fn validate_channels_content(content: &SnsPostContent) -> Result<()> {
    match content {
        SnsPostContent::ChannelsVideo { url, feed, .. } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&feed.avatar, "finderFeed.avatar")?;
            ensure!(!feed.object_id.is_empty(), "Missing finderFeed.objectId");
            ensure!(
                !feed.object_nonce_id.is_empty(),
                "Missing finderFeed.objectNonceId"
            );
            check_finder_media_urls(&feed.media, "finderFeed")
        }
        SnsPostContent::ChannelsMegaVideo {
            url, mega_video, ..
        } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&mega_video.avatar, "finderMegaVideo.avatar")?;
            ensure!(
                !mega_video.object_id.is_empty(),
                "Missing finderMegaVideo.objectId"
            );
            ensure!(
                !mega_video.object_nonce_id.is_empty(),
                "Missing finderMegaVideo.objectNonceId"
            );
            check_finder_media_urls(&mega_video.media, "finderMegaVideo")
        }
        SnsPostContent::ChannelsLive { url, live, .. } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&live.cover_url, "finderLive.coverUrl")?;
            check_optional_http_url(&live.head_url, "finderLive.headUrl")?;
            if let Some(m) = &live.media {
                check_optional_http_url(&m.cover_url, "finderLive.media.coverUrl")?;
            }
            ensure!(
                !live.finder_live_id.is_empty(),
                "Missing finderLive.finderLiveID"
            );
            ensure!(
                !live.finder_object_id.is_empty(),
                "Missing finderLive.finderObjectID"
            );
            ensure!(
                !live.finder_nonce_id.is_empty(),
                "Missing finderLive.finderNonceID"
            );
            ensure!(
                !live.finder_username.is_empty(),
                "Missing finderLive.finderUsername"
            );
            check_optional_http_url(&live.auth_icon_url, "finderLive.authIconUrl")?;
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_music_content(content: &SnsPostContent) -> Result<()> {
    match content {
        SnsPostContent::Music {
            url,
            music_info,
            media,
            ..
        } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&music_info.web_url, "musicInfo.webUrl")?;
            check_optional_http_url(&music_info.data_url, "musicInfo.dataUrl")?;
            check_optional_http_url(&music_info.low_band_url, "musicInfo.lowBandUrl")?;
            check_optional_http_url(&music_info.cover_img, "musicInfo.nsCoverImg")?;
            check_optional_http_url(&music_info.cover_img_hd, "musicInfo.nsCoverImgHD")?;
            ensure!(
                !music_info.data_url.is_empty()
                    || !music_info.web_url.is_empty()
                    || !url.is_empty(),
                "Music post requires dataUrl, webUrl, or url"
            );
            check_media_urls(media)
        }
        SnsPostContent::MusicShare {
            url, share, media, ..
        } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&share.mv_cover_url, "musicShareItem.mvCoverUrl")?;
            ensure!(
                !share.mv_object_id.is_empty() || !share.mid.is_empty() || !url.is_empty(),
                "MusicShare post requires mvObjectId, mid, or url"
            );
            check_media_urls(media)
        }
        SnsPostContent::TingListen {
            url, listen, media, ..
        } => {
            check_optional_http_url(url, "url")?;
            ensure!(
                !listen.listen_id.is_empty() || !listen.listen_item.is_empty(),
                "TingListen post requires listenId or listenItem"
            );
            check_media_urls(media)
        }
        SnsPostContent::TingCategory {
            url,
            category,
            media,
            ..
        } => {
            check_optional_http_url(url, "url")?;
            ensure!(
                !category.category_id.is_empty() || !category.category_item.is_empty(),
                "TingCategory post requires categoryId or categoryItem"
            );
            check_media_urls(media)
        }
        _ => Ok(()),
    }
}

fn validate_content(content: &SnsPostContent) -> Result<()> {
    match content {
        SnsPostContent::Link {
            url,
            media,
            reader_share,
            ..
        } => {
            check_http_url(url, "url")?;
            check_media_urls(media)?;
            if let Some(r) = reader_share {
                check_optional_http_url(&r.cover, "mmreadershare.cover")?;
                check_optional_http_url(
                    &r.cover_pic_image_url,
                    "mmreadershare.cover_pic_image_url",
                )?;
            }
        }
        SnsPostContent::VideoLink { url, media, .. } => {
            check_http_url(url, "url")?;
            check_media_urls(media)?;
        }
        SnsPostContent::ChannelsVideo { .. }
        | SnsPostContent::ChannelsMegaVideo { .. }
        | SnsPostContent::ChannelsLive { .. } => validate_channels_content(content)?,
        SnsPostContent::Music { .. }
        | SnsPostContent::MusicShare { .. }
        | SnsPostContent::TingListen { .. }
        | SnsPostContent::TingCategory { .. } => validate_music_content(content)?,
        SnsPostContent::Note { url, note, .. } => {
            check_optional_http_url(url, "url")?;
            if !note.raw_data_items_xml.is_empty() {
                let wrapped = format!("<datalist>{}</datalist>", note.raw_data_items_xml);
                let doc = roxmltree::Document::parse(&wrapped)
                    .context("noteinfo.raw_data_items_xml must be valid XML <dataitem> elements")?;
                for child in doc.root_element().children().filter(|n| n.is_element()) {
                    ensure!(
                        child.tag_name().name() == "dataitem",
                        "noteinfo.raw_data_items_xml may only contain <dataitem> elements"
                    );
                }
            }
        }
        SnsPostContent::MiniProgram {
            url, weapp, media, ..
        } => {
            check_optional_http_url(url, "url")?;
            ensure!(
                !weapp.app_username.is_empty(),
                "MiniProgram post requires weappInfo.appUserName"
            );
            check_media_urls(media)?;
        }
        SnsPostContent::LiteApp {
            url,
            lite_app,
            media,
            ..
        } => {
            check_optional_http_url(url, "url")?;
            check_optional_http_url(&lite_app.thumb_url, "liteApp.thumburl")?;
            ensure!(
                !lite_app.app_id.is_empty(),
                "LiteApp post requires liteApp.appId"
            );
            check_media_urls(media)?;
        }
        SnsPostContent::ChatbotHistory { history, .. } => {
            ensure!(
                !history.file_id.is_empty(),
                "ChatbotHistory post requires chatbothistory.fileid"
            );
        }
    }
    Ok(())
}

fn validate_post(request: &SnsPostRequest) -> Result<()> {
    ensure!(!request.client_id.trim().is_empty(), "Missing client_id");
    ensure!(request.client_id.len() <= 256, "client_id too long");
    check_xml_text(&request.username, "username")?;
    check_xml_text(&request.caption, "caption")?;
    if let Some(loc) = &request.location {
        ensure!(
            loc.latitude.is_finite() && loc.longitude.is_finite() && loc.poi_scale.is_finite(),
            "Location coordinates must be finite"
        );
    }
    ensure!(
        request.with_users.len() <= MAX_VISIBILITY_ITEMS,
        "Too many mentioned users"
    );
    if matches!(request.visibility, SnsPostVisibility::Private) {
        ensure!(
            request.with_users.is_empty(),
            "Cannot mention friends on a private Moments post"
        );
    }
    match &request.visibility {
        SnsPostVisibility::Public | SnsPostVisibility::Private => {}
        SnsPostVisibility::Include { users, tag_ids }
        | SnsPostVisibility::Exclude { users, tag_ids } => {
            ensure!(
                users.len() <= MAX_VISIBILITY_ITEMS && tag_ids.len() <= MAX_VISIBILITY_ITEMS,
                "Too many visibility entries"
            );
            ensure!(
                !users.is_empty() || !tag_ids.is_empty(),
                "Visibility list must include at least one user or tag"
            );
        }
    }
    validate_content(&request.content)
}

#[path = "moments_post_xml.rs"]
mod xml;
pub use xml::build_timeline_xml;

fn encode_sk_string(value: &str) -> Result<Vec<u8>> {
    p::message(&[p::bytes(1, value.as_bytes())])
}

/// Encode a `micromsg.SnsPostRequest` (CGI 209) protobuf payload.
pub fn post_request(state: &AccountState, request: &SnsPostRequest) -> Result<Vec<u8>> {
    let xml = build_timeline_xml(request)?;
    let base = crate::wire::base_request(&state.device, state.uin, 0)?;

    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, &p::buffer(xml.as_bytes())),
        p::uint(3, request.with_users.len() as u64),
    ];
    for user in &request.with_users {
        parts.push(p::bytes(4, &encode_sk_string(user)?));
    }

    let privacy = u64::from(matches!(request.visibility, SnsPostVisibility::Private));
    parts.push(p::uint(5, privacy));
    parts.push(p::uint(6, 0)); // SyncFlag
    parts.push(p::bytes(7, request.client_id.as_bytes()));
    parts.push(p::uint(11, 0)); // ObjectSource

    match &request.visibility {
        SnsPostVisibility::Public | SnsPostVisibility::Private => {}
        SnsPostVisibility::Exclude { users, tag_ids } => {
            if !users.is_empty() {
                parts.push(p::uint(13, users.len() as u64));
                for user in users {
                    parts.push(p::bytes(14, &encode_sk_string(user)?));
                }
            }
            if !tag_ids.is_empty() {
                parts.push(p::uint(36, tag_ids.len() as u64));
                for tag_id in tag_ids {
                    parts.push(p::uint(37, u64::from(*tag_id)));
                }
            }
        }
        SnsPostVisibility::Include { users, tag_ids } => {
            if !users.is_empty() {
                parts.push(p::uint(16, users.len() as u64));
                for user in users {
                    parts.push(p::bytes(17, &encode_sk_string(user)?));
                }
            }
            if !tag_ids.is_empty() {
                parts.push(p::uint(38, tag_ids.len() as u64));
                for tag_id in tag_ids {
                    parts.push(p::uint(39, u64::from(*tag_id)));
                }
            }
        }
    }

    if !request.client_check_data.is_empty() {
        parts.push(p::bytes(28, &p::buffer(&request.client_check_data)));
    }

    p::message(&parts)
}

/// Decode a `micromsg.SnsPostResponse` protobuf payload.
pub fn decode_post_response(raw: &[u8]) -> Result<SnsObject> {
    let m = Message::decode(raw, "SnsPostResponse").context("moments_reply_invalid")?;
    let Some(base) = m.child(1, "BaseResponse")? else {
        bail!("moments_reply_invalid: SnsPostResponse field 1 missing BaseResponse");
    };
    crate::ServiceRejected::check(crate::Service::Moments, base.i32(1))?;

    let post = || -> Result<SnsObject> {
        let Some(object) = m.bytes(2).filter(|bytes| !bytes.is_empty()) else {
            bail!("SnsPostResponse field 2: missing SnsObject");
        };
        let path = format!("{}.Object", m.path());
        let decoded = SnsObject::decode_at(object, path)?;
        ensure!(decoded.id != 0, "SnsPostResponse returned zero object ID");
        Ok(decoded)
    };
    post().context("moments_reply_invalid")
}
