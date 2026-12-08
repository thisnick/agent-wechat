//! Moments posts in the shapes this crate reads and writes: the server's post
//! object as input, the `<LocalExtraInfo>` part of a stored row, and a read
//! model of a stored row for callers.
use super::sns_xml::{as_bool, as_i32, as_u32, as_u64, Src, Xml};

/// A Moments post as the server returns it (`micromsg.SnsObject`), with the
/// field meanings of the official Linux 4.1.13.26 client. The caller copies
/// each field from its protocol decoder; [`stage_moment`](crate::stage_moment)
/// applies the client's rules for turning it into a stored row.
#[derive(Clone, Default)]
pub struct MomentObject {
    /// Post ID (field 1).
    pub id: u64,
    /// Author's display name (field 3).
    pub nickname: String,
    /// Creation time in Unix seconds (field 4).
    pub create_time: u32,
    /// Post XML (`<TimelineObject>`) from the `ObjectDesc` buffer (field 5).
    pub object_desc: Vec<u8>,
    /// Like flag (field 6).
    pub like_flag: u32,
    /// Likes (field 9).
    pub likes: Vec<MomentObjectComment>,
    /// Comments (field 12).
    pub comments: Vec<MomentObjectComment>,
    /// Tagged friends (field 15).
    pub with_users: Vec<MomentObjectComment>,
    /// Extension flags (field 16).
    pub ext_flag: u32,
    /// Nonzero when the post is unchanged since it was last stored (field 17).
    pub no_change: u32,
    /// Shared-group IDs (field 19).
    pub group_ids: Vec<u64>,
    /// Nonzero for a plain-text post (field 20).
    pub is_not_rich_text: u32,
    /// Users the post is hidden from (field 24).
    pub black_list: Vec<String>,
    /// Users the post is shown to (field 27).
    pub group_users: Vec<String>,
    /// Pre-download hints (field 30): percent, network type and ranges.
    pub predownload: Option<(u32, u32, String)>,
    /// Contact tags the post is hidden from (field 43).
    pub black_contact_tags: Vec<u32>,
    /// Contact tags the post is shown to (field 45).
    pub group_contact_tags: Vec<u32>,
    /// Field 51.
    pub guide_top: u32,
    /// Field 52.
    pub is_top: u32,
}

/// One like, comment or tagged friend as the server returns it
/// (`micromsg.SnsCommentInfo`).
#[derive(Clone, Default)]
pub struct MomentObjectComment {
    /// Field 1.
    pub username: String,
    /// Field 2.
    pub nickname: String,
    /// Field 3.
    pub source: u32,
    /// Field 4: 1 like, 2 comment, 3 tagged friend.
    pub kind: u32,
    /// Field 5.
    pub content: String,
    /// Field 6.
    pub create_time: u32,
    /// Field 7.
    pub comment_id: i32,
    /// Field 8.
    pub reply_comment_id: i32,
    /// Field 9.
    pub reply_username: String,
    /// Field 10.
    pub is_not_rich_text: u32,
    /// Field 11.
    pub reply_comment_id2: u64,
    /// Field 12.
    pub comment_id2: u64,
    /// Field 13.
    pub delete_flag: u32,
    /// Field 14.
    pub comment_flag: u32,
    /// Field 15.
    pub emojis: Vec<MomentObjectEmoji>,
    /// Field 16.
    pub emoji_count: u32,
    /// Field 19.
    pub content_type: i32,
    /// Field 20.
    pub image_count: u32,
    /// Field 21.
    pub images: Vec<MomentCommentImage>,
}

/// A sticker in a comment as the server returns it (`micromsg.SnsEmojiInfo`).
#[derive(Clone, Default)]
pub struct MomentObjectEmoji {
    /// Field 1.
    pub md5: String,
    /// Field 2: the sticker details buffer, a protobuf.
    pub info: Vec<u8>,
    /// Field 3.
    pub width: i32,
    /// Field 4.
    pub height: i32,
    /// Field 5.
    pub size: i32,
    /// Field 6.
    pub desc: String,
    /// Field 7.
    pub ret: i32,
    /// Field 8.
    pub expired_time: u32,
}

