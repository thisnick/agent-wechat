//! Adding a chat message (a text, link, location, picture or video) to
//! Favorites, as the official client does: the
//! `<favitem>` XML it builds for a message (see [`FavoriteChatItem`]) or for
//! a piece of text added on its own (see [`FavoriteTextItem`]) or for a
//! note of plain text (see [`FavoriteNoteItem`]), the
//! add request (CGI 401 `addfavitem`) and, for a message that is already a
//! favorite, the request that only moves the favorite's time (CGI 426
//! `modfavitem` with the update-time index).
//!
//! Send them through [`crate::NativeClient::favorites_add`] and
//! [`crate::NativeClient::favorites_touch`]. Each is sent once. The official
//! client repeats a lost add with the same [`FavoriteAddRequest::client_id`];
//! that the server uses it to find a repeat is inferred from the client, not
//! verified. A caller that repeats an add should keep the client ID too.
use super::int32_bits;
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

#[path = "favorites_add_text.rs"]
mod text;
pub use text::*;

#[path = "favorites_note.rs"]
mod note;
pub use note::*;

pub(crate) const ADD_CGI: u16 = 401;
pub(crate) const ADD_PATH: &str = "/cgi-bin/micromsg-bin/addfavitem";
pub(crate) const MODIFY_CGI: u16 = 426;
pub(crate) const MODIFY_PATH: &str = "/cgi-bin/micromsg-bin/modfavitem";

/// Service code of an add the server refused because CDN files named in the
/// item were not found. The reply lists them in
/// [`FavoriteAddReply::failed_file_ids`] (empty means all of them); the
/// official client uploads them again and repeats the add with the same
/// client ID.
pub const ADD_MISSING_FILES: i32 = -399;

/// `ModFavIndex` key of a favorite's update time.
const UPDATE_TIME_INDEX: u64 = 1;
const MAX_XML: usize = 4 * 1024 * 1024;
const MAX_ID: usize = 4096;
const MAX_FAILED_FILES: usize = 1024;

/// `MM_FAV_ITEM_TYPE` numbers this module builds.
const TEXT_TYPE: u32 = 1;
const IMAGE_TYPE: u32 = 2;
const VIDEO_TYPE: u32 = 4;
const LINK_TYPE: u32 = 5;
const LOCATION_TYPE: u32 = 6;
/// `MM_FAV_DATA_TYPE` of a link's data item. A picture's and a video's
/// data items have the same numbers as their item types.
const LINK_DATA_TYPE: u32 = 5;

/// Where a favorite came from: the `sourcetype` of its `<source>` and the
/// source type of the add request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteSourceType {
    /// A one-to-one chat, including File Transfer and the chat with oneself (21).
    Chat,
    /// A group chat (22).
    Group,
    /// A chat with an official account (23).
    OfficialAccount,
    /// Text or a note made in Favorites itself, from no chat (6).
    Note,
}

impl FavoriteSourceType {
    /// The number the official client sends.
    pub fn code(self) -> u32 {
        match self {
            Self::Chat => 21,
            Self::Group => 22,
            Self::OfficialAccount => 23,
            Self::Note => 6,
        }
    }
}

/// True for a group chat ID, as the official client tells them apart: IDs
/// ending in `@chatroom`, `@im.chatroom` or `@qy_g`.
pub fn is_group(username: &str) -> bool {
    username.ends_with("@chatroom")
        || username.ends_with("@im.chatroom")
        || username.ends_with("@qy_g")
}

/// True for an official account ID. The official client also asks a contact
/// check this crate does not have; IDs with these prefixes are the ones it
/// recognises by name.
fn is_official_account(username: &str) -> bool {
    username != "weixin" && (username.starts_with("gh_") || username.starts_with("phacct_"))
}

/// The chat message a favorite is made from, as the official client's message
/// record holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteMessageSource {
    /// The message's sender field (`FromUserName`): the other person for a
    /// received one-to-one message, the group for a received group message,
    /// and the account itself for a message it sent.
    pub from_user: String,
    /// The message's recipient field (`ToUserName`): the account itself for a
    /// received message, and the other person or group for a sent one.
    pub to_user: String,
    /// The group member who sent a group message; empty in a one-to-one chat.
    pub real_sender: String,
    /// The message's server ID (`NewMsgId`). Must not be 0.
    pub server_id: u64,
    /// The account's own ID.
    pub own_username: String,
}

