//! `<TimelineObject>` as the official Linux 4.1.13.26 client writes it into
//! `SnsTimeLine.content`. It is rebuilt from the parsed post XML, not copied:
//! known elements are written in a fixed order with fixed empty/zero rules,
//! and unknown elements are dropped.
//!
//! Where the official serializer looks up a child it never created
//! (`child()` instead of `append_child()`), the result is reproduced: such
//! children are never written. Parts whose serializer is not known (a note's
//! `<dataitem>` entries and a mini-program's `<imageConf>`) are copied as
//! received. One quirk is left out on purpose; see `write_location`.
use super::sns_xml::{
    as_bool, as_f32, as_i32, as_i64, as_u32, as_u64, copy_subtree, Attributes, Src, Xml,
};

/// The values the server's post object overrides in the post XML.
pub(crate) struct TimelineOverlay {
    /// `SnsObject.Id`.
    pub(crate) id: u64,
    /// `SnsObject.CreateTime`.
    pub(crate) create_time: u32,
    /// `SnsObject` field 52 is nonzero.
    pub(crate) is_top: bool,
    /// `SnsObject` field 51.
    pub(crate) guide_top: u32,
    /// `SnsObject.PreDownloadInfo` (percent, network type, ranges), written into
    /// the first media item of a video post (`ContentObject` type 15).
    pub(crate) predownload: (u32, u32, String),
}

impl TimelineOverlay {
    /// The values a stored `<TimelineObject>` already holds, for rewriting a
    /// stored row.
    pub(crate) fn from_stored(t: Src<'_, '_>) -> Self {
        let first = t.child("ContentObject").child("mediaList").child("media");
        Self {
            id: as_u64(t.str("id")),
            create_time: as_u32(t.str("createTime")),
            is_top: as_i32(t.str("isTop")) != 0,
            guide_top: as_u32(t.str("guideTop")),
            predownload: (
                as_u32(first.str("predownload_percent")),
                as_u32(first.str("predown_net_type")),
                first.str("no_pre_download_range").to_owned(),
            ),
        }
    }
}

/// Write `<TimelineObject>` from the post XML element `t`.
pub(crate) fn write_timeline(x: &mut Xml, t: Src<'_, '_>, overlay: &TimelineOverlay) {
    x.open("TimelineObject");
    x.number("id", overlay.id);
    x.text("username", t.str("username"));
    x.number("createTime", overlay.create_time);
    x.text("contentDesc", t.str("contentDesc"));
    for tag in [
        "contentDescShowType",
        "contentDescScene",
        "sightFolded",
        "showFlag",
    ] {
        x.number(tag, as_i32(t.str(tag)));
    }
    x.flag("private", as_bool(t.str("private")));
    x.text("publicUserName", t.str("publicUserName"));
    x.number(
        "publicBrandContactType",
        as_u32(t.str("publicBrandContactType")),
    );
    x.text("sourceUserName", t.str("sourceUserName"));
    x.flag("isTop", overlay.is_top);
    x.number("guideTop", overlay.guide_top);
    for tag in [
        "sourceNickName",
        "statisticsData",
        "statExtStr",
        "canvasInfoXml",
        "publicPhotoAccountUserName",
        "publicPhotoAccountNickName",
    ] {
        x.text(tag, t.str(tag));
    }
    let location = t.child("location");
    if location.present() {
        write_location(x, location);
    }
    let content = t.child("ContentObject");
    if content.present() {
        write_content(x, content, overlay);
    }
    if t.child("appInfo").present() {
        write_app_info(x, t.child("appInfo"));
    }
    let action = t.child("actionInfo");
    if action.present() {
        // The official serializer looks up appMsg, appActionScene and
        // appJumpWordingKey, and the wording languages, with child() on nodes
        // it never created, so only these are ever written.
        x.open("actionInfo");
        x.number("scene", as_i32(action.str("scene")));
        x.number("type", as_i32(action.str("type")));
        x.empty("installedWording");
        x.empty("uninstalledWording");
        x.close("actionInfo");
    }
    if t.child("musicInfo").present() {
        let music = t.child("musicInfo");
        x.parent("musicInfo", |x| {
            texts_if(
                x,
                music,
                &[
                    "title",
                    "singer",
                    "webUrl",
                    "dataUrl",
                    "lowBandUrl",
                    "appId",
                    "nsCoverImg",
                    "nsCoverImgHD",
                ],
            );
        });
    }
    if t.child("weappInfo").present() {
        write_weapp(x, t.child("weappInfo"));
    }
    if t.child("streamvideo").present() {
        write_stream_video(x, t.child("streamvideo"));
    }
    if t.child("liteApp").present() {
        write_lite_app(x, t.child("liteApp"));
    }
    x.close("TimelineObject");
}