/// A photo in a comment, as both the server and `<imageinfo>` carry it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentCommentImage {
    /// Photo address.
    pub url: String,
    /// Photo token.
    pub token: String,
    /// Photo key.
    pub key: String,
    /// Photo encryption index.
    pub enc_idx: String,
    /// Thumbnail address.
    pub thumb_url: String,
    /// Thumbnail token.
    pub thumb_url_token: String,
    /// Thumbnail key.
    pub thumb_key: String,
    /// Thumbnail encryption index.
    pub thumb_enc_idx: String,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// Height percentage.
    pub height_percentage: u32,
    /// File size.
    pub file_size: u32,
    /// Minimum area.
    pub min_area: u32,
    /// Media ID.
    pub media_id: String,
    /// MD5.
    pub md5: String,
}

/// A sticker in a stored comment (`<emojiinfo>`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentCommentEmoji {
    /// Sticker MD5.
    pub md5: String,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
    /// Size in bytes.
    pub size: i32,
    /// Description.
    pub desc: String,
    /// Result code.
    pub ret: i32,
    /// Expiry time.
    pub expired_time: u32,
    /// Download details (`<sns_emoji_data>`).
    pub data: MomentEmojiData,
}

/// A comment sticker's download details (`<sns_emoji_data>`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentEmojiData {
    /// Sticker address.
    pub url: String,
    /// Thumbnail address.
    pub thumb_url: String,
    /// Designer ID.
    pub designer_id: String,
    /// Encrypted sticker address.
    pub encrypt_url: String,
    /// AES key of the encrypted sticker.
    pub aes_key: String,
    /// Sticker pack ID.
    pub product_id: String,
    /// External address.
    pub extern_url: String,
    /// External MD5.
    pub extern_md5: String,
}

/// One stored like, comment or tagged friend (`<user_comment>`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentInteraction {
    /// 32-bit comment ID.
    pub comment_id: i32,
    /// 64-bit comment ID.
    pub comment_64id: u64,
    /// Who liked, commented or was tagged.
    pub username: String,
    /// Their display name.
    pub nickname: String,
    /// Comment text.
    pub content: String,
    /// Source.
    pub source: i32,
    /// 1 like, 2 comment, 3 tagged friend.
    pub kind: i32,
    /// Creation time in Unix seconds.
    pub create_time: u32,
    /// 1 for a comment this client added and the server has not yet confirmed.
    pub is_local_added: u32,
    /// 32-bit ID of the comment this one replies to.
    pub ref_comment_id: i32,
    /// 64-bit ID of the comment this one replies to.
    pub ref_comment_64id: u64,
    /// Author of the comment this one replies to.
    pub ref_username: String,
    /// Rich text.
    pub is_rich_text: bool,
    /// Deleted.
    pub deleted: bool,
    /// Comment flags.
    pub comment_flag: i32,
    /// Mention data.
    pub remind_friends_info_data: String,
    /// Content type.
    pub content_type: i32,
    /// Photo count.
    pub image_count: u32,
    /// Sticker count.
    pub emoji_count: u32,
    /// Photos.
    pub images: Vec<MomentCommentImage>,
    /// Stickers.
    pub emojis: Vec<MomentCommentEmoji>,
}

/// The `<LocalExtraInfo>` part of a stored row.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MomentLocalExtra {
    /// Post ID.
    pub tid: u64,
    /// Author's display name.
    pub nickname: String,
    /// Likes.
    pub likes: Vec<MomentInteraction>,
    /// Comments.
    pub comments: Vec<MomentInteraction>,
    /// Tagged friends.
    pub with_users: Vec<MomentInteraction>,
    /// Shared-group IDs, as decimal text.
    pub shared_group_ids: Vec<String>,
    /// The author and this account are friends of each other.
    pub is_bidirectional_fan: bool,
    /// Rich text.
    pub is_rich_text: bool,
    /// The server's like flag. It can stay set after this account unlikes;
    /// read [`Self::likes`] to learn whether this account likes the post.
    pub like_flag: bool,
    /// Stored from an object the server marked unchanged.
    pub no_change: bool,
    /// Extension flags.
    pub ext_flag: u32,
    /// Users the post is hidden from.
    pub black_users: Vec<String>,
    /// Users the post is shown to.
    pub visible_users: Vec<String>,
    /// Contact tags the post is shown to.
    pub group_contact_tags: Vec<u32>,
    /// Contact tags the post is hidden from.
    pub black_contact_tags: Vec<u32>,
    /// Shared page's original address.
    pub share_origin_url: String,
    /// Shared page's open address.
    pub share_open_url: String,
    /// Shared page's mini-program ID.
    pub js_app_id: String,
}

