//! What the official Linux 4.1.13.26 client writes to `sns/sns.db` when it
//! publishes or deletes its own post, besides refreshing the feed.
//!
//! - After a post is accepted it keeps the post's `<publish_data>` (the
//!   composer's record of it) in `SnsPendingDraftDeletionTable` with status 3
//!   and the new post ID, for "re-edit" after deleting a post shortly after
//!   publishing it. Its in-flight record (`SnsPublishTask`) and drafts
//!   (`SnsDraft`) belong to its composer and are not written here.
//! - After its own post is deleted on the server it removes the post's feed
//!   row (`SnsMainTimeLineBreakFlag`), moving a gap marker on that row to the
//!   next newer row. See [`apply_moment_deleted`] for the one difference here.
use super::db::{compare, open, tid_parts};
use super::sns_xml::{Attributes, Xml};
use crate::{KeyFile, ProfileError, ProfileLocation, Result, WriteOptions};
use rusqlite::{params, Connection, OptionalExtension};

/// `status` of a published post's row in `SnsPendingDraftDeletionTable`.
pub const MOMENT_PUBLISHED_STATUS: i64 = 3;
const PENDING_DELETION: &str = "SnsPendingDraftDeletionTable";
const MAX_PUBLISH_DATA_BYTES: usize = 1024 * 1024;

/// One uploaded photo or video as `<publish_data>` lists it
/// (`<upload_media>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MomentPublishedMedia {
    /// `<type>`: 2 for a photo, 6 for a video.
    pub kind: u32,
    /// `<client_id>`, the upload's own ID.
    pub client_id: String,
    /// Width in pixels of the uploaded file.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Lowercase hex MD5 of the uploaded file.
    pub md5: String,
    /// The upload's file address (`<buffer_url>`).
    pub buffer_url: String,
    /// The upload's thumbnail address (`<thumb_url_list><thumb_url>`).
    pub thumb_url: String,
}

/// Who may see a post, as `<publish_data>` records it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MomentPrivacy {
    /// `privacyType` 1, the composer's default.
    #[default]
    Everyone,
    /// `privacyType` 2.
    OnlyMe,
    /// `privacyType` 3 with the users and contact tags.
    VisibleTo {
        /// WeChat IDs.
        users: Vec<String>,
        /// Contact tag IDs.
        tags: Vec<u32>,
    },
    /// `privacyType` 4 with the users and contact tags.
    HiddenFrom {
        /// WeChat IDs.
        users: Vec<String>,
        /// Contact tag IDs.
        tags: Vec<u32>,
    },
}

impl MomentPrivacy {
    fn parts(&self) -> (u32, &[String], &[u32]) {
        match self {
            Self::Everyone => (1, &[], &[]),
            Self::OnlyMe => (2, &[], &[]),
            Self::VisibleTo { users, tags } => (3, users, tags),
            Self::HiddenFrom { users, tags } => (4, users, tags),
        }
    }
}

/// A post this account published, as its `<publish_data>` records it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MomentPublished {
    /// The new post's ID.
    pub tid: u64,
    /// `<type>`: the post XML's content style (2 text, 1 photos, 15 video).
    pub content_style: u32,
    /// `<ui_type>`: 1 for the text composer, 0 for photos and video.
    pub ui_type: u32,
    /// `<create_time>` in Unix seconds, as the post request gave it.
    pub create_time: u32,
    /// The post's client ID.
    pub client_id: String,
    /// The post text.
    pub text: String,
    /// The uploaded photos or video.
    pub media: Vec<MomentPublishedMedia>,
    /// Who may see the post.
    pub privacy: MomentPrivacy,
    /// WeChat IDs the post mentions.
    pub mentions: Vec<String>,
}

fn ids(x: &mut Xml, tag: &str, values: &[String]) {
    if values.is_empty() {
        x.empty(tag);
        return;
    }
    x.open(tag);
    for value in values {
        x.text("id", value);
    }
    x.close(tag);
}

fn write_media(x: &mut Xml, media: &MomentPublishedMedia) {
    x.open("upload_media");
    x.number("type", media.kind);
    x.text("client_id", &media.client_id);
    // The official client names its composer's staging files here; it deletes
    // them right after the post. This daemon has no such files.
    x.text("local_data_url", "");
    x.text("local_thumb_url", "");
    x.text("local_src_url", "");
    x.number("img_width", media.width);
    x.number("img_height", media.height);
    x.number("duration", 0);
    x.text("md5", &media.md5);
    let mut url = Attributes::default();
    url.add("type", 1).add("key", 0).add("enc_idx", 0);
    x.element("buffer_url", &url, Some(&media.buffer_url));
    x.open("thumb_url_list");
    x.element("thumb_url", &url, Some(&media.thumb_url));
    x.close("thumb_url_list");
    x.text("is_finished", "true");
    x.close("upload_media");
}

/// The `<publish_data>` the official client stores for a published post: its
/// elements in that client's order, empty ones as it writes them.
pub fn stage_publish_data(post: &MomentPublished) -> Result<String> {
    let mut x = Xml::default();
    x.open("publish_data");
    x.number("type", post.content_style);
    x.number("ui_type", post.ui_type);
    x.number("create_time", post.create_time);
    x.text("client_id", &post.client_id);
    x.text("content_desc", &post.text);
    x.number("content_desc_show_type", 0);
    x.number("content_desc_scene", 0);
    x.number("content_attribute_bitset_flag", 0);
    for tag in [
        "source_username",
        "source_nickname",
        "title",
        "link_url",
        "chatbot_source_path",
    ] {
        x.text(tag, "");
    }
    x.empty("content_obj");
    x.empty("app_msg_share_info");
    if post.media.is_empty() {
        x.empty("upload_media_list");
    } else {
        x.open("upload_media_list");
        for media in &post.media {
            write_media(&mut x, media);
        }
        x.close("upload_media_list");
    }
    let (kind, users, tags) = post.privacy.parts();
    x.number("privacyType", kind);
    ids(&mut x, "privacyUserNameList", users);
    let tags: Vec<String> = tags.iter().map(u32::to_string).collect();
    ids(&mut x, "privacyTagList", &tags);
    ids(&mut x, "withUserNameList", &post.mentions);
    x.close("publish_data");
    if x.out.len() > MAX_PUBLISH_DATA_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(x.out)
}

