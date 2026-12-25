//! Favorites as the API shows them: summaries and details read from the
//! official `favorite.db`, with fields parsed from each item's `<favitem>` XML.
//! Raw XML is never returned, and attachments are described, not offered for
//! download (stage 1 downloads nothing).
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// `MM_FAV_ITEM_TYPE`: the item type numbers the official client stores in
/// `fav_db_item.type` and `<favitem type>`.
pub(super) mod item_type {
    pub(crate) const TEXT: i32 = 1;
    pub(crate) const IMAGE: i32 = 2;
    pub(crate) const VOICE: i32 = 3;
    pub(crate) const VIDEO: i32 = 4;
    pub(crate) const LINK: i32 = 5;
    pub(crate) const LOCATION: i32 = 6;
    pub(crate) const MUSIC: i32 = 7;
    pub(crate) const FILE: i32 = 8;
    pub(crate) const CHAT_HISTORY: i32 = 14;
    pub(crate) const SIGHT: i32 = 16;
    pub(crate) const NOTE: i32 = 18;
    pub(crate) const MINI_PROGRAM: i32 = 19;
    pub(crate) const CHANNELS: i32 = 20;
}

/// `MM_FAV_DATA_TYPE`: the `datatype` numbers of a `<dataitem>`, which differ
/// from the item type numbers.
pub(crate) mod data_type {
    pub(crate) const TEXT: i32 = 1;
    pub(crate) const IMAGE: i32 = 2;
    pub(crate) const VOICE: i32 = 3;
    pub(crate) const VIDEO: i32 = 4;
    pub(crate) const LINK: i32 = 5;
    pub(crate) const LOCATION: i32 = 6;
    pub(crate) const MUSIC: i32 = 7;
    pub(crate) const FILE: i32 = 8;
    pub(crate) const SIGHT: i32 = 15;
    pub(crate) const CHAT_HISTORY: i32 = 17;
    pub(crate) const MINI_PROGRAM: i32 = 19;
    pub(crate) const NOTE_VOICE: i32 = 20;
    pub(crate) const NOTE: i32 = 21;
    pub(crate) const CHANNELS: i32 = 22;
}

/// What a favorite is.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteType {
    /// A text message.
    Text,
    /// A picture.
    Image,
    /// A voice message.
    Voice,
    /// A video.
    Video,
    /// A web page or article link.
    Link,
    /// A location.
    Location,
    /// A music card.
    Music,
    /// A file.
    File,
    /// Several chat messages saved together.
    ChatHistory,
    /// A short video.
    Sight,
    /// A note written in Favorites.
    Note,
    /// A Mini Program card.
    MiniProgram,
    /// A Channels post.
    Channels,
    /// A type this build does not name; `typeCode` gives its number.
    Other,
}

impl FavoriteType {
    const CODES: [(Self, i32); 13] = [
        (Self::Text, item_type::TEXT),
        (Self::Image, item_type::IMAGE),
        (Self::Voice, item_type::VOICE),
        (Self::Video, item_type::VIDEO),
        (Self::Link, item_type::LINK),
        (Self::Location, item_type::LOCATION),
        (Self::Music, item_type::MUSIC),
        (Self::File, item_type::FILE),
        (Self::ChatHistory, item_type::CHAT_HISTORY),
        (Self::Sight, item_type::SIGHT),
        (Self::Note, item_type::NOTE),
        (Self::MiniProgram, item_type::MINI_PROGRAM),
        (Self::Channels, item_type::CHANNELS),
    ];
    /// The type a stored item type number means.
    pub fn from_code(code: i32) -> Self {
        Self::CODES
            .iter()
            .find(|(_, number)| *number == code)
            .map_or(Self::Other, |(kind, _)| *kind)
    }
    /// The stored number of a named type; None for [`Self::Other`].
    pub fn code(self) -> Option<i32> {
        Self::CODES
            .iter()
            .find(|(kind, _)| *kind == self)
            .map(|(_, number)| *number)
    }
}

/// What one attachment or entry inside a favorite is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteDataType {
    /// Text.
    Text,
    /// A picture.
    Image,
    /// A voice message.
    Voice,
    /// A video.
    Video,
    /// A web page or article link.
    Link,
    /// A location.
    Location,
    /// A music card.
    Music,
    /// A file.
    File,
    /// A short video.
    Sight,
    /// Chat messages saved together, inside another favorite.
    ChatHistory,
    /// A Mini Program card.
    MiniProgram,
    /// A note.
    Note,
    /// A Channels post.
    Channels,
    /// A type this build does not name; `typeCode` gives its number.
    Other,
}