impl MomentInteraction {
    /// Apply the official conversion of a server entry: rich text and
    /// deletion become flags (`IsNotRichText` is inverted), and the sticker
    /// details buffer is read into its download details.
    pub(crate) fn from_object(c: &MomentObjectComment) -> Self {
        Self {
            comment_id: c.comment_id,
            comment_64id: c.comment_id2,
            username: c.username.clone(),
            nickname: c.nickname.clone(),
            content: c.content.clone(),
            source: c.source as i32,
            kind: c.kind as i32,
            create_time: c.create_time,
            is_local_added: 0,
            ref_comment_id: c.reply_comment_id,
            ref_comment_64id: c.reply_comment_id2,
            ref_username: c.reply_username.clone(),
            is_rich_text: c.is_not_rich_text == 0,
            deleted: c.delete_flag != 0,
            comment_flag: c.comment_flag as i32,
            remind_friends_info_data: String::new(),
            content_type: c.content_type,
            image_count: c.image_count,
            emoji_count: c.emoji_count,
            images: c.images.clone(),
            emojis: c
                .emojis
                .iter()
                .map(MomentCommentEmoji::from_object)
                .collect(),
        }
    }
}

impl MomentCommentEmoji {
    fn from_object(e: &MomentObjectEmoji) -> Self {
        Self {
            md5: e.md5.clone(),
            width: e.width,
            height: e.height,
            size: e.size,
            desc: e.desc.clone(),
            ret: e.ret,
            expired_time: e.expired_time,
            data: MomentEmojiData::decode(&e.info),
        }
    }
}

impl MomentEmojiData {
    /// Read the sticker details buffer. Linux names the eight values but not
    /// their field numbers; fields 2 to 9 in the element order follow the
    /// contributor's field knowledge, to be confirmed against a live sample.
    /// An unreadable buffer gives empty details, as an absent one does.
    fn decode(info: &[u8]) -> Self {
        let Ok(fields) = crate::reader::protobuf_fields(info) else {
            return Self::default();
        };
        let text = |number: u32| {
            fields
                .iter()
                .rev()
                .find(|(n, wire, _)| *n == number && *wire == 2)
                .and_then(|(_, _, v)| std::str::from_utf8(v).ok())
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            url: text(2),
            thumb_url: text(3),
            designer_id: text(4),
            encrypt_url: text(5),
            aes_key: text(6),
            product_id: text(7),
            extern_url: text(8),
            extern_md5: text(9),
        }
    }
}

impl MomentLocalExtra {
    /// The official overlay of a server object onto an empty `<LocalExtraInfo>`.
    pub(crate) fn from_object(o: &MomentObject, is_bidirectional_fan: bool) -> Self {
        let entries = |list: &[MomentObjectComment]| {
            list.iter().map(MomentInteraction::from_object).collect()
        };
        Self {
            tid: o.id,
            nickname: o.nickname.clone(),
            likes: entries(&o.likes),
            comments: entries(&o.comments),
            with_users: entries(&o.with_users),
            shared_group_ids: o.group_ids.iter().map(u64::to_string).collect(),
            is_bidirectional_fan,
            is_rich_text: o.is_not_rich_text == 0,
            like_flag: o.like_flag != 0,
            no_change: o.no_change != 0,
            ext_flag: o.ext_flag,
            black_users: o.black_list.clone(),
            visible_users: o.group_users.clone(),
            group_contact_tags: o.group_contact_tags.clone(),
            black_contact_tags: o.black_contact_tags.clone(),
            share_origin_url: String::new(),
            share_open_url: String::new(),
            js_app_id: String::new(),
        }
    }

    pub(crate) fn write(&self, x: &mut Xml) {
        x.open("LocalExtraInfo");
        x.number("tid", self.tid);
        x.text_if("nickname", &self.nickname);
        for (tag, list) in [
            ("like_user_list", &self.likes),
            ("comment_user_list", &self.comments),
            ("with_user_list", &self.with_users),
        ] {
            if !list.is_empty() {
                x.open(tag);
                for entry in list {
                    entry.write(x);
                }
                x.close(tag);
            }
        }
        repeated(
            x,
            "shared_group_id_list",
            "group_id",
            &self.shared_group_ids,
        );
        x.flag("is_bidirectional_fan", self.is_bidirectional_fan);
        x.flag("is_rich_text", self.is_rich_text);
        x.flag("like_flag", self.like_flag);
        x.flag("no_change", self.no_change);
        x.number("ext_flag", self.ext_flag);
        repeated(x, "black_user_list", "user", &self.black_users);
        repeated(x, "visible_user_list", "user", &self.visible_users);
        repeated(x, "group_contact_tag_list", "tag", &self.group_contact_tags);
        repeated(x, "black_contact_tag_list", "tag", &self.black_contact_tags);
        x.text_if("share_origin_url", &self.share_origin_url);
        x.text_if("share_open_url", &self.share_open_url);
        x.text_if("js_app_id", &self.js_app_id);
        x.close("LocalExtraInfo");
    }

