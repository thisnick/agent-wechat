//! Share cards of stored Moments posts other than links, articles and
//! Channels posts, read from the elements the official Linux 4.1.13.26 client
//! stores for them (see `sns_timeline_xml.rs`).
//!
//! The card kind comes from the `ContentObject` type alone, as the official
//! client classifies posts: the server sends empty sub-objects such as
//! `<appInfo>` on ordinary posts, and the store writes `<liteApp>` with its
//! `appId`, `path` and `query` whenever it is present, so an element being
//! there says nothing about the post. Within a kind, a card is read only when
//! its identifying field is non-empty.
//!
//! Types the official client shows in other ways are not cards here: 3 (link),
//! 28 and 36 (Channels posts, both read from `<finderFeed>`), and 1, 2 and 15.
//! Types it does not support (such as 32, 33 and 35) and types not handled
//! yet have no card.
//!
//! Values are returned as stored. Addresses are not checked here; callers
//! decide which they accept.
use super::post::read_item;
use super::sns_xml::Src;

/// What a stored post's card shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MomentCardKind {
    /// A song (types 4 and 42; `<musicInfo>`, `<musicShareItem>`).
    Music,
    /// A Ting audio item (type 47; `<tingListenItem>`).
    TingListen,
    /// A Ting category or playlist (type 48; `<tingCategoryItem>`).
    TingCategory,
    /// A Channels live stream (type 34; `<finderLive>` or `<finderLiveInvite>`).
    ChannelsLive,
    /// A Mini Program (type 30; `<weappInfo>`).
    MiniProgram,
    /// A LiteApp (type 41; `<liteApp>`).
    LiteApp,
    /// A note saved in Favorites (type 26; `<noteinfo>`).
    Note,
}

/// `ContentObject` types and the card each one carries.
const CARD_TYPES: &[(u32, MomentCardKind)] = &[
    (4, MomentCardKind::Music),
    (26, MomentCardKind::Note),
    (30, MomentCardKind::MiniProgram),
    (34, MomentCardKind::ChannelsLive),
    (41, MomentCardKind::LiteApp),
    (42, MomentCardKind::Music),
    (47, MomentCardKind::TingListen),
    (48, MomentCardKind::TingCategory),
];

impl MomentCardKind {
    /// The card a post of this `ContentObject` type carries, or `None` for a
    /// type with no card read here.
    pub fn of_content_type(content_type: u32) -> Option<Self> {
        CARD_TYPES
            .iter()
            .find(|(t, _)| *t == content_type)
            .map(|(_, kind)| *kind)
    }
}

/// A stored post's share card. Text fields are as stored, empty when the
/// post has none.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MomentCard {
    /// What is shared.
    pub kind: MomentCardKind,
    /// Title: the shared item's title, or a live stream's text.
    pub title: String,
    /// Second line: a song's singer, or the shared item's description.
    pub subtitle: String,
    /// Who it comes from: the posting app's name, a live stream's Channels
    /// author or a note's author.
    pub source: String,
    /// A song's album.
    pub album: String,
    /// The page address (`<contentUrl>`), for a song, Mini Program or LiteApp.
    pub url: String,
    /// A song's audio address.
    pub audio_url: String,
    /// A song's low-bandwidth audio address.
    pub low_audio_url: String,
    /// A cover image address given by the card itself (never a post media
    /// address).
    pub cover_url: String,
    /// The app: a song's app ID, a Mini Program's user name or a LiteApp's ID.
    pub app_id: String,
    /// The item's ID: a Ting item or category ID, or a Channels live ID.
    pub item_id: String,
    /// A Channels live stream's status (`<liveStatus>`), such as `"1"` (live)
    /// or `"2"` (ended).
    pub live_status: String,
}

impl MomentCard {
    fn new(kind: MomentCardKind) -> Self {
        Self {
            kind,
            title: String::new(),
            subtitle: String::new(),
            source: String::new(),
            album: String::new(),
            url: String::new(),
            audio_url: String::new(),
            low_audio_url: String::new(),
            cover_url: String::new(),
            app_id: String::new(),
            item_id: String::new(),
            live_status: String::new(),
        }
    }

    /// Read the card of a stored `<SnsDataItem>` (or a bare
    /// `<TimelineObject>`): `None` when its type carries no card read here, or
    /// the card's identifying field is empty.
    pub fn parse(content: &str) -> crate::Result<Option<Self>> {
        read_item(content, |t, _| Self::read(t))
    }

