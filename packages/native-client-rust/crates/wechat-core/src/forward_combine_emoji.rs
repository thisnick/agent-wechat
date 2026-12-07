//! The `<emojiitem>` that describes a sticker item (`datatype 37`) of a combined chat history.
//!
//! The official client writes a sticker item this way instead of with CDN fields, copying the
//! stored sticker message (`<emoji>` and `<gameext>`); its record viewer reads only this child. The
//! children and their order follow the official serializer: the numbers are always written, the
//! strings only when present. The record writer in `wechat-protocol` keeps a preserved
//! `<emojiitem>` child as is, so no published type changes.
use super::*;
use crate::xml_writer::XmlWriter;

/// One sticker's `<emojiitem>` values, already checked against the stored message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct EmojiItem {
    /// `<md5>`: 32 lowercase hex digits.
    pub md5: String,
    /// `<uiemoticontype>`, from `<emoji type>`.
    pub emoticon_type: u32,
    /// `<uigametype>` and `<uigamecontent>`, from `<gameext>`; 0 for an ordinary sticker.
    pub game_type: u32,
    pub game_content: u32,
    /// `<productid>`: the sticker pack.
    pub product_id: Option<String>,
    /// `<cdnurlstring>`: the plain URL.
    pub cdn_url: Option<String>,
    /// `<encrypturlstring>` and `<aeskey>`: the encrypted URL and its key.
    pub encrypt_url: Option<String>,
    pub aes_key: Option<String>,
    /// `<externurl>` and `<externmd5>`: another encrypted URL (same key) and its digest.
    pub extern_url: Option<String>,
    pub extern_md5: Option<String>,
    /// `<designerid>`, `<activityid>` and `<linkid>`.
    pub designer_id: Option<String>,
    pub activity_id: Option<String>,
    pub link_id: Option<String>,
    /// `<thumbimgurl>`, from `thumburl`.
    pub thumb_url: Option<String>,
    /// `<showrewardtips>`.
    pub show_reward_tips: u32,
    /// `<uiemoticonwidth>` and `<uiemoticonheight>`.
    pub width: u32,
    pub height: u32,
    /// `<tpurlstring>` and `<authkey>`: a WeCom sticker's HTTPS address and auth key.
    pub tp_url: Option<String>,
    pub auth_key: Option<String>,
    /// `<attachedtext>`, `<attachedtextcolor>` and `<lensid>`.
    pub attached_text: Option<String>,
    pub attached_text_color: Option<String>,
    pub lens_id: Option<String>,
    /// `<emoticonsvrdescstr>`, from `desc`.
    pub server_desc: Option<String>,
}

impl EmojiItem {
    /// The `<emojiitem>` element, children in the official order.
    pub(super) fn to_xml(&self) -> String {
        let mut w = XmlWriter::new();
        w.element("emojiitem", &[], |w| {
            let number = |w: &mut XmlWriter, tag: &str, value: u32| {
                w.text_element(tag, &value.to_string());
            };
            let text = |w: &mut XmlWriter, tag: &str, value: &Option<String>| {
                if let Some(value) = value {
                    w.text_element(tag, value);
                }
            };
            w.text_element("md5", &self.md5);
            number(w, "uiemoticontype", self.emoticon_type);
            number(w, "uigametype", self.game_type);
            number(w, "uigamecontent", self.game_content);
            text(w, "productid", &self.product_id);
            text(w, "cdnurlstring", &self.cdn_url);
            text(w, "encrypturlstring", &self.encrypt_url);
            text(w, "aeskey", &self.aes_key);
            text(w, "externurl", &self.extern_url);
            text(w, "externmd5", &self.extern_md5);
            text(w, "designerid", &self.designer_id);
            text(w, "activityid", &self.activity_id);
            text(w, "linkid", &self.link_id);
            text(w, "thumbimgurl", &self.thumb_url);
            number(w, "showrewardtips", self.show_reward_tips);
            number(w, "uiemoticonwidth", self.width);
            number(w, "uiemoticonheight", self.height);
            text(w, "tpurlstring", &self.tp_url);
            text(w, "authkey", &self.auth_key);
            text(w, "attachedtext", &self.attached_text);
            text(w, "attachedtextcolor", &self.attached_text_color);
            text(w, "lensid", &self.lens_id);
            text(w, "emoticonsvrdescstr", &self.server_desc);
        });
        w.into_string()
    }
}

