//! Ting (听一听) and BizListen (公众号听全文) protobuf codecs.
//!
//! Covers 35 exact allowlisted routes:
//! - 33 under `/cgi-bin/mmlistenappsvr/` (`discover`, `listenaudiodiscover`,
//!   `listenuserpage`, `listenaudiouserpage`, `listencategories`, `listenfeed`,
//!   `listencategoryfeed`, `listenplay`, `listenaudiottsplay`, `listengetlyric`,
//!   `listenaudiogetttsinfo`, `listensearch`, `listenitem`, `like`,
//!   `listenaddtoplaylist`, `listensubscribe`, `listensearchsug`,
//!   `listencommentinfo`, `listenaudiomodifyfeedlist`, `listensync`,
//!   `listennewsync`, `listengetuserconfig`, `listenreplaceuserconfig`,
//!   `listenfeedidlist`, `listendiscoveritem`, `listenfeedmixedlist`,
//!   `listencategorylist`, `createalbum`, `updatealbum`, `listencomment`,
//!   `listenstar`, `listentagdiscover`, `listenmpdiscover`).
//! - 2 under `/cgi-bin/mmbizlistenappsvr/` (`bizlistenaudioinit`,
//!   `bizlistengetasrparagraph`).

mod codecs;
mod feed_codecs;
mod types;

#[cfg(test)]
mod tests;

pub use codecs::*;
pub use feed_codecs::*;
pub use types::*;

use crate::protobuf as p;
use anyhow::{bail, Result};