    fn read(t: Src<'_, '_>) -> Option<Self> {
        let c = t.child("ContentObject");
        let content_type = super::sns_xml::as_u32(c.either("contentStyle", "type").text());
        let kind = MomentCardKind::of_content_type(content_type)?;
        let mut card = Self::new(kind);
        let filled = match kind {
            MomentCardKind::Music => card.music(t, c),
            MomentCardKind::TingListen => card.ting(c, "tingListenItem", "listenId"),
            MomentCardKind::TingCategory => card.ting(c, "tingCategoryItem", "categoryId"),
            // Stored under the name the server used; the official reader
            // takes `<finderLiveInvite>` over `<finderLive>`.
            MomentCardKind::ChannelsLive => card.live(
                c.either("finderLiveInvite", "finderLive"),
                c.child("finderFeed"),
            ),
            MomentCardKind::MiniProgram => card.app(c, t.child("weappInfo"), "appUserName"),
            MomentCardKind::LiteApp => card.app(c, t.child("liteApp"), "appId"),
            MomentCardKind::Note => card.note(c),
        };
        if !matches!(
            kind,
            MomentCardKind::TingListen | MomentCardKind::TingCategory
        ) && card.source.is_empty()
            && t.child("weappInfo").str("appUserName").is_empty()
        {
            // The official client names the posting app, except on Ting
            // cards, or the Mini Program when one is given (by a name it
            // looks up, which is not stored).
            card.source = first(&[t.child("appInfo").str("appName")]);
        }
        filled.then_some(card)
    }

    /// The `ContentObject` title, description and address.
    fn titled(&mut self, c: Src<'_, '_>) {
        self.title = first(&[c.str("title")]);
        self.subtitle = first(&[c.str("description")]);
        self.url = first(&[c.str("contentUrl")]);
    }

    fn music(&mut self, t: Src<'_, '_>, c: Src<'_, '_>) -> bool {
        let info = t.child("musicInfo");
        let share = c.child("musicShareItem");
        let media = c.child("mediaList").child("media");
        // The official card's title is the first media item's, then the
        // post's; it opens `<contentUrl>`.
        self.title = first(&[media.str("title"), c.str("title"), info.str("title")]);
        self.subtitle = first(&[info.str("singer"), share.str("mvSingerName")]);
        self.album = first(&[share.str("mvAlbumName")]);
        self.url = first(&[c.str("contentUrl"), info.str("webUrl")]);
        self.audio_url = first(&[info.str("dataUrl")]);
        self.low_audio_url = first(&[info.str("lowBandUrl")]);
        self.cover_url = first(&[
            info.str("nsCoverImgHD"),
            info.str("nsCoverImg"),
            share.str("mvCoverUrl"),
        ]);
        self.app_id = first(&[
            info.str("appId"),
            share.str("appIdForSourceDisplay"),
            t.child("appInfo").str("id"),
        ]);
        !(self.title.is_empty() && self.url.is_empty())
    }

    fn ting(&mut self, c: Src<'_, '_>, tag: &str, id: &str) -> bool {
        self.titled(c);
        // Ting cards open in the Ting player by ID, not at an address.
        self.url.clear();
        self.item_id = first(&[c.child(tag).str(id)]);
        !self.item_id.is_empty()
    }

    fn live(&mut self, live: Src<'_, '_>, feed: Src<'_, '_>) -> bool {
        self.title = first(&[live.str("desc")]);
        // The official client names the author from `<finderFeed>` when the
        // post has one, else from the live stream.
        let author = if feed.present() { feed } else { live };
        self.source = first(&[author.str("nickname")]);
        // `<coverUrl>` and `<media><coverUrl>` hold the same stored value.
        self.cover_url = first(&[live.str("coverUrl"), live.child("media").str("coverUrl")]);
        // The official client follows a live stream by its live ID and logs
        // an empty one as an error.
        self.item_id = first(&[live.str("finderLiveID")]);
        self.live_status = first(&[live.str("liveStatus")]);
        !self.item_id.is_empty()
    }

    fn app(&mut self, c: Src<'_, '_>, app: Src<'_, '_>, id: &str) -> bool {
        self.titled(c);
        self.app_id = first(&[app.str(id)]);
        !self.app_id.is_empty()
    }

    fn note(&mut self, c: Src<'_, '_>) -> bool {
        self.titled(c);
        // A note opens in the Favorites note viewer, not at an address.
        self.url.clear();
        // The official card falls back to the description for its title.
        if self.title.is_empty() {
            self.title = self.subtitle.clone();
        }
        self.source = first(&[c.child("noteinfo").str("noteauthor")]);
        !self.title.is_empty()
    }
}

/// The first non-blank value, trimmed.
fn first(values: &[&str]) -> String {
    values
        .iter()
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
        .to_owned()
}