/// The `<emojiitem>` the official client writes for a sticker message
/// (`<msg><emoji/><gameext/></msg>`), copying the stored message field for field. A sticker this
/// account sent is often stored with only its MD5 and size; the item then has no URLs either, and
/// a recipient loads the sticker by its MD5. URLs off the sticker (or WeCom) hosts are left out,
/// and a URL is kept only with the key or digest that goes with it.
pub(super) fn emoji_item(root: roxmltree::Node<'_, '_>) -> Option<EmojiItem> {
    let emoji = xml_child(root, "emoji")?;
    let md5 = emoji.attribute("md5").and_then(valid_hex32)?;
    // The same `<gameext>` that `is_game_sticker` reads: directly under `<msg>`.
    let gameext = xml_child(root, "gameext");
    let number = |node: Option<roxmltree::Node<'_, '_>>, name: &str| {
        node.and_then(|n| n.attribute(name))
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0)
    };
    // A value the official client would copy as is: kept whole or left out, never shortened.
    let text = |name: &str, max: usize| {
        emoji
            .attribute(name)
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= max && !v.chars().any(char::is_control))
            .map(str::to_owned)
    };
    let url = |name: &str| {
        emoji
            .attribute(name)
            .map(str::trim)
            .filter(|url| wechat_protocol::media::validate_sticker_url(url).is_ok())
            .map(str::to_owned)
    };
    let both = |a: Option<String>, b: Option<String>| match (a, b) {
        (Some(a), Some(b)) => (Some(a), Some(b)),
        _ => (None, None),
    };
    let hex32 = |name: &str| emoji.attribute(name).and_then(valid_hex32);
    // `aeskey` decrypts both the encrypted URL and the extern URL; neither is sent without it, and
    // the extern URL also needs the digest its bytes are checked against.
    let aes = hex32("aeskey");
    let encrypt_url = aes.as_ref().and(url("encrypturl"));
    let (extern_url, extern_md5) = match aes {
        Some(_) => both(url("externurl"), hex32("externmd5")),
        None => (None, None),
    };
    let aes_key = aes.filter(|_| encrypt_url.is_some() || extern_url.is_some());
    let tp_url = emoji
        .attribute("tpurl")
        .map(str::trim)
        .filter(|url| wechat_protocol::media::validate_tp_media_url(url).is_ok())
        .map(str::to_owned);
    let auth_key = emoji
        .attribute("tpauthkey")
        .map(str::trim)
        .filter(|key| wechat_protocol::media::validate_tp_auth_key(key).is_ok())
        .map(str::to_owned);
    let (tp_url, auth_key) = both(tp_url, auth_key);
    Some(EmojiItem {
        md5,
        emoticon_type: number(Some(emoji), "type"),
        game_type: number(gameext, "type"),
        game_content: number(gameext, "content"),
        product_id: text("productid", 256),
        cdn_url: url("cdnurl"),
        encrypt_url,
        aes_key,
        extern_url,
        extern_md5,
        designer_id: text("designerid", 256),
        activity_id: text("activityid", 256),
        link_id: text("linkid", 256),
        thumb_url: url("thumburl"),
        show_reward_tips: number(Some(emoji), "showrewardtips"),
        width: number(Some(emoji), "width"),
        height: number(Some(emoji), "height"),
        tp_url,
        auth_key,
        attached_text: text("attachedtext", 4096),
        attached_text_color: text("attachedtextcolor", 64),
        lens_id: text("lensid", 256),
        server_desc: text("desc", 8192),
    })
}