/// CGI ID for `discover`.
pub const TING_DISCOVER_CGI: u16 = 11780;
/// Short-link route for `discover`.
pub const TING_DISCOVER_PATH: &str = "/cgi-bin/mmlistenappsvr/discover";
/// CGI ID for `listenaudiodiscover`.
pub const TING_AUDIO_DISCOVER_CGI: u16 = 4369;
/// Short-link route for `listenaudiodiscover`.
pub const TING_AUDIO_DISCOVER_PATH: &str = "/cgi-bin/mmlistenappsvr/listenaudiodiscover";
/// CGI ID for `listentagdiscover`.
pub const TING_TAG_DISCOVER_CGI: u16 = 10197;
/// Short-link route for `listentagdiscover`.
pub const TING_TAG_DISCOVER_PATH: &str = "/cgi-bin/mmlistenappsvr/listentagdiscover";
/// CGI ID for `listenmpdiscover`.
pub const TING_MP_DISCOVER_CGI: u16 = 4577;
/// Short-link route for `listenmpdiscover`.
pub const TING_MP_DISCOVER_PATH: &str = "/cgi-bin/mmlistenappsvr/listenmpdiscover";
/// CGI ID for `listendiscoveritem`.
pub const TING_DISCOVER_ITEM_CGI: u16 = 8541;
/// Short-link route for `listendiscoveritem`.
pub const TING_DISCOVER_ITEM_PATH: &str = "/cgi-bin/mmlistenappsvr/listendiscoveritem";
/// CGI ID for `listenuserpage`.
pub const TING_USER_PAGE_CGI: u16 = 11775;
/// Short-link route for `listenuserpage`.
pub const TING_USER_PAGE_PATH: &str = "/cgi-bin/mmlistenappsvr/listenuserpage";
/// CGI ID for `listenaudiouserpage`.
pub const TING_AUDIO_USER_PAGE_CGI: u16 = 8166;
/// Short-link route for `listenaudiouserpage`.
pub const TING_AUDIO_USER_PAGE_PATH: &str = "/cgi-bin/mmlistenappsvr/listenaudiouserpage";
/// CGI ID for `listencategories`.
pub const TING_CATEGORIES_CGI: u16 = 6264;
/// Short-link route for `listencategories`.
pub const TING_CATEGORIES_PATH: &str = "/cgi-bin/mmlistenappsvr/listencategories";
/// CGI ID for `listencategorylist`.
pub const TING_CATEGORY_LIST_CGI: u16 = 22787;
/// Short-link route for `listencategorylist`.
pub const TING_CATEGORY_LIST_PATH: &str = "/cgi-bin/mmlistenappsvr/listencategorylist";
/// CGI ID for `listenfeed`.
pub const TING_FEED_CGI: u16 = 6493;
/// Short-link route for `listenfeed`.
pub const TING_FEED_PATH: &str = "/cgi-bin/mmlistenappsvr/listenfeed";
/// CGI ID for `listencategoryfeed`.
pub const TING_CATEGORY_FEED_CGI: u16 = 10345;
/// Short-link route for `listencategoryfeed`.
pub const TING_CATEGORY_FEED_PATH: &str = "/cgi-bin/mmlistenappsvr/listencategoryfeed";
/// CGI ID for `listenfeedidlist`.
pub const TING_FEED_ID_LIST_CGI: u16 = 8657;
/// Short-link route for `listenfeedidlist`.
pub const TING_FEED_ID_LIST_PATH: &str = "/cgi-bin/mmlistenappsvr/listenfeedidlist";
/// CGI ID for `listenfeedmixedlist`.
pub const TING_FEED_MIXED_LIST_CGI: u16 = 10812;
/// Short-link route for `listenfeedmixedlist`.
pub const TING_FEED_MIXED_LIST_PATH: &str = "/cgi-bin/mmlistenappsvr/listenfeedmixedlist";
/// CGI ID for `listenitem`.
pub const TING_LISTEN_ITEM_CGI: u16 = 8167;
/// Short-link route for `listenitem`.
pub const TING_LISTEN_ITEM_PATH: &str = "/cgi-bin/mmlistenappsvr/listenitem";
/// CGI ID for `listenplay`.
pub const TING_PLAY_CGI: u16 = 9409;
/// Short-link route for `listenplay`.
pub const TING_PLAY_PATH: &str = "/cgi-bin/mmlistenappsvr/listenplay";
/// CGI ID for `listenaudiottsplay`.
pub const TING_TTS_PLAY_CGI: u16 = 10120;
/// Short-link route for `listenaudiottsplay`.
pub const TING_TTS_PLAY_PATH: &str = "/cgi-bin/mmlistenappsvr/listenaudiottsplay";
/// CGI ID for `listenaudiogetttsinfo`.
pub const TING_TTS_INFO_CGI: u16 = 20406;
/// Short-link route for `listenaudiogetttsinfo`.
pub const TING_TTS_INFO_PATH: &str = "/cgi-bin/mmlistenappsvr/listenaudiogetttsinfo";
/// CGI ID for `listengetlyric`.
pub const TING_LYRIC_CGI: u16 = 5950;
/// Short-link route for `listengetlyric`.
pub const TING_LYRIC_PATH: &str = "/cgi-bin/mmlistenappsvr/listengetlyric";
/// CGI ID for `listensearch`.
pub const TING_SEARCH_CGI: u16 = 7253;
/// Short-link route for `listensearch`.
pub const TING_SEARCH_PATH: &str = "/cgi-bin/mmlistenappsvr/listensearch";
/// CGI ID for `listensearchsug`.
pub const TING_SEARCH_SUG_CGI: u16 = 8355;
/// Short-link route for `listensearchsug`.
pub const TING_SEARCH_SUG_PATH: &str = "/cgi-bin/mmlistenappsvr/listensearchsug";
/// CGI ID for `like`.
pub const TING_LIKE_CGI: u16 = 7310;
/// Short-link route for `like`.
pub const TING_LIKE_PATH: &str = "/cgi-bin/mmlistenappsvr/like";
/// CGI ID for `listenstar`.
pub const TING_STAR_CGI: u16 = 11910;
/// Short-link route for `listenstar`.
pub const TING_STAR_PATH: &str = "/cgi-bin/mmlistenappsvr/listenstar";
/// CGI ID for `listensubscribe`.
pub const TING_SUBSCRIBE_CGI: u16 = 9876;
/// Short-link route for `listensubscribe`.
pub const TING_SUBSCRIBE_PATH: &str = "/cgi-bin/mmlistenappsvr/listensubscribe";
/// CGI ID for `listenaddtoplaylist`.
pub const TING_ADD_TO_PLAYLIST_CGI: u16 = 10585;
/// Short-link route for `listenaddtoplaylist`.
pub const TING_ADD_TO_PLAYLIST_PATH: &str = "/cgi-bin/mmlistenappsvr/listenaddtoplaylist";
/// CGI ID for `listenaudiomodifyfeedlist`.
pub const TING_AUDIO_MODIFY_FEED_LIST_CGI: u16 = 26473;
/// Short-link route for `listenaudiomodifyfeedlist`.
pub const TING_AUDIO_MODIFY_FEED_LIST_PATH: &str =
    "/cgi-bin/mmlistenappsvr/listenaudiomodifyfeedlist";
