//! Which files of a stored post's media the official Linux 4.1.13.26 client
//! downloads, by the cell it shows the post in.
//!
//! Its share card cell shows the first media item's thumbnail (`<thumb>`, or
//! `<url>` when the item has no `<thumb>`) in the feed, a post's detail, an
//! album and the notices, and never requests the full file. An Official
//! Account photo post, a type-3 post with its own cell, downloads the full
//! file after the thumbnail. Every other cell is left as it is.
use super::post::read_item;
use super::sns_xml::{as_i32, as_u32, Src};
use super::{MomentPost, MOMENT_CONTENT_LINK};

/// `ContentObject` types the official client shows in its share card cell:
/// links (3, unless an Official Account photo post), songs (4 and 42), video
/// links (5), other shared pages (6), notes (26), Mini Programs (30) and
/// LiteApps (41).
const CARD_CELL_TYPES: &[u32] = &[MOMENT_CONTENT_LINK, 4, 5, 6, 26, 30, 41, 42];
/// `<mmreadershare><itemshowtype>` of an Official Account photo post.
const READER_SHARE_PHOTOS: u32 = 8;

/// Which files of a stored post's media the official client downloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MomentMediaFiles {
    /// The thumbnail and the full photo or video.
    All,
    /// The thumbnail only: a share card's media, whose full file (`<url>`)
    /// the official client never requests. WeChat's servers may refuse it.
    ThumbnailOnly,
}

impl MomentMediaFiles {
    /// For a parsed post, or `None` when that depends on stored elements
    /// [`MomentPost`] does not hold: a type-3 post with at least two media
    /// items may be an Official Account photo post.
    pub(super) fn of_post(post: &MomentPost) -> Option<Self> {
        if !CARD_CELL_TYPES.contains(&post.content_type) {
            return Some(Self::All);
        }
        if post.content_type == MOMENT_CONTENT_LINK && post.media.len() >= 2 {
            return None;
        }
        Some(Self::ThumbnailOnly)
    }

    /// Read from a stored `<SnsDataItem>` (or a bare `<TimelineObject>`).
    pub(super) fn parse(content: &str) -> crate::Result<Self> {
        read_item(content, |t, _| Self::read(t))
    }

    fn read(t: Src<'_, '_>) -> Self {
        let c = t.child("ContentObject");
        let content_type = as_u32(c.either("contentStyle", "type").text());
        if !CARD_CELL_TYPES.contains(&content_type)
            || (content_type == MOMENT_CONTENT_LINK && reader_share_photos(c))
        {
            Self::All
        } else {
            Self::ThumbnailOnly
        }
    }
}

/// Whether a type-3 post's `ContentObject` is an Official Account photo
/// post, as the official client tells it apart: `<mmreadershare>` with
/// `itemshowtype` 8 and a nonzero `piccount`, and a second media item with a
/// width, a height and a size.
fn reader_share_photos(c: Src<'_, '_>) -> bool {
    let share = c.child("mmreadershare");
    let second = c.child("mediaList").children("media").nth(1);
    share.present()
        && as_u32(share.str("itemshowtype")) == READER_SHARE_PHOTOS
        && as_u32(share.str("piccount")) != 0
        && second.is_some_and(|m| {
            let size = m.child("size");
            as_u32(size.attr("width")) != 0
                && as_u32(size.attr("height")) != 0
                && as_i32(size.attr("totalSize")) > 0
        })
}