impl FavoriteMessageSource {
    fn sent(&self) -> bool {
        self.from_user == self.own_username
    }

    /// The chat the message belongs to: the other person or the group.
    pub fn talker(&self) -> &str {
        if self.sent() {
            &self.to_user
        } else {
            &self.from_user
        }
    }

    /// The source type: group when the chat is a group, official account
    /// when the sender or the chat is one, a one-to-one chat otherwise.
    pub fn source_type(&self) -> FavoriteSourceType {
        if is_group(self.talker()) {
            FavoriteSourceType::Group
        } else if is_official_account(&self.from_user) || is_official_account(self.talker()) {
            FavoriteSourceType::OfficialAccount
        } else {
            FavoriteSourceType::Chat
        }
    }

    /// The source ID the official client gives the favorite, which it also
    /// uses to find a message already in Favorites: the bare server ID, or
    /// `{to_user}#{server ID}` when the recipient is another person (a
    /// message the account sent in a one-to-one chat).
    pub fn source_id(&self) -> String {
        let to = self.to_user.as_str();
        if is_group(to) || to == "filehelper" || to == self.own_username {
            self.server_id.to_string()
        } else {
            format!("{to}#{}", self.server_id)
        }
    }

    /// The `<fromusr>` and `<realchatname>` of the favorite, which the
    /// official client also stores in its row: in a group, the group and the
    /// member; in a one-to-one chat, the other person and the sender.
    pub fn chat_names(&self) -> (&str, &str) {
        if is_group(self.talker()) {
            (&self.from_user, &self.real_sender)
        } else if self.sent() {
            (&self.to_user, &self.from_user)
        } else {
            (&self.from_user, &self.from_user)
        }
    }

    fn check(&self) -> Result<()> {
        ensure!(
            self.server_id != 0,
            "Favorite source message has no server ID"
        );
        for name in [&self.from_user, &self.to_user, &self.own_username] {
            ensure!(
                !name.is_empty() && name.len() <= MAX_ID,
                "Favorite source user is empty or too long"
            );
        }
        ensure!(
            self.real_sender.len() <= MAX_ID,
            "Favorite sender is too long"
        );
        Ok(())
    }
}

/// A shared link (application message type 5) as the favorite stores it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteLinkContent {
    /// The application ID of the message (`<appmsg appid>`), or empty.
    pub app_id: String,
    /// The page address (`<url>`), or empty.
    pub url: String,
    /// The page title (`<title>`), or empty.
    pub title: String,
    /// The page description (`<des>`), or empty.
    pub description: String,
    /// The preview image address (`<thumburl>`), or empty.
    pub thumb_url: String,
    /// The publishing account's ID (`<sourceusername>`), or empty.
    pub source_username: String,
    /// The publishing account's name (`<sourcedisplayname>`), or empty.
    pub source_display_name: String,
    /// The data item's ID, from [`favorite_data_id`].
    pub data_id: String,
}

/// A location pin as the favorite stores it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FavoriteLocationContent {
    /// Latitude, as the message gave it (`x`).
    pub latitude: f64,
    /// Longitude, as the message gave it (`y`).
    pub longitude: f64,
    /// Map scale, 0 when the message gave none.
    pub scale: i32,
    /// Address text, or empty.
    pub label: String,
    /// Place name, or empty.
    pub poi_name: String,
    /// Place ID, or empty.
    pub poi_id: String,
}

/// A picture or video as its favorite stores it, once its files are on the
/// Favorites CDN.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteMediaContent {
    /// The data item's ID, from [`favorite_data_id`].
    pub data_id: String,
    /// A picture's file format (`datafmt`, an extension without the dot), or
    /// empty to leave it out. Never written for a video.
    pub format: String,
    /// A video's length in whole seconds, or 0 to leave it out.
    pub duration: u32,
    /// The main file. Required to build the XML.
    pub data: Option<super::FavoriteCdnFile>,
    /// The thumbnail. The official client sends the item without one when it
    /// has none.
    pub thumb: Option<super::FavoriteCdnFile>,
}