/// Writes latitude and longitude under their own names. The official client
/// exchanges the two when it saves a post, although it reads them in order, so a
/// place it saved comes back wrong. That is not reproduced here. Posts it saved
/// are put back in order when read, where that can be recognized.
fn write_location(x: &mut Xml, l: Src<'_, '_>) {
    let mut a = Attributes::default();
    a.add_if("city", l.attr("city"))
        .float("latitude", as_f32(l.attr("latitude")))
        .float("longitude", as_f32(l.attr("longitude")))
        .add_if("poiName", l.attr("poiName"))
        .add_if("poiAddress", l.attr("poiAddress"))
        .float("poiScale", as_f32(l.attr("poiScale")))
        .add_if("poiInfoUrl", l.attr("poiInfoUrl"))
        .add_if("poiClassifyId", l.attr("poiClassifyId"))
        .add("poiClassifyType", as_i32(l.attr("poiClassifyType")))
        .add("poiClickableStatus", as_i32(l.attr("poiClickableStatus")))
        .add_if("country", l.attr("country"))
        .add_if("poiAddressName", l.attr("poiAddressName"));
    x.element("location", &a, None);
}

fn write_content(x: &mut Xml, c: Src<'_, '_>, overlay: &TimelineOverlay) {
    x.open("ContentObject");
    x.text_if("title", c.str("title"));
    x.text_if("description", c.str("description"));
    // The reader takes `<url>`, then `<contentUrl>` whenever that element
    // exists, even empty; the writer names it `<contentUrl>`.
    x.text_if("contentUrl", c.either("contentUrl", "url").text());
    // The reader accepts the server's <contentStyle> or a stored <type>.
    let kind = as_u32(c.either("contentStyle", "type").text());
    x.number("type", kind);
    x.number("contentSubStyle", as_u32(c.str("contentSubStyle")));
    let media: Vec<_> = c.child("mediaList").children("media").collect();
    if media.is_empty() {
        x.empty("mediaList");
    } else {
        x.open("mediaList");
        for (index, item) in media.into_iter().enumerate() {
            let predownload =
                (index == 0 && kind == super::MOMENT_CONTENT_VIDEO).then_some(&overlay.predownload);
            write_media(x, item, predownload);
        }
        x.close("mediaList");
    }
    write_parts(x, c, FINDER_PARTS);
    write_finder_live(x, c);
    write_parts(x, c, CONTENT_PARTS);
    x.close("ContentObject");
}

type Part = fn(&mut Xml, Src<'_, '_>);

/// Write each part the post XML has, in order.
fn write_parts(x: &mut Xml, c: Src<'_, '_>, parts: &[(&str, Part)]) {
    for (tag, write) in parts {
        let part = c.child(tag);
        if part.present() {
            write(x, part);
        }
    }
}