impl FavoriteDataType {
    fn from_code(code: i32) -> Self {
        [
            (Self::Text, data_type::TEXT),
            (Self::Image, data_type::IMAGE),
            (Self::Voice, data_type::VOICE),
            (Self::Video, data_type::VIDEO),
            (Self::Link, data_type::LINK),
            (Self::Location, data_type::LOCATION),
            (Self::Music, data_type::MUSIC),
            (Self::File, data_type::FILE),
            (Self::Sight, data_type::SIGHT),
            (Self::ChatHistory, data_type::CHAT_HISTORY),
            (Self::MiniProgram, data_type::MINI_PROGRAM),
            (Self::Note, data_type::NOTE),
            (Self::Channels, data_type::CHANNELS),
        ]
        .into_iter()
        .find(|(_, number)| *number == code)
        .map_or(Self::Other, |(kind, _)| kind)
    }
}

/// Whether a favorite's details have been read from WeChat yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteStatus {
    /// Known from sync; only its type and times are available until its details
    /// are read.
    Pending,
    /// Details are stored.
    Complete,
}

/// A tag on a favorite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTagRef {
    /// Tag ID.
    pub id: u32,
    /// Tag name. Null when the tag itself has not been synced yet.
    pub name: Option<String>,
}

/// Where a favorite was saved from, with account IDs as stored.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteSource {
    /// ID of the account whose message or post was saved. Null when unknown.
    pub from: Option<String>,
    /// ID of the group it was saved from. Null when it was not saved from a group.
    pub chat: Option<String>,
    /// WeChat's own identifier for the saved message or source. Null when none.
    pub source_id: Option<String>,
}

/// One favorite in a list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteSummary {
    /// Favorite ID. Pass it to `GET /favorites/{id}`.
    pub id: u32,
    /// What the favorite is.
    #[serde(rename = "type")]
    pub favorite_type: FavoriteType,
    /// WeChat's number for the type, also for types this build does not name.
    pub type_code: i32,
    /// Title; a link's page title when the favorite has none of its own.
    /// Null when there is none or the favorite is pending.
    pub title: Option<String>,
    /// Description or text; a link's page description when the favorite has
    /// none of its own. Null when there is none or the favorite is pending.
    pub description: Option<String>,
    /// Whether the favorite has a star. Null when that isn't known: the
    /// favorite is still pending, or the official Linux client saved it, which
    /// leaves the star out. Null doesn't mean it has no star.
    pub starred: Option<bool>,
    /// The favorite's tags, in the order WeChat lists them.
    pub tags: Vec<FavoriteTagRef>,
    /// Where the favorite was saved from.
    pub source: FavoriteSource,
    /// When the saved message or item was created, in Unix seconds. Null when unknown.
    pub created_at: Option<u32>,
    /// When the favorite last changed, in Unix seconds.
    pub updated_at: u32,
    /// Whether the favorite's details are stored yet.
    pub status: FavoriteStatus,
}

/// Favorites storage usage, as WeChat last reported it to this daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteUsage {
    /// Bytes in use.
    #[ts(type = "number")]
    pub used_bytes: u64,
    /// Bytes available in total.
    #[ts(type = "number")]
    pub total_bytes: u64,
}

/// One page of favorites, newest change first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteList {
    /// Favorites on this page.
    pub items: Vec<FavoriteSummary>,
    /// Cursor of the next page. Null on the last page.
    pub next_cursor: Option<String>,
    /// Storage usage, once WeChat has reported it since the daemon started. Null before that.
    pub usage: Option<FavoriteUsage>,
    /// Set on `search` responses: `true` when the scan exhausted stored favorites or
    /// filled the page with an exact `nextCursor`, `false` when it hit the per-page
    /// row scan budget so `nextCursor` continues scanning older rows. Omitted on
    /// unfiltered listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scan_complete: Option<bool>,
    /// Set on `search` responses: count of stored favorites whose details are still
    /// pending from WeChat (`sync_status` 1 has no body yet; `sync_status` 2 awaits
    /// refreshed details while its previously stored body remains searchable). Omitted
    /// on unfiltered listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub pending_details_count: Option<u64>,
    /// Set on `search` responses: whether Favorites has completed at least one sync
    /// pass (`fav_sync_key` exists in `favorite.db`). Omitted on unfiltered listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub synced: Option<bool>,
}