    /// Read a stored `<LocalExtraInfo>`.
    pub(crate) fn parse(l: Src<'_, '_>) -> Self {
        let entries = |tag| {
            l.child(tag)
                .children("user_comment")
                .map(MomentInteraction::parse)
                .collect()
        };
        let texts = |list: &str, item: &'static str| {
            l.child(list)
                .children(item)
                .map(|s| s.text().to_owned())
                .collect()
        };
        let tags = |list: &str| {
            l.child(list)
                .children("tag")
                .map(|s| as_u32(s.text()))
                .collect()
        };
        Self {
            tid: as_u64(l.str("tid")),
            nickname: l.str("nickname").to_owned(),
            likes: entries("like_user_list"),
            comments: entries("comment_user_list"),
            with_users: entries("with_user_list"),
            shared_group_ids: texts("shared_group_id_list", "group_id"),
            is_bidirectional_fan: as_bool(l.str("is_bidirectional_fan")),
            is_rich_text: as_bool(l.str("is_rich_text")),
            like_flag: as_bool(l.str("like_flag")),
            no_change: as_bool(l.str("no_change")),
            ext_flag: as_u32(l.str("ext_flag")),
            black_users: texts("black_user_list", "user"),
            visible_users: texts("visible_user_list", "user"),
            group_contact_tags: tags("group_contact_tag_list"),
            black_contact_tags: tags("black_contact_tag_list"),
            share_origin_url: l.str("share_origin_url").to_owned(),
            share_open_url: l.str("share_open_url").to_owned(),
            js_app_id: l.str("js_app_id").to_owned(),
        }
    }
}

fn repeated(x: &mut Xml, list: &str, item: &str, values: &[impl std::fmt::Display]) {
    if values.is_empty() {
        return;
    }
    x.open(list);
    for value in values {
        x.number(item, value);
    }
    x.close(list);
}

impl MomentInteraction {
    fn write(&self, x: &mut Xml) {
        x.open("user_comment");
        x.number("comment_id", self.comment_id);
        x.number("comment_64id", self.comment_64id);
        x.text_if("username", &self.username);
        x.text_if("nickname", &self.nickname);
        x.text_if("content", &self.content);
        x.number("source", self.source);
        x.number("type", self.kind);
        x.number("create_time", self.create_time);
        x.number("is_local_added", self.is_local_added);
        x.number("ref_comment_id", self.ref_comment_id);
        x.number("ref_comment_64id", self.ref_comment_64id);
        x.text_if("ref_username", &self.ref_username);
        x.flag("is_rich_text", self.is_rich_text);
        x.flag("b_deleted", self.deleted);
        x.number("comment_flag", self.comment_flag);
        x.text_if("remind_friends_info_data", &self.remind_friends_info_data);
        x.number("comment_content_type", self.content_type);
        x.number("comment_imageinfo_count", self.image_count);
        x.number("comment_emojiinfo_count", self.emoji_count);
        if self.images.is_empty() {
            x.empty("imagelist");
        } else {
            x.open("imagelist");
            for image in &self.images {
                image.write(x);
            }
            x.close("imagelist");
        }
        if self.emojis.is_empty() {
            x.empty("emojilist");
        } else {
            x.open("emojilist");
            for emoji in &self.emojis {
                emoji.write(x);
            }
            x.close("emojilist");
        }
        x.close("user_comment");
    }

