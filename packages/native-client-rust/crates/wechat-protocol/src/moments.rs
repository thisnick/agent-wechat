//! Moments: reading the account's feed (CGI 211 `mmsnstimeline`), one
//! person's album (CGI 212 `mmsnsuserpage`) and one post (CGI 210
//! `mmsnsobjectdetail`), the post protobufs they carry, and downloading a
//! post's photos and videos from the Moments CDN; the Moments sync (CGI 214
//! `mmsnssync`) and the notices it carries; liking and commenting (CGI 213
//! `mmsnscomment`), unliking, deleting a comment and deleting this account's
//! own post (CGI 218 `mmsnsobjectop`); pinning one of its posts (CGI 11969
//! `mmsnsstickyontop`) and reading a person's pinned posts (CGI 7678
//! `mmsnstoplist`); uploading a post's photos and video and posting
//! (CGI 209 `mmsnspost`).
//!
//! Field numbers and request values follow the official Linux 4.1.13.26
//! client. A post's text, media and share card are in its XML
//! ([`SnsObject::object_desc`]), returned as received; `wechat-profile`'s `sns`
//! module reads it and stores posts in the official `sns.db`.
//!
//! The account methods are on [`NativeClient`](crate::NativeClient):
//! `moments_timeline`, `moments_user_page`, `moments_object_detail`,
//! `moments_sync`, `moments_comment`, `moments_post`, `moments_object_op`,
//! `moments_pin` and `moments_pinned`.
#[path = "moments_actions.rs"]
mod actions;
#[path = "moments_media.rs"]
mod media;
#[path = "moments_object.rs"]
mod object;
#[path = "moments_pages.rs"]
mod pages;
#[path = "moments_pins.rs"]
mod pins;
#[cfg(test)]
#[path = "moments_pins_tests.rs"]
mod pins_tests;
#[path = "moments_post.rs"]
mod post;
#[cfg(test)]
#[path = "moments_post_tests.rs"]
mod post_tests;
#[path = "moments_sync.rs"]
mod sync;
#[cfg(test)]
#[path = "moments_sync_tests.rs"]
mod sync_tests;
#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;

pub use crate::media::sns_upload::*;
pub use actions::*;
pub use media::*;
pub use object::{
    SnsCommentImageInfo, SnsCommentInfo, SnsEmojiInfo, SnsObject, SnsPreDownloadInfo,
    MAX_INTERACTIONS, MAX_OBJECT_DESC_BYTES,
};
pub use pages::*;
pub use pins::*;
pub use post::*;
pub use sync::*;