/// A link saved as a favorite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteLink {
    /// The page address. Null when the favorite carries none.
    pub url: Option<String>,
    /// The page title. Null when there is none.
    pub title: Option<String>,
    /// The page description. Null when there is none.
    pub description: Option<String>,
}

/// A location saved as a favorite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteLocation {
    /// Address text. Null when there is none.
    pub label: Option<String>,
    /// Place name. Null when there is none.
    pub poi_name: Option<String>,
    /// WGS-84 latitude in degrees. Null when the saved position is missing or incomplete.
    pub latitude: Option<f64>,
    /// WGS-84 longitude in degrees. Null when the saved position is missing or incomplete.
    pub longitude: Option<f64>,
    /// Latitude exactly as saved: GCJ-02 in mainland China, WGS-84 elsewhere. Null when missing.
    pub wechat_latitude: Option<f64>,
    /// Longitude exactly as saved, in the same system as `wechatLatitude`. Null when missing.
    pub wechat_longitude: Option<f64>,
}

/// One attachment or entry inside a favorite. Use the item's media routes to
/// list and download its copies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteDataItem {
    /// WeChat's identifier for this entry (`dataid`). Pass it in an `existing`
    /// block when editing a note to keep the attachment, or to the item's media
    /// routes to list and download its copies. Null when the entry has none.
    pub data_id: Option<String>,
    /// HTML placeholder identifier (`htmlid`), such as `WeNoteHtmlFile` for a
    /// note body or `WeNote_1` for an inline attachment in a note. Null when
    /// the entry has none.
    pub html_id: Option<String>,
    /// What the entry is.
    #[serde(rename = "type")]
    pub data_type: FavoriteDataType,
    /// WeChat's number for the entry type. Null when the entry has none.
    pub type_code: Option<i32>,
    /// Title, such as a file name. Null when there is none.
    pub title: Option<String>,
    /// Description or text. Null when there is none.
    pub description: Option<String>,
    /// File format, such as `pdf`. Null when there is none.
    pub format: Option<String>,
    /// Size in bytes. Null when unknown.
    #[ts(type = "number | null")]
    pub size: Option<u64>,
}

/// One message of a saved chat history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteChatMessage {
    /// What the message is.
    #[serde(rename = "type")]
    pub data_type: FavoriteDataType,
    /// The sender's display name as saved. Null when there is none.
    pub sender_name: Option<String>,
    /// The time text shown with the message, as saved. Null when there is none.
    pub time: Option<String>,
    /// When the message was sent, in Unix seconds. Null when unknown.
    pub sent_at: Option<u32>,
    /// The message text or description. Null when there is none.
    pub description: Option<String>,
}

/// Whether a Channels favorite points to a Channels video/post or a live stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteChannelsKind {
    /// A Channels post or video (`<finderFeed>` / `<finderMegaVideo>`).
    Video,
    /// A Channels live stream (`<finderLive>` / `<finderLiveInvite>`).
    Live,
}

/// Channels metadata for a saved Channels favorite (`type: "channels"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteChannels {
    /// Whether this favorite is a Channels video/post or a live stream.
    pub kind: FavoriteChannelsKind,
    /// Channels object ID as a decimal string, when present.
    pub object_id: Option<String>,
    /// Channels creator display name, when present.
    pub author: Option<String>,
    /// Channels caption or description, when present.
    pub description: Option<String>,
    /// Video duration in seconds, when known and positive.
    pub duration_seconds: Option<u32>,
    /// Cover or video width in pixels, when known and positive.
    pub width: Option<u32>,
    /// Cover or video height in pixels, when known and positive.
    pub height: Option<u32>,
    /// Live stream status (`live`, `ended`, or `unknown`) for live favorites; null otherwise.
    pub live_status: Option<crate::message_summary::ChannelsLiveStatus>,
    /// True when a cover image is available from `/favorites/{id}/channels/content?variant=thumb`.
    pub has_cover: bool,
    /// True when the video can be streamed from `/favorites/{id}/channels/content`.
    pub playable: bool,
}

