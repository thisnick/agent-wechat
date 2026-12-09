//! Moments: reading the account's feed (CGI 211 `mmsnstimeline`), one
//! person's album (CGI 212 `mmsnsuserpage`) and one post (CGI 210
//! `mmsnsobjectdetail`), the post protobufs they carry, and downloading a
//! post's photos and videos from the Moments CDN; the Moments sync (CGI 214
//! `mmsnssync`) and the notices it carries; liking and commenting (CGI 213
//! `mmsnscomment`), unliking and deleting a comment (CGI 218
//! `mmsnsobjectop`).
//!
//! Field numbers and request values follow the official Linux 4.1.13.26
//! client. A post's text, media and share card are in its XML
//! ([`SnsObject::object_desc`]), returned as received; `wechat-profile`'s `sns`
//! module reads it and stores posts in the official `sns.db`.
//!
//! The account methods are on [`NativeClient`](crate::NativeClient):
//! `moments_timeline`, `moments_user_page`, `moments_object_detail`,
//! `moments_sync`, `moments_comment` and `moments_object_op`.
#[path = "moments_actions.rs"]
mod actions;
#[path = "moments_media.rs"]
mod media;
#[path = "moments_object.rs"]
mod object;
#[path = "moments_pages.rs"]
mod pages;
#[path = "moments_sync.rs"]
mod sync;
#[cfg(test)]
#[path = "moments_sync_tests.rs"]
mod sync_tests;
#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;

pub use actions::*;
pub use media::*;
pub use object::{
    SnsCommentImageInfo, SnsCommentInfo, SnsEmojiInfo, SnsObject, SnsPreDownloadInfo,
    MAX_INTERACTIONS, MAX_OBJECT_DESC_BYTES,
};
pub use pages::*;
pub use sync::*;