/// The parts written before a live stream.
const FINDER_PARTS: &[(&str, Part)] = &[
    ("finderFeed", write_finder_feed),
    ("finderMegaVideo", write_finder_mega_video),
];
/// The parts written after a live stream.
const CONTENT_PARTS: &[(&str, Part)] = &[
    ("tingListenItem", write_ting_listen),
    ("tingCategoryItem", write_ting_category),
    ("musicShareItem", write_music_share),
    ("mmreadershare", write_reader_share),
    ("noteinfo", write_note),
    ("chatbothistory", write_chatbot_history),
];

/// The URL helper shared by `<thumb>`, `<url>` and the other address elements.
fn write_address(x: &mut Xml, tag: &str, u: Src<'_, '_>) {
    let mut a = Attributes::default();
    a.add("type", as_i64(u.attr("type")))
        .add_if("md5", u.attr("md5"))
        .add("key", as_u64(u.attr("key")))
        .add("enc_idx", as_i32(u.attr("enc_idx")))
        .add_if("token", u.attr("token"))
        .add_if("videomd5", u.attr("videomd5"))
        .add_if("aeskey", u.attr("aeskey"));
    let text = u.text();
    x.element(tag, &a, (!text.is_empty()).then_some(text));
}

fn write_media(x: &mut Xml, m: Src<'_, '_>, predownload: Option<&(u32, u32, String)>) {
    x.open("media");
    x.text_if("id", m.str("id"));
    x.number("type", as_i32(m.str("type")));
    x.number("sub_type", as_i32(m.either("subType", "sub_type").text()));
    for tag in ["title", "description", "userData"] {
        x.text_if(tag, m.str(tag));
    }
    for thumb in m.children("thumb") {
        write_address(x, "thumb", thumb);
    }
    for tag in ["url", "lowBandUrl", "attachUrl", "attachThumbUrl"] {
        if m.child(tag).present() {
            write_address(x, tag, m.child(tag));
        }
    }
    let excerpt = m.child("BizInfo").str("ExcerptUrl");
    if !excerpt.is_empty() {
        x.open("BizInfo");
        x.text("ExcerptUrl", excerpt);
        x.close("BizInfo");
    }
    x.text_if("attachShareTitle", m.str("attachShareTitle"));
    if m.child("songalbumurl").present() {
        write_address(x, "songalbumurl", m.child("songalbumurl"));
    }
    x.text_if("songlyric", m.str("songlyric"));
    let size = m.child("size");
    let (width, height) = (as_u32(size.attr("width")), as_u32(size.attr("height")));
    let total = as_i32(size.attr("totalSize"));
    let mut a = Attributes::default();
    if width != 0 {
        a.add("width", width);
    }
    if height != 0 {
        a.add("height", height);
    }
    if total > 0 {
        a.add("totalSize", total);
    }
    x.element("size", &a, None);
    // <videosize> is looked up with child() and never written.
    x.float("videoDuration", as_f32(m.str("videoDuration")));
    let enc = m.child("enc");
    let value = as_i32(enc.text());
    let mut a = Attributes::default();
    if value != 0 {
        a.add("key", as_u64(enc.attr("key")));
    }
    x.element("enc", &a, Some(&value.to_string()));
    let (percent, network, ranges) = match predownload {
        Some((percent, network, ranges)) => (*percent, *network, ranges.as_str()),
        None => (0, 0, ""),
    };
    x.number("predownload_percent", percent);
    x.number("predown_net_type", network);
    x.text_if("no_pre_download_range", ranges);
    if m.child("LivePhoto").present() {
        write_live_photo(x, m.child("LivePhoto").child("liveMedia"));
    }
    x.close("media");
}

