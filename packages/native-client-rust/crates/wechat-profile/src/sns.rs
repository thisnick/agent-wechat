//! Moments in the official `sns/sns.db` and the profile's Moments media cache,
//! as the official Linux 4.1.13.26 client stores them.
//!
//! - `SnsTimeLine` holds one row per post: the post ID as a signed 64-bit
//!   integer, the author, the post as `<SnsDataItem>` XML (a rebuilt
//!   `<TimelineObject>` and a `<LocalExtraInfo>`, see [`stage_moment`]) and a
//!   two-byte `pack_info_buf`.
//! - `SnsMainTimeLineBreakFlag` lists the feed's posts and
//!   `SnsUserTimeLineBreakFlagV2` each album's, with the ID split into its
//!   unsigned high and low 32 bits so SQLite can order IDs above 2^63, and a
//!   break flag: 1 when older posts below that row have not been read.
//! - Photos are cached as V2 `.dat` files encrypted with the account's image
//!   key, videos as plain MP4 files (see [`moment_media_path`]).
//! - A post this account published keeps its `<publish_data>` in
//!   `SnsPendingDraftDeletionTable` (see [`apply_moment_published`]), and
//!   deleting it removes its feed row (see [`apply_moment_deleted`]).
//! - A post's `isTop` says whether its author pinned it, and
//!   `SnsUserTimeLineBreakFlagV2` rows named `<author>_user_top` list an
//!   album's pinned posts (see [`apply_pinned_moments`]).
//! - A Moments sync reply writes the feed's red-dot row, the interaction
//!   notices and the muted posts (see [`apply_moments_sync`]); a like,
//!   comment, unlike or comment deletion rewrites the post's row (see
//!   [`stage_moment_edit`]).
use crate::{ProfileError, Result};

#[cfg(test)]
#[path = "sns_post_cards_tests.rs"]
mod card_tests;
#[cfg(test)]
#[path = "sns_channels_tests.rs"]
mod channels_tests;
#[path = "sns_db.rs"]
mod db;
#[path = "sns_feed_status.rs"]
mod feed_status;
#[cfg(test)]
#[path = "sns_feed_status_tests.rs"]
mod feed_status_tests;
#[path = "sns_media.rs"]
mod media;
#[path = "sns_media_files.rs"]
mod media_files;
#[cfg(test)]
#[path = "sns_media_files_tests.rs"]
mod media_files_tests;
#[path = "sns_model.rs"]
mod model;
#[cfg(test)]
#[path = "sns_notices_tests.rs"]
mod notice_tests;
#[path = "sns_notices.rs"]
mod notices;
#[path = "sns_pins.rs"]
mod pins;
#[cfg(test)]
#[path = "sns_pins_tests.rs"]
mod pins_tests;
#[path = "sns_post.rs"]
mod post;
#[path = "sns_post_cards.rs"]
mod post_cards;
#[path = "sns_post_channels.rs"]
mod post_channels;
#[path = "sns_publish.rs"]
mod publish;
#[cfg(test)]
#[path = "sns_publish_tests.rs"]
mod publish_tests;
#[path = "sns_reader.rs"]
mod reader;
#[path = "sns_xml.rs"]
mod sns_xml;
#[path = "sns_sync.rs"]
mod sync;
#[cfg(test)]
#[path = "sns_sync_tests.rs"]
mod sync_tests;
#[cfg(test)]
#[path = "sns_tests.rs"]
mod tests;
#[path = "sns_timeline_xml.rs"]
mod timeline_xml;

pub use db::*;
pub use feed_status::*;
pub use media::*;
pub use media_files::*;
pub use model::*;
pub use notices::*;
pub use pins::*;
pub use post::*;
pub use post_cards::*;
pub use post_channels::*;
pub use publish::*;
pub use reader::*;
pub use sync::*;

use sns_xml::{Src, Xml};
use timeline_xml::{write_timeline, TimelineOverlay};

/// Largest `SnsTimeLine.content` read or written.
pub const MAX_MOMENT_CONTENT_BYTES: usize = 1024 * 1024;

/// One `SnsTimeLine` row prepared from a server post object.
#[derive(Clone, PartialEq, Eq)]
pub struct StagedMoment {
    /// Post ID.
    pub tid: u64,
    /// The `user_name` column: the post XML's author.
    pub user_name: String,
    /// The `content` column, or `None` for an object the server marked
    /// unchanged, whose stored row is kept as it is.
    pub content: Option<String>,
}