/// One favorite with the fields of its type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    /// The fields every favorite has.
    #[serde(flatten)]
    #[ts(flatten)]
    pub summary: FavoriteSummary,
    /// The link, for a link favorite. Null otherwise.
    pub link: Option<FavoriteLink>,
    /// The location, for a location favorite. Null otherwise.
    pub location: Option<FavoriteLocation>,
    /// Attachments and entries, in saved order. Empty when there are none.
    pub data_items: Vec<FavoriteDataItem>,
    /// The messages, for a saved chat history. Null for other types.
    pub chat_history: Option<Vec<FavoriteChatMessage>>,
    /// Channels metadata, for a Channels favorite. Null otherwise.
    pub channels: Option<FavoriteChannels>,
}

/// A Favorites tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTag {
    /// Tag ID. Pass it as `tag` to list the tag's favorites.
    pub id: u32,
    /// Tag name.
    pub name: String,
    /// How many favorites carry the tag.
    #[ts(type = "number")]
    pub item_count: u64,
}

/// Every Favorites tag, in WeChat's order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteTags {
    /// The tags.
    pub tags: Vec<FavoriteTag>,
}

/// The parts of a `<favitem>` the API shows.
#[derive(Default)]
struct Parsed {
    title: Option<String>,
    description: Option<String>,
    created_at: Option<u32>,
    starred: Option<bool>,
    link: Option<FavoriteLink>,
    location: Option<FavoriteLocation>,
    items: Vec<ParsedItem>,
}

struct ParsedItem {
    data_id: Option<String>,
    html_id: Option<String>,
    code: Option<i32>,
    title: Option<String>,
    description: Option<String>,
    format: Option<String>,
    size: Option<u64>,
    sender_name: Option<String>,
    time: Option<String>,
    sent_at: Option<u32>,
}

const MAX_XML: usize = 4 * 1024 * 1024;
const MAX_NODES: u32 = 200_000;
const MAX_DEPTH: usize = 64;
const MAX_DATA_ITEMS: usize = 2_000;

fn text(node: Option<roxmltree::Node<'_, '_>>) -> Option<String> {
    let value: String = node?.children().filter_map(|child| child.text()).collect();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.has_tag_name(name))
}

fn field(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    text(child(node, name))
}

fn number<T: std::str::FromStr>(node: roxmltree::Node<'_, '_>, name: &str) -> Option<T> {
    field(node, name)?.parse().ok()
}