fn write_live_photo(x: &mut Xml, l: Src<'_, '_>) {
    x.open("LivePhoto");
    x.open("liveMedia");
    x.number("id", as_i32(l.str("id")));
    x.number("type", as_i32(l.str("type")));
    x.text("title", l.str("title"));
    x.text("description", l.str("description"));
    x.number("private", as_i32(l.str("private")));
    x.text("userData", l.str("userData"));
    x.number("subType", as_i32(l.str("subType")));
    let video = l.child("videoSize");
    let mut a = Attributes::default();
    a.add("width", video.attr("width"))
        .add("height", video.attr("height"));
    x.element("videoSize", &a, None);
    let url = l.child("url");
    let mut a = Attributes::default();
    a.add("type", as_i64(url.attr("type")))
        .add("md5", url.attr("md5"));
    x.element("url", &a, Some(url.text()));
    let thumb = l.child("thumb");
    let mut a = Attributes::default();
    a.add("type", as_i64(thumb.attr("type")));
    x.element("thumb", &a, Some(thumb.text()));
    let size = l.child("size");
    let mut a = Attributes::default();
    a.float("width", as_f32(size.attr("width")))
        .float("height", as_f32(size.attr("height")))
        .add("totalSize", as_i32(size.attr("totalSize")));
    x.element("size", &a, None);
    x.float("videoDuration", as_f32(l.str("videoDuration")));
    x.number(
        "liveStillImageTimeMs",
        as_i64(l.str("liveStillImageTimeMs")),
    );
    let enc = l.child("enc");
    let mut a = Attributes::default();
    a.add("key", as_u64(enc.attr("key")));
    x.element("enc", &a, Some(&as_i32(enc.text()).to_string()));
    x.close("liveMedia");
    x.close("LivePhoto");
}

fn texts_if(x: &mut Xml, s: Src<'_, '_>, tags: &[&str]) {
    for tag in tags {
        x.text_if(tag, s.str(tag));
    }
}

fn write_app_info(x: &mut Xml, a: Src<'_, '_>) {
    x.open("appInfo");
    texts_if(x, a, &["id", "appName", "version", "installUrl", "fromUrl"]);
    x.number("isForceUpdate", as_i32(a.str("isForceUpdate")));
    x.number("clickable", as_i32(a.str("clickable")));
    x.close("appInfo");
}

fn write_weapp(x: &mut Xml, w: Src<'_, '_>) {
    x.open("weappInfo");
    texts_if(x, w, &["appUserName", "pagePath"]);
    x.number("version", as_u32(w.str("version")));
    x.number("debugMode", as_u32(w.str("debugMode")));
    texts_if(x, w, &["shareActionId", "messageExtraData"]);
    x.number("subType", as_u32(w.str("subType")));
    x.number("isGame", as_u32(w.str("isGame")));
    x.text_if("preloadResources", w.str("preloadResources"));
    x.close("weappInfo");
}

fn write_stream_video(x: &mut Xml, s: Src<'_, '_>) {
    x.open("streamvideo");
    texts_if(
        x,
        s,
        &[
            "streamvideourl",
            "streamvideotitle",
            "streamvideowording",
            "streamvideoweburl",
        ],
    );
    x.number(
        "streamvideototaltime",
        as_u32(s.str("streamvideototaltime")),
    );
    texts_if(
        x,
        s,
        &[
            "streamvideothumburl",
            "streamvideopublishid",
            "streamvideoaduxinfo",
        ],
    );
    x.close("streamvideo");
}

fn write_lite_app(x: &mut Xml, l: Src<'_, '_>) {
    x.open("liteApp");
    for tag in ["appId", "path", "query"] {
        x.text(tag, l.str(tag));
    }
    texts_if(
        x,
        l,
        &[
            "source",
            "minversion",
            "istransparent",
            "hideicon",
            "thumburl",
            "srcid",
        ],
    );
    if let Some(node) = l.child("imageConf").0 {
        copy_subtree(x, node);
    }
    x.close("liteApp");
}

fn write_finder_media_list(x: &mut Xml, f: Src<'_, '_>, tags: &[&str]) {
    let items: Vec<_> = f.child("mediaList").children("media").collect();
    if items.is_empty() {
        x.empty("mediaList");
        return;
    }
    x.open("mediaList");
    for item in items {
        x.parent("media", |x| texts_if(x, item, tags));
    }
    x.close("mediaList");
}