/// What a favorite made from a chat message holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteMessageContent {
    /// A text message, without a group sender prefix (favorite type 1).
    Text(String),
    /// A shared link (favorite type 5). The official client sends it without
    /// a thumbnail when it has none saved locally.
    Link(FavoriteLinkContent),
    /// A location pin (favorite type 6).
    Location(FavoriteLocationContent),
    /// A picture (favorite type 2).
    Image(FavoriteMediaContent),
    /// A video (favorite type 4).
    Video(FavoriteMediaContent),
}

/// A favorite made from one chat message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FavoriteChatItem {
    /// The message.
    pub source: FavoriteMessageSource,
    /// What it holds.
    pub content: FavoriteMessageContent,
    /// When the favorite was made, in Unix seconds (`<createtime>`).
    pub created_at: u32,
}

impl FavoriteChatItem {
    /// The favorite type (`MM_FAV_ITEM_TYPE`).
    pub fn item_type(&self) -> u32 {
        match self.content {
            FavoriteMessageContent::Text(_) => TEXT_TYPE,
            FavoriteMessageContent::Link(_) => LINK_TYPE,
            FavoriteMessageContent::Location(_) => LOCATION_TYPE,
            FavoriteMessageContent::Image(_) => IMAGE_TYPE,
            FavoriteMessageContent::Video(_) => VIDEO_TYPE,
        }
    }

    /// The `<favitem>` XML the official client sends for this message: its
    /// elements in the official order, compact, escaped as its XML writer
    /// escapes them, with no declaration.
    pub fn xml(&self) -> Result<String> {
        self.source.check()?;
        let source = &self.source;
        let source_id = source.source_id();
        let (from, real_chat_name) = source.chat_names();
        let empty = FavoriteLinkContent::default();
        let link = match &self.content {
            FavoriteMessageContent::Link(link) => link,
            _ => &empty,
        };
        let mut xml = Writer::default();
        xml.open("favitem", &[("type", &self.item_type().to_string())])?;
        xml.leaf("ctrlflag", "0")?;
        xml.leaf("version", "0")?;
        if let FavoriteMessageContent::Text(text) = &self.content {
            ensure!(!text.is_empty(), "Favorite text is empty");
            xml.leaf("desc", text)?;
        }
        xml.open(
            "source",
            &[
                ("sourcetype", &source.source_type().code().to_string()),
                ("sourceid", &source_id),
            ],
        )?;
        xml.optional("fromusr", from)?;
        xml.optional("tousr", &source.to_user)?;
        xml.optional("realchatname", real_chat_name)?;
        xml.leaf("msgid", &source.server_id.to_string())?;
        xml.optional("appid", &link.app_id)?;
        xml.optional("link", &link.url)?;
        xml.optional("brandid", &link.source_username)?;
        if self.created_at != 0 {
            xml.leaf("createtime", &self.created_at.to_string())?;
        }
        xml.close("source");
        match &self.content {
            FavoriteMessageContent::Text(_) => {}
            FavoriteMessageContent::Link(link) => link_xml(&mut xml, link, &source_id)?,
            FavoriteMessageContent::Location(place) => location_xml(&mut xml, place)?,
            FavoriteMessageContent::Image(media) => {
                media_xml(&mut xml, media, IMAGE_TYPE, &source_id)?;
            }
            FavoriteMessageContent::Video(media) => {
                media_xml(&mut xml, media, VIDEO_TYPE, &source_id)?;
            }
        }
        xml.close("favitem");
        ensure!(xml.0.len() <= MAX_XML, "Favorite XML exceeds limit");
        Ok(xml.0)
    }
}

fn link_xml(xml: &mut Writer, link: &FavoriteLinkContent, source_id: &str) -> Result<()> {
    xml.open("datalist", &[])?;
    xml.empty(
        "dataitem",
        &[
            ("datatype", &LINK_DATA_TYPE.to_string()),
            ("dataid", &link.data_id),
            ("datasourceid", source_id),
        ],
    )?;
    xml.close("datalist");
    xml.open("weburlitem", &[])?;
    xml.optional("pagetitle", &link.title)?;
    xml.optional("pagedesc", &link.description)?;
    xml.optional("clean_url", &link.url)?;
    xml.optional("pagethumb_url", &link.thumb_url)?;
    // The official client always writes the share item, empty when the link
    // names no publishing account.
    let mut share = Writer::default();
    share.optional("srcusername", &link.source_username)?;
    share.optional("srcdisplayname", &link.source_display_name)?;
    xml.wrap("appmsgshareitem", &share.0)?;
    xml.close("weburlitem");
    Ok(())
}