/// Read the shown fields of a `<favitem>`. XML that does not parse, or breaks
/// a bound, gives no fields rather than an error: the stored row stays listed.
fn parse(xml: &str) -> Parsed {
    if xml.is_empty() || xml.len() > MAX_XML {
        return Parsed::default();
    }
    let Ok(doc) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_NODES,
            ..Default::default()
        },
    ) else {
        return Parsed::default();
    };
    let root = doc.root_element();
    if !root.has_tag_name("favitem")
        || doc
            .descendants()
            .any(|node| node.ancestors().nth(MAX_DEPTH).is_some())
    {
        return Parsed::default();
    }
    // The official client stores a link's page as `pagetitle`, `pagedesc`
    // and `clean_url`, with the address also in `source/link`.
    let link = child(root, "weburlitem").map(|web| FavoriteLink {
        url: field(web, "clean_url")
            .or_else(|| child(root, "source").and_then(|source| field(source, "link")))
            .or_else(|| field(web, "link")),
        title: field(web, "pagetitle").or_else(|| field(web, "title")),
        description: field(web, "pagedesc").or_else(|| field(web, "desc")),
    });
    let location = child(root, "locitem").map(|place| {
        let saved = (number(place, "lat"), number(place, "lng"));
        let position = saved
            .0
            .zip(saved.1)
            .map(crate::coordinates::wechat_to_wgs84);
        FavoriteLocation {
            label: field(place, "label"),
            poi_name: field(place, "poiname"),
            latitude: position.map(|point| point.0),
            longitude: position.map(|point| point.1),
            wechat_latitude: saved.0,
            wechat_longitude: saved.1,
        }
    });
    let items = child(root, "datalist")
        .into_iter()
        .flat_map(|list| list.children())
        .filter(|node| node.is_element() && node.has_tag_name("dataitem"))
        .take(MAX_DATA_ITEMS)
        .map(|item| ParsedItem {
            data_id: item.attribute("dataid").and_then(non_empty),
            html_id: item.attribute("htmlid").and_then(non_empty),
            code: item
                .attribute("datatype")
                .and_then(|v| v.trim().parse().ok()),
            title: field(item, "datatitle"),
            description: field(item, "datadesc"),
            format: field(item, "datafmt"),
            size: number(item, "fullsize"),
            sender_name: field(item, "datasrcname"),
            time: field(item, "datasrctime"),
            sent_at: number(item, "srcmsgcreatetime"),
        })
        .collect();
    // A link has no title or description of its own; its page's are shown.
    let (page_title, page_description) = link.as_ref().map_or((None, None), |page| {
        (page.title.clone(), page.description.clone())
    });
    Parsed {
        title: field(root, "title").or(page_title),
        description: field(root, "desc").or(page_description),
        created_at: child(root, "source").and_then(|source| number(source, "createtime")),
        // WeChat adds `<startype>` to its copy: 1 with a star, 0 without. No
        // `fav_db_item` column holds it.
        starred: number::<u32>(root, "startype").map(|kind| kind != 0),
        link,
        location,
        items,
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn favorite_channels(data: wechat_profile::FavoriteChannelsData) -> FavoriteChannels {
    let kind = match data.kind {
        wechat_profile::FavoriteChannelsKind::Live => FavoriteChannelsKind::Live,
        _ => FavoriteChannelsKind::Video,
    };
    let has_cover = !data.cover_url.is_empty()
        && wechat_protocol::media::validate_link_thumbnail_url(&data.cover_url).is_ok();
    let playable = data.video.is_some();
    let positive = |n: u32| (n > 0).then_some(n);
    FavoriteChannels {
        kind,
        object_id: data.object_id.map(|id| id.to_string()),
        author: non_empty(&data.author),
        description: non_empty(&data.description),
        duration_seconds: positive(data.duration_seconds),
        width: positive(data.width),
        height: positive(data.height),
        live_status: crate::moments_view::channels_live_status(&data.live_status),
        has_cover,
        playable,
    }
}

/// The summary and detail of one stored favorite. `tags` names the stored
/// tags by ID.
pub(super) fn favorite(
    item: &wechat_profile::FavoriteItem,
    tags: &std::collections::BTreeMap<u32, String>,
) -> Favorite {
    let complete = item.sync_status != Some(wechat_profile::FavoriteSyncStatus::NoDetail)
        && !item.content.is_empty();
    let parsed = if complete {
        parse(&item.content)
    } else {
        Parsed::default()
    };
    let favorite_type = FavoriteType::from_code(item.item_type);
    let summary = FavoriteSummary {
        id: item.id,
        favorite_type,
        type_code: item.item_type,
        title: parsed.title,
        description: parsed.description,
        starred: parsed.starred,
        tags: item
            .tag_ids
            .iter()
            .map(|id| FavoriteTagRef {
                id: *id,
                name: tags.get(id).cloned(),
            })
            .collect(),
        source: FavoriteSource {
            from: non_empty(&item.from_user),
            chat: non_empty(&item.real_chat_name),
            source_id: non_empty(&item.source_id),
        },
        created_at: parsed.created_at,
        updated_at: item.update_time,
        status: if complete {
            FavoriteStatus::Complete
        } else {
            FavoriteStatus::Pending
        },
    };
    let chat_history = (favorite_type == FavoriteType::ChatHistory).then(|| {
        parsed
            .items
            .iter()
            .map(|entry| FavoriteChatMessage {
                data_type: entry
                    .code
                    .map_or(FavoriteDataType::Other, FavoriteDataType::from_code),
                sender_name: entry.sender_name.clone(),
                time: entry.time.clone(),
                sent_at: entry.sent_at,
                description: entry.description.clone(),
            })
            .collect()
    });
    let data_items = if favorite_type == FavoriteType::ChatHistory {
        Vec::new()
    } else {
        parsed
            .items
            .into_iter()
            .map(|entry| FavoriteDataItem {
                data_id: entry.data_id,
                html_id: entry.html_id,
                data_type: entry
                    .code
                    .map_or(FavoriteDataType::Other, FavoriteDataType::from_code),
                type_code: entry.code,
                title: entry.title,
                description: entry.description,
                format: entry.format,
                size: entry.size,
            })
            .collect()
    };
    let channels = complete
        .then(|| {
            wechat_profile::FavoriteChannelsData::parse(&item.content)
                .ok()
                .flatten()
        })
        .flatten()
        .map(favorite_channels);
    Favorite {
        summary,
        link: parsed.link,
        location: parsed.location,
        data_items,
        chat_history,
        channels,
    }
}