fn write_object_ref(x: &mut Xml, tag: &str, r: Src<'_, '_>) {
    if r.present() {
        x.parent(tag, |x| texts_if(x, r, &["objectId", "objectNonceId"]));
    }
}

fn write_finder_feed(x: &mut Xml, f: Src<'_, '_>) {
    x.open("finderFeed");
    texts_if(
        x,
        f,
        &[
            "objectId",
            "local_id",
            "timeLine_thumb_name",
            "objectNonceId",
            "feedType",
            "nickname",
            "avatar",
            "desc",
            "mediaCount",
            "liveId",
            "username",
            "bizUsername",
        ],
    );
    x.number("authIconType", as_u64(f.str("authIconType")));
    x.text_if("authIconUrl", f.str("authIconUrl"));
    write_finder_media_list(
        x,
        f,
        &[
            "mediaType",
            "url",
            "thumbUrl",
            "width",
            "height",
            "coverUrl",
            "fullCoverUrl",
            "videoPlayDuration",
        ],
    );
    write_object_ref(x, "megaVideo", f.child("megaVideo"));
    x.close("finderFeed");
}

fn write_finder_mega_video(x: &mut Xml, f: Src<'_, '_>) {
    x.open("finderMegaVideo");
    texts_if(
        x,
        f,
        &[
            "objectId",
            "objectNonceId",
            "nickname",
            "avatar",
            "desc",
            "mediaCount",
            "username",
        ],
    );
    write_finder_media_list(
        x,
        f,
        &[
            "url",
            "thumbUrl",
            "width",
            "height",
            "coverUrl",
            "fullCoverUrl",
            "videoPlayDuration",
        ],
    );
    write_object_ref(x, "finder_info", f.child("finder_info"));
    x.close("finderMegaVideo");
}

/// A Channels live stream, stored as `<finderLive>` or `<finderLiveInvite>`
/// after the name the server used. The official reader reads `<finderLive>`
/// and then `<finderLiveInvite>`, which replaces it, so an invite wins when
/// the server sends both. Each name has its own extra children, read and
/// written under the same names.
fn write_finder_live(x: &mut Xml, c: Src<'_, '_>) {
    let invite = c.child("finderLiveInvite").present();
    let tag = if invite {
        "finderLiveInvite"
    } else {
        "finderLive"
    };
    let f = c.child(tag);
    if !f.present() {
        return;
    }
    // One stored field fills `<coverUrl>` and, under `<finderLive>`,
    // `<media><coverUrl>`. The reader takes `<coverUrl>`, then, for
    // `<finderLive>` only, `<media><coverUrl>` whenever that element exists,
    // even empty.
    let media = f.child("media");
    let cover = if !invite && media.child("coverUrl").present() {
        media.str("coverUrl")
    } else {
        f.str("coverUrl")
    };
    // An invite with no child is written `<finderLiveInvite/>`.
    x.parent(tag, |x| {
        texts_if(
            x,
            f,
            &[
                "finderLiveID",
                "finderUsername",
                "finderObjectID",
                "finderNonceID",
            ],
        );
        x.text_if("coverUrl", cover);
        texts_if(x, f, &["nickname", "headUrl", "desc"]);
        if invite {
            texts_if(x, f, &["liveMicId", "liveMicSdkUserId"]);
        } else {
            texts_if(x, f, &["liveStatus", "authIconUrl", "authIconTypeStr"]);
            // Always written, with the two sizes, which are read as signed
            // and written as unsigned numbers.
            x.open("media");
            x.text_if("coverUrl", cover);
            x.number("width", as_i32(media.str("width")) as u32);
            x.number("height", as_i32(media.str("height")) as u32);
            x.close("media");
        }
    });
}