/// A picture's or video's data item, its children in the official order.
fn media_xml(
    xml: &mut Writer,
    media: &FavoriteMediaContent,
    data_type: u32,
    source_id: &str,
) -> Result<()> {
    let data = media
        .data
        .as_ref()
        .context("Favorite picture or video has no uploaded file")?;
    let thumb = media.thumb.as_ref();
    let number = |value: u32| {
        if value == 0 {
            String::new()
        } else {
            value.to_string()
        }
    };
    let text = |value: Option<&str>| value.unwrap_or_default().to_owned();
    let mut item = Writer::default();
    if data_type == IMAGE_TYPE {
        item.optional("datafmt", &media.format)?;
    }
    item.optional("thumbfullsize", &number(thumb.map_or(0, |t| t.digest.size)))?;
    item.optional("cdn_dataurl", &data.url)?;
    item.optional("cdn_datakey", &data.key)?;
    item.optional("cdn_thumburl", &text(thumb.map(|t| t.url.as_str())))?;
    item.optional("cdn_thumbkey", &text(thumb.map(|t| t.key.as_str())))?;
    item.optional("head256md5", &data.digest.head256md5)?;
    item.optional("fullmd5", &data.digest.full_md5)?;
    item.optional(
        "thumbhead256md5",
        &text(thumb.map(|t| t.digest.head256md5.as_str())),
    )?;
    item.optional(
        "thumbfullmd5",
        &text(thumb.map(|t| t.digest.full_md5.as_str())),
    )?;
    item.optional("fullsize", &number(data.digest.size))?;
    if data_type == VIDEO_TYPE {
        item.optional("duration", &number(media.duration))?;
    }
    xml.open("datalist", &[])?;
    let attributes = [
        ("datatype", data_type.to_string()),
        ("dataid", media.data_id.clone()),
        ("datasourceid", source_id.to_owned()),
    ];
    let attributes: Vec<(&str, &str)> = attributes.iter().map(|(k, v)| (*k, v.as_str())).collect();
    xml.start("dataitem", &attributes)?;
    xml.0.push('>');
    xml.0.push_str(&item.0);
    xml.close("dataitem");
    xml.close("datalist");
    Ok(())
}

fn location_xml(xml: &mut Writer, place: &FavoriteLocationContent) -> Result<()> {
    ensure!(
        place.latitude.is_finite() && place.longitude.is_finite(),
        "Favorite location is not a number"
    );
    xml.open("locitem", &[])?;
    xml.leaf("lng", &format_double(place.longitude))?;
    xml.leaf("lat", &format_double(place.latitude))?;
    xml.leaf("scale", &format_double(f64::from(place.scale)))?;
    xml.optional("label", &place.label)?;
    xml.optional("poiname", &place.poi_name)?;
    xml.optional("poiid", &place.poi_id)?;
    xml.close("locitem");
    Ok(())
}

/// A data item's ID as the official client makes one: the lowercase hex MD5
/// of the time in milliseconds followed by a random number below 2^31, both
/// in decimal.
pub fn favorite_data_id(now_ms: u64, random: u32) -> String {
    let random = random & 0x7fff_ffff;
    hex::encode(crate::crypto::md5(format!("{now_ms}{random}").as_bytes()))
}

/// A number written as C's `%.17g` writes it, as the official client's XML
/// writer does: 17 significant digits, trailing zeros dropped, exponent form
/// below 1e-4 and from 1e17.
fn format_double(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let scientific = format!("{value:.16e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if !(-4..17).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!(
            "{}e{sign}{:02}",
            trim_fraction(mantissa),
            exponent.unsigned_abs()
        );
    }
    let digits = usize::try_from(16 - exponent).unwrap_or(0);
    trim_fraction(&format!("{value:.digits$}")).to_owned()
}

fn trim_fraction(number: &str) -> &str {
    if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    }
}

