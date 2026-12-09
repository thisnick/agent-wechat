//! Music cards: sending a song (`49/3`) or music-video (`49/76`) card, and the song details of a
//! received one. `wechat_protocol::music_card` builds and reads the XML; nothing is fetched from
//! a card's addresses.
use serde::{Deserialize, Serialize};
use ts_rs::TS;
pub use wechat_protocol::music_card::SUBTYPE_MUSIC_VIDEO;
use wechat_protocol::music_card::{self, MusicCard, MusicCardDraft, SUBTYPE_MUSIC};

/// True for the app message subtype of a music-video card (`76`).
pub(crate) fn is_music_video(subtype: i32) -> bool {
    u32::try_from(subtype).is_ok_and(|subtype| subtype == SUBTYPE_MUSIC_VIDEO)
}

/// A music card to send. Only `threadId`, `title` and `url` are required. The `mv` fields belong
/// to a music-video card (`subtype` 76) and are refused on a song card.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MusicSendRequest {
    /// ID of the chat to send to.
    pub thread_id: String,
    /// `3` for a song card (the default) or `76` for a music-video card. The official Linux
    /// client can't send or show a music-video card, so how one looks to the recipient is
    /// unverified.
    #[serde(default)]
    #[ts(optional)]
    pub subtype: Option<u32>,
    /// Card title. It must not be blank.
    pub title: String,
    /// Address the card opens. It must be an http or https address.
    pub url: String,
    /// Singer. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub singer: Option<String>,
    /// Album name. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub album: Option<String>,
    /// Cover image address: an http or https address without a port, a fragment or a private IP
    /// address. It is also the card's thumbnail address. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub cover_url: Option<String>,
    /// Audio stream the card plays. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub data_url: Option<String>,
    /// Lower-bitrate audio stream. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub low_data_url: Option<String>,
    /// Lower-bandwidth page address. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub low_url: Option<String>,
    /// App ID (letters, digits, `_` and `-`). WeChat shows the icon and name registered under it
    /// below the card, and no footer without one. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub app_id: Option<String>,
    /// Song ID in the source app. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub mid: Option<String>,
    /// Song length, written as given to the card's `musicDuration`. Its unit is set by the source
    /// app and has not been verified. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub duration: Option<u32>,
    /// Lyrics. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub lyric: Option<String>,
    /// Channels object ID of the music video. Required on a music-video card.
    #[serde(default)]
    #[ts(optional)]
    pub mv_object_id: Option<String>,
    /// Channels nonce ID of the music video. Required on a music-video card.
    #[serde(default)]
    #[ts(optional)]
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the music video's maker. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub mv_maker_nickname: Option<String>,
    /// Channels username of the music video's maker. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub mv_maker_username: Option<String>,
    /// Address that operates the music video. Optional.
    #[serde(default)]
    #[ts(optional)]
    pub mv_operation_url: Option<String>,
}

impl MusicSendRequest {
    /// The app message subtype this card is sent as.
    pub(crate) fn subtype(&self) -> u32 {
        self.subtype.unwrap_or(SUBTYPE_MUSIC)
    }
    /// The card's wire XML for `sender`.
    pub(crate) fn xml(&self, sender: &str) -> anyhow::Result<String> {
        music_card::music_card_xml(
            sender,
            &MusicCardDraft {
                subtype: self.subtype(),
                title: self.title.clone(),
                url: self.url.clone(),
                singer: self.singer.clone(),
                album: self.album.clone(),
                cover_url: self.cover_url.clone(),
                data_url: self.data_url.clone(),
                low_data_url: self.low_data_url.clone(),
                low_url: self.low_url.clone(),
                app_id: self.app_id.clone(),
                mid: self.mid.clone(),
                duration: self.duration,
                lyric: self.lyric.clone(),
                mv_object_id: self.mv_object_id.clone(),
                mv_nonce_id: self.mv_nonce_id.clone(),
                mv_maker_nickname: self.mv_maker_nickname.clone(),
                mv_maker_username: self.mv_maker_username.clone(),
                mv_operation_url: self.mv_operation_url.clone(),
            },
        )
    }
}

/// The song details of a received music card. Addresses are http or https only; nothing is
/// fetched from them. Where a field names two sources, the second is used when the first is
/// missing, as the official client reads the card.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkMusic {
    /// `3` for a song card, `76` for a music-video card.
    pub subtype: u32,
    /// Singer: the card's song singer, else its description.
    pub singer: Option<String>,
    /// Album name.
    pub album: Option<String>,
    /// Song cover address. When the card has none, the official client shows the card's
    /// thumbnail instead, which comes with the message's media like any link card's.
    pub cover_url: Option<String>,
    /// Audio stream address: the stream, else the lower-bitrate stream.
    pub data_url: Option<String>,
    /// Lower-bitrate audio stream address, as the card states it.
    pub low_data_url: Option<String>,
    /// Lower-bandwidth page address, as the card states it.
    pub low_url: Option<String>,
    /// App ID. WeChat shows the icon and name registered under it below the card.
    pub app_id: Option<String>,
    /// App name as the card states it. WeChat doesn't show it.
    pub app_name: Option<String>,
    /// Song ID in the source app.
    pub mid: Option<String>,
    /// Song length as the card's `musicDuration` gives it. Its unit is set by the source app and
    /// has not been verified.
    pub duration: Option<u32>,
    /// Lyrics.
    pub lyric: Option<String>,
    /// Channels object ID of a music video.
    pub mv_object_id: Option<String>,
    /// Channels nonce ID of a music video.
    pub mv_nonce_id: Option<String>,
    /// Channels nickname of the music video's maker.
    pub mv_maker_nickname: Option<String>,
    /// Channels username of the music video's maker.
    pub mv_maker_username: Option<String>,
    /// Address that operates the music video.
    pub mv_operation_url: Option<String>,
}

impl From<MusicCard> for LinkMusic {
    fn from(card: MusicCard) -> Self {
        Self {
            subtype: card.subtype,
            singer: card.singer,
            album: card.album,
            cover_url: card.cover_url,
            data_url: card.data_url,
            low_data_url: card.low_data_url,
            low_url: card.low_url,
            app_id: card.app_id,
            app_name: card.app_name,
            mid: card.mid,
            duration: card.duration,
            lyric: card.lyric,
            mv_object_id: card.mv_object_id,
            mv_nonce_id: card.mv_nonce_id,
            mv_maker_nickname: card.mv_maker_nickname,
            mv_maker_username: card.mv_maker_username,
            mv_operation_url: card.mv_operation_url,
        }
    }
}

#[cfg(test)]
#[path = "music_cards_tests.rs"]
mod tests;