fn write_ting_listen(x: &mut Xml, t: Src<'_, '_>) {
    x.open("tingListenItem");
    x.number("type", as_u32(t.str("type")));
    texts_if(x, t, &["listenId", "listenItem"]);
    x.close("tingListenItem");
}

fn write_ting_category(x: &mut Xml, t: Src<'_, '_>) {
    x.open("tingCategoryItem");
    x.number("type", as_u32(t.str("type")));
    texts_if(x, t, &["categoryId", "categoryItem"]);
    x.close("tingCategoryItem");
}

fn write_music_share(x: &mut Xml, m: Src<'_, '_>) {
    x.open("musicShareItem");
    texts_if(
        x,
        m,
        &[
            "mvObjectId",
            "mvNonceId",
            "mvCoverUrl",
            "mvMakerFinderNickname",
            "mvMakerFinderUsername",
            "mvSingerName",
            "mvAlbumName",
            "mvMusicGenre",
            "mvIdentification",
        ],
    );
    // The serializer also writes a numeric <mvIdentification> when its 64-bit
    // field is nonzero; which source element fills that field is not known,
    // so it is left out.
    x.text_if("mvExtInfo", m.str("mvExtInfo"));
    x.number("musicDuration", as_u32(m.str("musicDuration")));
    texts_if(x, m, &["mvOperationUrl", "mid", "appIdForSourceDisplay"]);
    x.close("musicShareItem");
}

fn write_reader_share(x: &mut Xml, r: Src<'_, '_>) {
    x.open("mmreadershare");
    x.number("itemshowtype", as_u32(r.str("itemshowtype")));
    x.number("nativepage", as_i32(r.str("nativepage")));
    texts_if(x, r, &["digest", "cover", "pubtime"]);
    for tag in ["duration", "width", "height"] {
        x.number(tag, as_u32(r.str(tag)));
    }
    x.text_if("vid", r.str("vid"));
    x.number("funcflag", as_u32(r.str("funcflag")));
    x.text("cover_pic_image_url", r.str("cover_pic_image_url"));
    x.text(
        "cover_pic_image_local_path",
        r.str("cover_pic_image_local_path"),
    );
    for tag in ["piccount", "cover_pic_width", "cover_pic_height"] {
        x.number(tag, as_u32(r.str(tag)));
    }
    // The one boolean written as a word.
    let paid = as_bool(r.str("ispaysubscribe"));
    x.text("ispaysubscribe", if paid { "true" } else { "false" });
    x.close("mmreadershare");
}

fn write_note(x: &mut Xml, n: Src<'_, '_>) {
    x.open("noteinfo");
    texts_if(x, n, &["noteauthor", "noteeditor"]);
    x.number("edittime", as_u64(n.str("edittime")));
    x.text_if("editusr", n.str("editusr"));
    x.number("favlocalid", as_i64(n.str("favlocalid")));
    let list = n.child("datalist");
    let items: Vec<_> = list.children("dataitem").collect();
    let mut a = Attributes::default();
    a.add("count", as_u64(list.attr("count")));
    if items.is_empty() {
        x.element("datalist", &a, None);
    } else {
        let mut empty = Xml::default();
        empty.element("datalist", &a, None);
        x.out.push_str(&empty.out[..empty.out.len() - 2]);
        x.out.push('>');
        for item in items {
            if let Some(node) = item.0 {
                copy_subtree(x, node);
            }
        }
        x.close("datalist");
    }
    x.close("noteinfo");
}

fn write_chatbot_history(x: &mut Xml, c: Src<'_, '_>) {
    // Every child is optional; with none it is `<chatbothistory/>`.
    x.parent("chatbothistory", |x| {
        texts_if(x, c, &["format", "version", "fileid", "aeskey"]);
        for tag in ["filetype", "apptype"] {
            let value = as_u32(c.str(tag));
            if value != 0 {
                x.number(tag, value);
            }
        }
        texts_if(x, c, &["md5", "summary"]);
    });
}