/// A compact XML writer that escapes like the official client's (pugixml,
/// raw format): in text `&`, `<`, `>` and control characters other than tab,
/// line feed and carriage return; in attributes `&`, `<`, `"` and every
/// control character. Control characters become two-digit `&#NN;`.
#[derive(Default)]
struct Writer(String);

impl Writer {
    fn escape(&mut self, value: &str, attribute: bool) -> Result<()> {
        for c in value.chars() {
            match c {
                '\0' => bail!("Favorite XML text contains NUL"),
                '&' => self.0.push_str("&amp;"),
                '<' => self.0.push_str("&lt;"),
                '>' if !attribute => self.0.push_str("&gt;"),
                '"' if attribute => self.0.push_str("&quot;"),
                '\t' | '\n' | '\r' if !attribute => self.0.push(c),
                c if (c as u32) < 0x20 => self.0.push_str(&format!("&#{:02};", c as u32)),
                c => self.0.push(c),
            }
        }
        Ok(())
    }

    fn start(&mut self, name: &str, attributes: &[(&str, &str)]) -> Result<()> {
        self.0.push('<');
        self.0.push_str(name);
        // An attribute is written only when it has a value.
        for (key, value) in attributes.iter().filter(|(_, value)| !value.is_empty()) {
            self.0.push(' ');
            self.0.push_str(key);
            self.0.push_str("=\"");
            self.escape(value, true)?;
            self.0.push('"');
        }
        Ok(())
    }

    fn open(&mut self, name: &str, attributes: &[(&str, &str)]) -> Result<()> {
        self.start(name, attributes)?;
        self.0.push('>');
        Ok(())
    }

    fn empty(&mut self, name: &str, attributes: &[(&str, &str)]) -> Result<()> {
        self.start(name, attributes)?;
        self.0.push_str("/>");
        Ok(())
    }

    /// An element holding already written `children`, or an empty element.
    fn wrap(&mut self, name: &str, children: &str) -> Result<()> {
        if children.is_empty() {
            return self.empty(name, &[]);
        }
        self.open(name, &[])?;
        self.0.push_str(children);
        self.close(name);
        Ok(())
    }

    fn close(&mut self, name: &str) {
        self.0.push_str("</");
        self.0.push_str(name);
        self.0.push('>');
    }

    fn leaf(&mut self, name: &str, text: &str) -> Result<()> {
        self.open(name, &[])?;
        self.escape(text, false)?;
        self.close(name);
        Ok(())
    }

    /// A text element, left out when `text` is empty.
    fn optional(&mut self, name: &str, text: &str) -> Result<()> {
        if text.is_empty() {
            Ok(())
        } else {
            self.leaf(name, text)
        }
    }
}

/// One add request (CGI 401).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteAddRequest {
    /// The client ID: the local row ID of the favorite followed by its
    /// update time, both in decimal, as the official client forms it. A
    /// repeated add carries the same client ID.
    pub client_id: String,
    /// Favorite type (`MM_FAV_ITEM_TYPE`).
    pub item_type: u32,
    /// Source type ([`FavoriteSourceType::code`]).
    pub source_type: u32,
    /// Source ID ([`FavoriteMessageSource::source_id`]).
    pub source_id: String,
    /// The `<favitem>` XML.
    pub xml: String,
}

/// The reply to an add request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteAddReply {
    /// The server's result: 0 when it added the favorite.
    pub ret: i32,
    /// The favorite's ID, or 0. The server can return an ID with a non-zero
    /// result; the official client keeps it and later changes that favorite
    /// instead of adding it again.
    pub id: u32,
    /// Server sequence of the favorite's change.
    pub update_seq: u32,
    /// Bytes of Favorites storage in use after the add.
    pub used_bytes: u64,
    /// The server's edit count of the favorite, which the official client
    /// stores in `fav_db_item.version`.
    pub version: u32,
    /// With [`ADD_MISSING_FILES`], the CDN file IDs the server did not find.
    pub failed_file_ids: Vec<String>,
    /// The complete reply.
    pub raw: Vec<u8>,
}

impl FavoriteAddReply {
    /// True when the server added the favorite.
    pub fn applied(&self) -> bool {
        self.ret == 0 && self.id != 0
    }
}