    fn parse(c: Src<'_, '_>) -> Self {
        Self {
            comment_id: as_i32(c.str("comment_id")),
            comment_64id: as_u64(c.str("comment_64id")),
            username: c.str("username").to_owned(),
            nickname: c.str("nickname").to_owned(),
            content: c.str("content").to_owned(),
            source: as_i32(c.str("source")),
            kind: as_i32(c.str("type")),
            create_time: as_u32(c.str("create_time")),
            is_local_added: as_u32(c.str("is_local_added")),
            ref_comment_id: as_i32(c.str("ref_comment_id")),
            ref_comment_64id: as_u64(c.str("ref_comment_64id")),
            ref_username: c.str("ref_username").to_owned(),
            is_rich_text: as_bool(c.str("is_rich_text")),
            deleted: as_bool(c.str("b_deleted")),
            comment_flag: as_i32(c.str("comment_flag")),
            remind_friends_info_data: c.str("remind_friends_info_data").to_owned(),
            content_type: as_i32(c.str("comment_content_type")),
            image_count: as_u32(c.str("comment_imageinfo_count")),
            emoji_count: as_u32(c.str("comment_emojiinfo_count")),
            images: c
                .child("imagelist")
                .children("imageinfo")
                .map(MomentCommentImage::parse)
                .collect(),
            emojis: c
                .child("emojilist")
                .children("emojiinfo")
                .map(MomentCommentEmoji::parse)
                .collect(),
        }
    }
}

impl MomentCommentImage {
    fn write(&self, x: &mut Xml) {
        x.open("imageinfo");
        for (tag, value) in [
            ("url", &self.url),
            ("token", &self.token),
            ("key", &self.key),
            ("enc_idx", &self.enc_idx),
            ("thumb_url", &self.thumb_url),
            ("thumb_url_token", &self.thumb_url_token),
            ("thumb_key", &self.thumb_key),
            ("thumb_enc_idx", &self.thumb_enc_idx),
        ] {
            x.text(tag, value);
        }
        for (tag, value) in [
            ("width", self.width),
            ("height", self.height),
            ("height_percentage", self.height_percentage),
            ("file_size", self.file_size),
            ("min_area", self.min_area),
        ] {
            x.number(tag, value);
        }
        x.text("media_id", &self.media_id);
        x.text("md5", &self.md5);
        x.close("imageinfo");
    }

    fn parse(i: Src<'_, '_>) -> Self {
        let s = |tag| i.str(tag).to_owned();
        Self {
            url: s("url"),
            token: s("token"),
            key: s("key"),
            enc_idx: s("enc_idx"),
            thumb_url: s("thumb_url"),
            thumb_url_token: s("thumb_url_token"),
            thumb_key: s("thumb_key"),
            thumb_enc_idx: s("thumb_enc_idx"),
            width: as_u32(i.str("width")),
            height: as_u32(i.str("height")),
            height_percentage: as_u32(i.str("height_percentage")),
            file_size: as_u32(i.str("file_size")),
            min_area: as_u32(i.str("min_area")),
            media_id: s("media_id"),
            md5: s("md5"),
        }
    }
}

impl MomentCommentEmoji {
    fn write(&self, x: &mut Xml) {
        x.open("emojiinfo");
        x.text("md5", &self.md5);
        x.number("width", self.width);
        x.number("height", self.height);
        x.number("size", self.size);
        x.text("desc", &self.desc);
        x.number("ret", self.ret);
        x.number("expired_time", self.expired_time);
        let d = &self.data;
        let values = [
            ("url", &d.url),
            ("thumb_url", &d.thumb_url),
            ("designer_id", &d.designer_id),
            ("encrypt_url", &d.encrypt_url),
            ("aes_key", &d.aes_key),
            ("product_id", &d.product_id),
            ("extern_url", &d.extern_url),
            ("extern_md5", &d.extern_md5),
        ];
        if values.iter().all(|(_, v)| v.is_empty()) {
            x.empty("sns_emoji_data");
        } else {
            x.open("sns_emoji_data");
            for (tag, value) in values {
                x.text_if(tag, value);
            }
            x.close("sns_emoji_data");
        }
        x.close("emojiinfo");
    }

    fn parse(e: Src<'_, '_>) -> Self {
        let d = e.child("sns_emoji_data");
        let s = |tag| d.str(tag).to_owned();
        Self {
            md5: e.str("md5").to_owned(),
            width: as_i32(e.str("width")),
            height: as_i32(e.str("height")),
            size: as_i32(e.str("size")),
            desc: e.str("desc").to_owned(),
            ret: as_i32(e.str("ret")),
            expired_time: as_u32(e.str("expired_time")),
            data: MomentEmojiData {
                url: s("url"),
                thumb_url: s("thumb_url"),
                designer_id: s("designer_id"),
                encrypt_url: s("encrypt_url"),
                aes_key: s("aes_key"),
                product_id: s("product_id"),
                extern_url: s("extern_url"),
                extern_md5: s("extern_md5"),
            },
        }
    }
}