/// CGI ID for `createalbum`.
pub const TING_CREATE_ALBUM_CGI: u16 = 10670;
/// Short-link route for `createalbum`.
pub const TING_CREATE_ALBUM_PATH: &str = "/cgi-bin/mmlistenappsvr/createalbum";
/// CGI ID for `updatealbum`.
pub const TING_UPDATE_ALBUM_CGI: u16 = 11035;
/// Short-link route for `updatealbum`.
pub const TING_UPDATE_ALBUM_PATH: &str = "/cgi-bin/mmlistenappsvr/updatealbum";
/// CGI ID for `listencomment`.
pub const TING_COMMENT_POST_CGI: u16 = 11268;
/// Short-link route for `listencomment`.
pub const TING_COMMENT_POST_PATH: &str = "/cgi-bin/mmlistenappsvr/listencomment";
/// CGI ID for `listencommentinfo`.
pub const TING_COMMENT_INFO_CGI: u16 = 8141;
/// Short-link route for `listencommentinfo`.
pub const TING_COMMENT_INFO_PATH: &str = "/cgi-bin/mmlistenappsvr/listencommentinfo";
/// CGI ID for `listensync`.
pub const TING_SYNC_CGI: u16 = 10541;
/// Short-link route for `listensync`.
pub const TING_SYNC_PATH: &str = "/cgi-bin/mmlistenappsvr/listensync";
/// CGI ID for `listennewsync`.
pub const TING_NEW_SYNC_CGI: u16 = 23111;
/// Short-link route for `listennewsync`.
pub const TING_NEW_SYNC_PATH: &str = "/cgi-bin/mmlistenappsvr/listennewsync";
/// CGI ID for `listengetuserconfig`.
pub const TING_GET_USER_CONFIG_CGI: u16 = 7324;
/// Short-link route for `listengetuserconfig`.
pub const TING_GET_USER_CONFIG_PATH: &str = "/cgi-bin/mmlistenappsvr/listengetuserconfig";
/// CGI ID for `listenreplaceuserconfig`.
pub const TING_REPLACE_USER_CONFIG_CGI: u16 = 7183;
/// Short-link route for `listenreplaceuserconfig`.
pub const TING_REPLACE_USER_CONFIG_PATH: &str = "/cgi-bin/mmlistenappsvr/listenreplaceuserconfig";
/// CGI ID for `bizlistenaudioinit`.
pub const BIZ_LISTEN_AUDIO_INIT_CGI: u16 = 23050;
/// Short-link route for `bizlistenaudioinit`.
pub const BIZ_LISTEN_AUDIO_INIT_PATH: &str = "/cgi-bin/mmbizlistenappsvr/bizlistenaudioinit";
/// CGI ID for `bizlistengetasrparagraph`.
pub const BIZ_LISTEN_ASR_CGI: u16 = 27343;
/// Short-link route for `bizlistengetasrparagraph`.
pub const BIZ_LISTEN_ASR_PATH: &str = "/cgi-bin/mmbizlistenappsvr/bizlistengetasrparagraph";

pub(crate) fn boolean(tag: u32, value: bool) -> Vec<u8> {
    p::uint(tag, u64::from(value))
}

pub(crate) fn opt_bytes(fields: &[p::Field], tag: u32) -> Result<Option<&[u8]>> {
    p::optional_data(fields, tag)
}

pub(crate) fn opt_str(fields: &[p::Field], tag: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, tag)?.map(|b| String::from_utf8_lossy(b).into_owned()))
}

pub(crate) fn opt_u64(fields: &[p::Field], tag: u32) -> Result<Option<u64>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        None => Ok(None),
        _ => bail!("Invalid varint field {tag}"),
    }
}

pub(crate) fn opt_u32(fields: &[p::Field], tag: u32) -> Result<Option<u32>> {
    Ok(opt_u64(fields, tag)?.and_then(|v| u32::try_from(v).ok()))
}

pub(crate) fn repeated_bytes(fields: &[p::Field], tag: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter(|f| f.number == tag)
        .filter_map(|f| match &f.value {
            p::Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

pub(crate) fn non_empty_http_url(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
}

pub(crate) fn first_non_empty_url<I: IntoIterator<Item = Option<String>>>(
    candidates: I,
) -> Option<String> {
    candidates.into_iter().find_map(non_empty_http_url)
}