/// The `<TimelineObject>` and, for a stored row, `<LocalExtraInfo>` of a
/// document whose root is `<SnsDataItem>` or a bare `<TimelineObject>`.
fn split_item<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Result<(Src<'a, 'i>, Src<'a, 'i>)> {
    let root = doc.root_element();
    if root.has_tag_name("TimelineObject") {
        return Ok((Src(Some(root)), Src(None)));
    }
    if !root.has_tag_name("SnsDataItem") {
        return Err(ProfileError::InvalidMetadata);
    }
    let root = Src(Some(root));
    let timeline = root.child("TimelineObject");
    if !timeline.present() {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok((timeline, root.child("LocalExtraInfo")))
}

/// Write a row. `controls` says placeholders in the `<TimelineObject>` text
/// stand for control characters, and `extra_controls` the same for
/// `<LocalExtraInfo>` (see [`sns_xml::parseable`]).
fn write_item(
    t: Src<'_, '_>,
    overlay: &TimelineOverlay,
    extra: &MomentLocalExtra,
    controls: bool,
    extra_controls: bool,
) -> String {
    let mut x = Xml {
        controls,
        ..Xml::default()
    };
    x.open("SnsDataItem");
    write_timeline(&mut x, t, overlay);
    x.controls = extra_controls;
    extra.write(&mut x);
    x.close("SnsDataItem");
    x.out
}

/// Prepare the `SnsTimeLine` row the official client writes for a server post
/// object: the post XML is parsed and written again with the object's ID,
/// creation time, pinned and top-guide values and (for a video) pre-download
/// hints, and `<LocalExtraInfo>` is built from the object's likes, comments,
/// tagged friends, visibility lists and flags. `is_bidirectional_fan` is
/// whether the author and this account are friends of each other, which the
/// official client fills in from its contacts.
///
/// An object marked unchanged gives a row with no content. Post XML that is
/// not `<TimelineObject>` or `<SnsDataItem>` is refused.
pub fn stage_moment(object: &MomentObject, is_bidirectional_fan: bool) -> Result<StagedMoment> {
    if object.id == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    if object.no_change != 0 {
        return Ok(StagedMoment {
            tid: object.id,
            user_name: String::new(),
            content: None,
        });
    }
    if object.object_desc.len() > MAX_MOMENT_CONTENT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    // The post XML need not be UTF-8 on the wire; invalid sequences read as
    // U+FFFD, as the protocol's string fields do. A reference to a control
    // character, which pugixml reads, is written back as pugixml writes it.
    let text = String::from_utf8_lossy(&object.object_desc);
    let (text, controls) = sns_xml::parseable(&text, true);
    let doc = roxmltree::Document::parse(&text).map_err(|_| ProfileError::InvalidMetadata)?;
    let (timeline, _) = split_item(&doc)?;
    let overlay = TimelineOverlay {
        id: object.id,
        create_time: object.create_time,
        is_top: object.is_top != 0,
        guide_top: object.guide_top,
        predownload: object.predownload.clone().unwrap_or_default(),
    };
    let extra = MomentLocalExtra::from_object(object, is_bidirectional_fan);
    // `<LocalExtraInfo>` is built from the object's own fields, which hold
    // no placeholders.
    let content = write_item(timeline, &overlay, &extra, controls, false);
    if content.len() > MAX_MOMENT_CONTENT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    let user_name = timeline.str("username");
    Ok(StagedMoment {
        tid: object.id,
        user_name: if controls {
            sns_xml::with_controls(user_name)
        } else {
            user_name.to_owned()
        },
        content: Some(content),
    })
}

/// A change to a stored post's likes or comments after an unlike or a
/// comment deletion the server accepted. Its reply carries no post, so the
/// official client removes the entry from the post it holds and writes the
/// row again; `like_flag` is left as it is (it stays set after an unlike).
#[derive(Clone, PartialEq, Eq)]
pub enum MomentEdit {
    /// Remove every like by this WeChat ID.
    RemoveLike(String),
    /// Remove the comment with these IDs, matched as a deleted comment's
    /// notices are: by the 64-bit ID when it is nonzero, otherwise by the
    /// 32-bit ID among comments without a 64-bit one. With neither, nothing is
    /// removed. Nothing marks it deleted: the entry is gone.
    RemoveComment {
        /// 32-bit comment ID.
        comment_id: i32,
        /// 64-bit comment ID, or 0.
        comment_64id: u64,
    },
}

/// Prepare a stored row again with `edit` applied, as the official client
/// writes a row it already holds: the stored `<TimelineObject>` and
/// `<LocalExtraInfo>` are read and written again with the official rules.
/// `None` when the edit removes nothing, so the row is left as it is; a bare
/// `<TimelineObject>` row, which the reader reads without likes or comments,
/// is always left as it is. Content that is neither is refused.
pub fn stage_moment_edit(content: &str, edit: &MomentEdit) -> Result<Option<StagedMoment>> {
    restage(content, |_, extra| {
        let before = (extra.likes.len(), extra.comments.len());
        match edit {
            MomentEdit::RemoveLike(username) => extra.likes.retain(|l| &l.username != username),
            MomentEdit::RemoveComment {
                comment_id,
                comment_64id,
            } => extra.comments.retain(|c| {
                let named = if *comment_64id != 0 {
                    c.comment_64id == *comment_64id
                } else {
                    *comment_id != 0 && c.comment_64id == 0 && c.comment_id == *comment_id
                };
                !named
            }),
        }
        before != (extra.likes.len(), extra.comments.len())
    })
}

/// Write a stored row again with `edit` applied to the values its
/// `<TimelineObject>` overrides and to its `<LocalExtraInfo>`; `None` when
/// `edit` reports no change.
fn restage(
    content: &str,
    edit: impl FnOnce(&mut TimelineOverlay, &mut MomentLocalExtra) -> bool,
) -> Result<Option<StagedMoment>> {
    if content.len() > MAX_MOMENT_CONTENT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    let (content, controls) = sns_xml::parseable(content, true);
    let doc = roxmltree::Document::parse(&content).map_err(|_| ProfileError::InvalidMetadata)?;
    let (timeline, local) = split_item(&doc)?;
    let mut overlay = TimelineOverlay::from_stored(timeline);
    if overlay.id == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut extra = MomentLocalExtra::parse(local);
    if !edit(&mut overlay, &mut extra) {
        return Ok(None);
    }
    let written = write_item(timeline, &overlay, &extra, controls, controls);
    if written.len() > MAX_MOMENT_CONTENT_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    let user_name = timeline.str("username");
    Ok(Some(StagedMoment {
        tid: overlay.id,
        user_name: if controls {
            sns_xml::with_controls(user_name)
        } else {
            user_name.to_owned()
        },
        content: Some(written),
    }))
}

/// Write a stored row again from its own values, as the official client does
/// when it rewrites a row it already holds.
#[cfg(test)]
fn restage_stored(content: &str) -> Result<String> {
    Ok(restage(content, |_, _| true)?
        .and_then(|row| row.content)
        .unwrap_or_default())
}