/// The reply to a request that moves a favorite's time (CGI 426).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteTouchReply {
    /// The server's result: 0 when it changed the favorite.
    pub ret: i32,
    /// New server sequence of the favorite, or 0.
    pub update_seq: u32,
    /// The favorite's time as the server stored it, or 0.
    pub update_time: u32,
    /// The complete reply.
    pub raw: Vec<u8>,
}

fn base(state: &AccountState) -> Result<Vec<u8>> {
    wire::base_request(&state.device, state.uin, 0)
}

fn check_add(request: &FavoriteAddRequest) -> Result<()> {
    ensure!(
        !request.client_id.is_empty() && request.client_id.len() <= MAX_ID,
        "Favorite client ID is empty or too long"
    );
    ensure!(request.item_type != 0, "Favorite type is 0");
    ensure!(
        !request.source_id.is_empty() && request.source_id.len() <= MAX_ID,
        "Favorite source ID is empty or too long"
    );
    ensure!(
        !request.xml.is_empty() && request.xml.len() <= MAX_XML,
        "Favorite XML is empty or too long"
    );
    Ok(())
}

pub(crate) fn add_request(state: &AccountState, request: &FavoriteAddRequest) -> Result<Vec<u8>> {
    check_add(request)?;
    add_body(base(state)?, request)
}

fn add_body(base: Vec<u8>, request: &FavoriteAddRequest) -> Result<Vec<u8>> {
    check_add(request)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, request.client_id.as_bytes()),
        p::uint(3, u64::from(request.item_type)),
        p::uint(4, u64::from(request.source_type)),
        p::bytes(5, request.source_id.as_bytes()),
        p::bytes(6, request.xml.as_bytes()),
    ])
}

pub(crate) fn touch_request(state: &AccountState, id: u32, update_time: u32) -> Result<Vec<u8>> {
    ensure!(id != 0, "Favorite ID is 0");
    touch_body(base(state)?, id, update_time)
}

/// BaseRequest, the favorite ID, one index entry (the update time) and no
/// objects or XML.
fn touch_body(base: Vec<u8>, id: u32, update_time: u32) -> Result<Vec<u8>> {
    ensure!(id != 0, "Favorite ID is 0");
    let index = p::message(&[
        p::uint(1, UPDATE_TIME_INDEX),
        p::uint(2, u64::from(update_time)),
    ])?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(id)),
        p::uint(3, 1),
        p::bytes(4, &index),
        p::uint(5, 0),
    ])
}

/// An optional varint field read as 32 bits, accepting a sign-extended value.
fn bits32(fields: &[p::Field], number: u32) -> Result<u32> {
    int32_bits(super::varint(fields, number)?)
}

pub(crate) fn decode_add(raw: &[u8]) -> Result<FavoriteAddReply> {
    let fields = p::decode(raw)?;
    let ret = p::base_code(&fields)?;
    let mut failed_file_ids = vec![];
    for field in fields.iter().filter(|field| field.number == 9) {
        ensure!(
            failed_file_ids.len() < MAX_FAILED_FILES,
            "Favorite failed file count exceeds limit"
        );
        let p::Value::Bytes(record) = &field.value else {
            bail!("Invalid Favorite failed file");
        };
        // SKBuiltinString_t: field 1 holds the string.
        let record = p::decode(record)?;
        let id = p::optional_data(&record, 1)?.unwrap_or_default();
        failed_file_ids.push(String::from_utf8(id.to_vec()).context("Invalid Favorite file ID")?);
    }
    Ok(FavoriteAddReply {
        ret,
        id: bits32(&fields, 2)?,
        update_seq: bits32(&fields, 3)?,
        used_bytes: super::varint(&fields, 4)?,
        version: bits32(&fields, 5)?,
        failed_file_ids,
        raw: raw.to_vec(),
    })
}

pub(crate) fn decode_touch(raw: &[u8]) -> Result<FavoriteTouchReply> {
    let fields = p::decode(raw)?;
    Ok(FavoriteTouchReply {
        ret: p::base_code(&fields)?,
        update_seq: bits32(&fields, 3)?,
        update_time: bits32(&fields, 5)?,
        raw: raw.to_vec(),
    })
}

#[cfg(test)]
#[path = "favorites_add_tests.rs"]
mod tests;
