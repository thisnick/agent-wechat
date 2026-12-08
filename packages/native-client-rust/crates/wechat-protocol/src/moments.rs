//! Moments reads: the account's feed (CGI 211 `mmsnstimeline`), one person's
//! album (CGI 212 `mmsnsuserpage`) and one post (CGI 210
//! `mmsnsobjectdetail`), the post protobufs they carry, and downloading a
//! post's photos and videos from the Moments CDN.
//!
//! Field numbers and request values follow the official Linux 4.1.13.26
//! client. A post's text, media and share card are in its XML
//! ([`SnsObject::object_desc`]), returned as received; `wechat-profile`'s `sns`
//! module reads it and stores posts in the official `sns.db`.
//!
//! The account methods are on [`NativeClient`](crate::NativeClient):
//! `moments_timeline`, `moments_user_page` and `moments_object_detail`.
#[path = "moments_cdn_config.rs"]
mod cdn_config;
#[path = "moments_media.rs"]
mod media;
#[path = "moments_object.rs"]
mod object;
#[path = "moments_pages.rs"]
mod pages;
#[path = "moments_report.rs"]
mod report;
#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
#[path = "moments_upload.rs"]
mod upload;
#[path = "moments_upload_crypto.rs"]
mod upload_crypto;

pub use cdn_config::*;
pub use media::*;
pub use object::{
    SnsCommentImageInfo, SnsCommentInfo, SnsEmojiInfo, SnsObject, SnsPreDownloadInfo,
    MAX_INTERACTIONS, MAX_OBJECT_DESC_BYTES,
};
pub use pages::*;
pub use report::*;
pub use upload::*;