/// The inspected layout of `SnsPendingDraftDeletionTable`.
const PENDING_COLUMNS: &[(&str, &str, i64)] = &[
    ("local_id", "INTEGER", 1),
    ("create_time", "INTEGER", 0),
    ("ui_type", "INTEGER", 0),
    ("content", "TEXT", 0),
    ("client_id", "TEXT", 0),
    ("status", "INTEGER", 0),
    ("tid", "TEXT", 0),
];

fn check_pending_table(db: &Connection) -> Result<()> {
    let table = crate::schema::inspect_named_table(db, PENDING_DELETION)?
        .ok_or_else(|| ProfileError::UnsupportedSchema(super::db::SNS_DATABASE.into()))?;
    let same = table.columns.len() == PENDING_COLUMNS.len()
        && table.triggers.is_empty()
        && table.columns.iter().zip(PENDING_COLUMNS).all(|(c, e)| {
            c.name == e.0
                && c.declared_type.eq_ignore_ascii_case(e.1)
                && c.primary_key_position == e.2
                && !c.not_null
                && c.hidden == 0
                && c.default_sql.is_none()
        });
    if same {
        Ok(())
    } else {
        Err(ProfileError::UnsupportedSchema(
            super::db::SNS_DATABASE.into(),
        ))
    }
}

/// Keep a published post's `<publish_data>` in `SnsPendingDraftDeletionTable`
/// (status 3, the post ID as decimal text), as the official client does once
/// the post is accepted. A row with the same client ID and post ID is kept
/// as it is, so a repeat writes nothing. The official client removes these
/// rows itself after its re-edit window; this daemon leaves them.
///
/// Writes `sns/sns.db` in one transaction. Requires exclusive ownership and a
/// durable intent.
pub fn apply_moment_published(
    location: &ProfileLocation,
    keys: &KeyFile,
    post: &MomentPublished,
    options: &WriteOptions,
) -> Result<()> {
    if post.tid == 0 || post.client_id.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    let content = stage_publish_data(post)?;
    let mut db = open(location, keys, options)?;
    check_pending_table(&db)?;
    let tx = db.transaction()?;
    let tid = post.tid.to_string();
    let present: Option<i64> = tx
        .query_row(
            "SELECT local_id FROM SnsPendingDraftDeletionTable WHERE client_id=?1 AND tid=?2 LIMIT 1",
            params![post.client_id, tid],
            |r| r.get(0),
        )
        .optional()?;
    if present.is_none() {
        tx.execute(
            "INSERT INTO SnsPendingDraftDeletionTable(create_time,ui_type,content,client_id,status,tid)\
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                post.create_time,
                post.ui_type,
                content,
                post.client_id,
                MOMENT_PUBLISHED_STATUS,
                tid
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Record that this account's own post was deleted on the server, as the
/// official client does: its `SnsMainTimeLineBreakFlag` row is removed, and
/// when that row marked a gap (break flag 1) the next newer listed row takes
/// the mark, so the gap below it is not lost. Album rows are left to the
/// caller's album refresh, as the official client leaves them.
///
/// One difference: the post's `SnsTimeLine` row is removed too. The official
/// client keeps it until a later page that spans it drops it, and never
/// shows it meanwhile because its readers start from the break-flag tables;
/// this library also reads single posts by ID, which would still find it.
///
/// The official query for the newer row has no ordering; the nearest newer
/// row by unsigned ID is taken here, which is the row the moved gap belongs
/// to. Writes `sns/sns.db` in one transaction and is safe to repeat. Requires
/// exclusive ownership and a durable intent.
pub fn apply_moment_deleted(
    location: &ProfileLocation,
    keys: &KeyFile,
    tid: u64,
    options: &WriteOptions,
) -> Result<()> {
    if tid == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let (signed, high, low) = tid_parts(tid);
    let mut db = open(location, keys, options)?;
    let tx = db.transaction()?;
    let flag: Option<Option<i64>> = tx
        .query_row(
            "SELECT break_flag FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2 LIMIT 1",
            params![high, low],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(flag) = flag {
        if flag == Some(1) {
            let newer: Option<(i64, i64)> = tx
                .query_row(
                    &format!(
                        "SELECT tid_heigh_bit,tid_low_bit FROM SnsMainTimeLineBreakFlag WHERE {} \
                         ORDER BY tid_heigh_bit ASC,tid_low_bit ASC LIMIT 1",
                        compare(">", 1, 2)
                    ),
                    params![high, low],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((newer_high, newer_low)) = newer {
                tx.execute(
                    "UPDATE SnsMainTimeLineBreakFlag SET break_flag=1 WHERE tid_heigh_bit=?1 AND tid_low_bit=?2",
                    params![newer_high, newer_low],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM SnsMainTimeLineBreakFlag WHERE tid_heigh_bit=?1 AND tid_low_bit=?2",
            params![high, low],
        )?;
    }
    tx.execute("DELETE FROM SnsTimeLine WHERE tid=?1", [signed])?;
    tx.commit()?;
    Ok(())
}
