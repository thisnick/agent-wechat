//! Moments post XML: builds the `<TimelineObject>` for each post kind.
use super::*;

pub(super) fn write_location(out: &mut String, loc: &SnsPostLocation) -> Result<()> {
    out.push_str("<location");
    push_attr_str(out, "city", &loc.city)?;
    let _ = write!(
        out,
        " latitude=\"{}\" longitude=\"{}\"",
        loc.latitude, loc.longitude
    );
    push_attr_str(out, "poiName", &loc.poi_name)?;
    push_attr_str(out, "poiAddress", &loc.poi_address)?;
    let _ = write!(out, " poiScale=\"{}\"", loc.poi_scale);
    push_attr_str(out, "poiInfoUrl", &loc.poi_info_url)?;
    push_attr_str(out, "poiClassifyId", &loc.poi_classify_id)?;
    let _ = write!(
        out,
        " poiClassifyType=\"{}\" poiClickableStatus=\"{}\"",
        loc.poi_classify_type, loc.poi_clickable_status
    );
    if !loc.country.is_empty() {
        push_attr_str(out, "country", &loc.country)?;
    }
    if !loc.poi_address_name.is_empty() {
        push_attr_str(out, "poiAddressName", &loc.poi_address_name)?;
    }
    out.push_str("/>");
    Ok(())
}

pub(super) fn write_media_list(out: &mut String, items: &[SnsPostMediaItem]) -> Result<()> {
    if items.is_empty() {
        out.push_str("<mediaList/>");
        return Ok(());
    }
    out.push_str("<mediaList>");
    for item in items {
        out.push_str("<media>");
        push_tag_str_if(out, "id", &item.id)?;
        push_tag_num(out, "type", item.media_type);
        push_tag_str_if(out, "title", &item.title)?;
        push_tag_str_if(out, "description", &item.description)?;
        if item.sub_type != 0 {
            push_tag_num(out, "subType", item.sub_type);
        }
        push_tag_str_if(out, "userData", &item.user_data)?;
        if !item.url.is_empty() {
            check_xml_text(&item.url, "media.url")?;
            out.push_str("<url");
            let _ = write!(out, " type=\"{}\"", item.url_type);
            if !item.url_md5.is_empty() {
                push_attr_str(out, "md5", &item.url_md5)?;
            }
            out.push('>');
            escape_into(out, &item.url);
            out.push_str("</url>");
        }
        if !item.low_band_url.is_empty() {
            check_xml_text(&item.low_band_url, "media.lowBandUrl")?;
            out.push_str("<lowBandUrl");
            let _ = write!(out, " type=\"{}\">", item.low_band_url_type);
            escape_into(out, &item.low_band_url);
            out.push_str("</lowBandUrl>");
        }
        if !item.thumb_url.is_empty() {
            check_xml_text(&item.thumb_url, "media.thumb")?;
            out.push_str("<thumb");
            let _ = write!(out, " type=\"{}\">", item.thumb_type);
            escape_into(out, &item.thumb_url);
            out.push_str("</thumb>");
        }
        if item.width > 0.0 || item.height > 0.0 || item.total_size > 0 {
            out.push_str("<size");
            if item.width > 0.0 {
                let _ = write!(out, " width=\"{}\"", item.width);
            }
            if item.height > 0.0 {
                let _ = write!(out, " height=\"{}\"", item.height);
            }
            if item.total_size > 0 {
                let _ = write!(out, " totalSize=\"{}\"", item.total_size);
            }
            out.push_str("/>");
        }
        if item.video_duration > 0.0 {
            push_tag_num(out, "videoDuration", item.video_duration);
        }
        out.push_str("</media>");
    }
    out.push_str("</mediaList>");
    Ok(())
}

pub(super) fn write_reader_share(out: &mut String, r: &SnsReaderShare) -> Result<()> {
    out.push_str("<mmreadershare>");
    push_tag_num(out, "itemshowtype", r.item_show_type);
    push_tag_num(out, "nativepage", r.native_page);
    push_tag_str_if(out, "digest", &r.digest)?;
    push_tag_str_if(out, "cover", &r.cover)?;
    push_tag_str_if(out, "pubtime", &r.pub_time)?;
    push_tag_num(out, "duration", r.duration);
    push_tag_num(out, "width", r.width);
    push_tag_num(out, "height", r.height);
    push_tag_str_if(out, "vid", &r.vid)?;
    push_tag_num(out, "funcflag", r.func_flag);
    push_tag_str(out, "cover_pic_image_url", &r.cover_pic_image_url)?;
    push_tag_str(
        out,
        "cover_pic_image_local_path",
        &r.cover_pic_image_local_path,
    )?;
    push_tag_num(out, "piccount", r.pic_count);
    push_tag_num(out, "cover_pic_width", r.cover_pic_width);
    push_tag_num(out, "cover_pic_height", r.cover_pic_height);
    push_tag_str(
        out,
        "ispaysubscribe",
        if r.is_pay_subscribe { "true" } else { "false" },
    )?;
    out.push_str("</mmreadershare>");
    Ok(())
}

pub(super) fn write_finder_media_list(
    out: &mut String,
    items: &[SnsFinderMedia],
    include_type: bool,
) -> Result<()> {
    if items.is_empty() {
        out.push_str("<mediaList/>");
        return Ok(());
    }
    out.push_str("<mediaList>");
    for m in items {
        out.push_str("<media>");
        if include_type {
            push_tag_str_if(out, "mediaType", &m.media_type)?;
        }
        push_tag_str_if(out, "url", &m.url)?;
        push_tag_str_if(out, "thumbUrl", &m.thumb_url)?;
        push_tag_str_if(out, "width", &m.width)?;
        push_tag_str_if(out, "height", &m.height)?;
        push_tag_str_if(out, "coverUrl", &m.cover_url)?;
        push_tag_str_if(out, "fullCoverUrl", &m.full_cover_url)?;
        push_tag_str_if(out, "videoPlayDuration", &m.video_play_duration)?;
        out.push_str("</media>");
    }
    out.push_str("</mediaList>");
    Ok(())
}

pub(super) fn write_finder_object_ref(
    out: &mut String,
    tag: &str,
    r: &SnsFinderObjectRef,
) -> Result<()> {
    out.push('<');
    out.push_str(tag);
    out.push('>');
    push_tag_str_if(out, "objectId", &r.object_id)?;
    push_tag_str_if(out, "objectNonceId", &r.object_nonce_id)?;
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
    Ok(())
}

pub(super) fn write_finder_feed(out: &mut String, f: &SnsFinderFeed) -> Result<()> {
    out.push_str("<finderFeed>");
    push_tag_str_if(out, "objectId", &f.object_id)?;
    push_tag_str_if(out, "local_id", &f.local_id)?;
    push_tag_str_if(out, "timeLine_thumb_name", &f.timeline_thumb_name)?;
    push_tag_str_if(out, "objectNonceId", &f.object_nonce_id)?;
    push_tag_str_if(out, "feedType", &f.feed_type)?;
    push_tag_str_if(out, "nickname", &f.nickname)?;
    push_tag_str_if(out, "avatar", &f.avatar)?;
    push_tag_str_if(out, "desc", &f.desc)?;
    push_tag_str_if(out, "mediaCount", &f.media_count)?;
    push_tag_str_if(out, "liveId", &f.live_id)?;
    push_tag_str_if(out, "username", &f.username)?;
    push_tag_str_if(out, "bizUsername", &f.biz_username)?;
    if f.auth_icon_type != 0 {
        push_tag_num(out, "authIconType", f.auth_icon_type);
    }
    push_tag_str_if(out, "authIconUrl", &f.auth_icon_url)?;
    write_finder_media_list(out, &f.media, true)?;
    if let Some(mv) = &f.mega_video {
        write_finder_object_ref(out, "megaVideo", mv)?;
    }
    out.push_str("</finderFeed>");
    Ok(())
}

pub(super) fn write_finder_mega_video(out: &mut String, v: &SnsFinderMegaVideo) -> Result<()> {
    out.push_str("<finderMegaVideo>");
    push_tag_str_if(out, "objectId", &v.object_id)?;
    push_tag_str_if(out, "objectNonceId", &v.object_nonce_id)?;
    push_tag_str_if(out, "nickname", &v.nickname)?;
    push_tag_str_if(out, "avatar", &v.avatar)?;
    push_tag_str_if(out, "desc", &v.desc)?;
    push_tag_str_if(out, "mediaCount", &v.media_count)?;
    push_tag_str_if(out, "username", &v.username)?;
    write_finder_media_list(out, &v.media, false)?;
    if let Some(fi) = &v.finder_info {
        write_finder_object_ref(out, "finder_info", fi)?;
    }
    out.push_str("</finderMegaVideo>");
    Ok(())
}

pub(super) fn write_finder_live(out: &mut String, l: &SnsFinderLive) -> Result<()> {
    let tag = if l.as_invite {
        "finderLiveInvite"
    } else {
        "finderLive"
    };
    out.push('<');
    out.push_str(tag);
    out.push('>');
    push_tag_str_if(out, "finderLiveID", &l.finder_live_id)?;
    push_tag_str_if(out, "finderUsername", &l.finder_username)?;
    push_tag_str_if(out, "finderObjectID", &l.finder_object_id)?;
    push_tag_str_if(out, "finderNonceID", &l.finder_nonce_id)?;
    push_tag_str_if(out, "coverUrl", &l.cover_url)?;
    push_tag_str_if(out, "nickname", &l.nickname)?;
    push_tag_str_if(out, "headUrl", &l.head_url)?;
    push_tag_str_if(out, "desc", &l.desc)?;
    push_tag_str_if(out, "liveStatus", &l.live_status)?;
    push_tag_str_if(out, "extFlag", &l.ext_flag)?;
    push_tag_str_if(out, "liveSourceTypeStr", &l.live_source_type_str)?;
    push_tag_str_if(out, "ecSource", &l.ec_source)?;
    push_tag_str_if(out, "authIconTypeStr", &l.auth_icon_type_str)?;
    push_tag_str_if(out, "authIconUrl", &l.auth_icon_url)?;
    if let Some(m) = &l.media {
        out.push_str("<media>");
        push_tag_str_if(out, "coverUrl", &m.cover_url)?;
        push_tag_num(out, "width", m.width);
        push_tag_num(out, "height", m.height);
        out.push_str("</media>");
    }
    push_tag_str_if(out, "liveMicId", &l.live_mic_id)?;
    push_tag_str_if(out, "liveMicSdkUserId", &l.live_mic_sdk_user_id)?;
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
    Ok(())
}

pub(super) fn write_music_info(out: &mut String, m: &SnsMusicInfo) -> Result<()> {
    out.push_str("<musicInfo>");
    push_tag_str_if(out, "title", &m.title)?;
    push_tag_str_if(out, "singer", &m.singer)?;
    push_tag_str_if(out, "webUrl", &m.web_url)?;
    push_tag_str_if(out, "dataUrl", &m.data_url)?;
    push_tag_str_if(out, "lowBandUrl", &m.low_band_url)?;
    push_tag_str_if(out, "appId", &m.app_id)?;
    push_tag_str_if(out, "nsCoverImg", &m.cover_img)?;
    push_tag_str_if(out, "nsCoverImgHD", &m.cover_img_hd)?;
    out.push_str("</musicInfo>");
    Ok(())
}

pub(super) fn write_music_share_item(out: &mut String, m: &SnsMusicShareItem) -> Result<()> {
    out.push_str("<musicShareItem>");
    push_tag_str_if(out, "mvObjectId", &m.mv_object_id)?;
    push_tag_str_if(out, "mvNonceId", &m.mv_nonce_id)?;
    push_tag_str_if(out, "mvCoverUrl", &m.mv_cover_url)?;
    push_tag_str_if(out, "mvMakerFinderNickname", &m.mv_maker_finder_nickname)?;
    push_tag_str_if(out, "mvMakerFinderUsername", &m.mv_maker_finder_username)?;
    push_tag_str_if(out, "mvSingerName", &m.mv_singer_name)?;
    push_tag_str_if(out, "mvAlbumName", &m.mv_album_name)?;
    push_tag_str_if(out, "mvMusicGenre", &m.mv_music_genre)?;
    push_tag_str_if(out, "mvIdentification", &m.mv_identification)?;
    push_tag_str_if(out, "mvExtInfo", &m.mv_ext_info)?;
    if m.music_duration > 0 {
        push_tag_num(out, "musicDuration", m.music_duration);
    }
    push_tag_str_if(out, "mvOperationUrl", &m.mv_operation_url)?;
    push_tag_str_if(out, "mid", &m.mid)?;
    push_tag_str_if(out, "appIdForSourceDisplay", &m.app_id_for_source_display)?;
    out.push_str("</musicShareItem>");
    Ok(())
}

pub(super) fn write_ting_listen(out: &mut String, t: &SnsTingListenItem) -> Result<()> {
    out.push_str("<tingListenItem>");
    push_tag_num(out, "type", t.item_type);
    push_tag_str_if(out, "listenId", &t.listen_id)?;
    push_tag_str_if(out, "listenItem", &t.listen_item)?;
    out.push_str("</tingListenItem>");
    Ok(())
}

pub(super) fn write_ting_category(out: &mut String, t: &SnsTingCategoryItem) -> Result<()> {
    out.push_str("<tingCategoryItem>");
    push_tag_num(out, "type", t.item_type);
    push_tag_str_if(out, "categoryId", &t.category_id)?;
    push_tag_str_if(out, "categoryItem", &t.category_item)?;
    out.push_str("</tingCategoryItem>");
    Ok(())
}

pub(super) fn write_note_info(out: &mut String, n: &SnsNoteInfo) -> Result<()> {
    out.push_str("<noteinfo>");
    push_tag_str_if(out, "noteauthor", &n.note_author)?;
    push_tag_str_if(out, "noteeditor", &n.note_editor)?;
    push_tag_num(out, "edittime", n.edit_time);
    push_tag_str_if(out, "editusr", &n.edit_usr)?;
    push_tag_num(out, "favlocalid", n.fav_local_id);
    if n.raw_data_items_xml.is_empty() {
        let _ = write!(out, "<datalist count=\"{}\"/>", n.data_list_count);
    } else {
        let _ = write!(
            out,
            "<datalist count=\"{}\">{}</datalist>",
            n.data_list_count, n.raw_data_items_xml
        );
    }
    out.push_str("</noteinfo>");
    Ok(())
}

pub(super) fn write_chatbot_history(out: &mut String, c: &SnsChatbotHistory) -> Result<()> {
    out.push_str("<chatbothistory>");
    push_tag_str_if(out, "format", &c.format)?;
    push_tag_str_if(out, "version", &c.version)?;
    push_tag_str_if(out, "fileid", &c.file_id)?;
    push_tag_str_if(out, "aeskey", &c.aes_key)?;
    if c.file_type != 0 {
        push_tag_num(out, "filetype", c.file_type);
    }
    if c.app_type != 0 {
        push_tag_num(out, "apptype", c.app_type);
    }
    push_tag_str_if(out, "md5", &c.md5)?;
    push_tag_str_if(out, "summary", &c.summary)?;
    out.push_str("</chatbothistory>");
    Ok(())
}

pub(super) fn write_app_info(out: &mut String, a: &SnsPostAppInfo) -> Result<()> {
    out.push_str("<appInfo>");
    push_tag_str_if(out, "id", &a.id)?;
    push_tag_str_if(out, "appName", &a.app_name)?;
    push_tag_str_if(out, "version", &a.version)?;
    push_tag_str_if(out, "installUrl", &a.install_url)?;
    push_tag_str_if(out, "fromUrl", &a.from_url)?;
    push_tag_num(out, "isForceUpdate", a.is_force_update);
    push_tag_num(out, "clickable", a.clickable);
    out.push_str("</appInfo>");
    Ok(())
}

pub(super) fn write_weapp_info(out: &mut String, w: &SnsWeappInfo) -> Result<()> {
    out.push_str("<weappInfo>");
    push_tag_str_if(out, "appUserName", &w.app_username)?;
    push_tag_str_if(out, "pagePath", &w.page_path)?;
    push_tag_num(out, "version", w.version);
    push_tag_num(out, "debugMode", w.debug_mode);
    push_tag_str_if(out, "shareActionId", &w.share_action_id)?;
    push_tag_str_if(out, "messageExtraData", &w.message_extra_data)?;
    push_tag_num(out, "subType", w.sub_type);
    push_tag_num(out, "isGame", w.is_game);
    push_tag_str_if(out, "preloadResources", &w.preload_resources)?;
    out.push_str("</weappInfo>");
    Ok(())
}

pub(super) fn write_lite_app(out: &mut String, l: &SnsLiteAppInfo) -> Result<()> {
    out.push_str("<liteApp>");
    push_tag_str(out, "appId", &l.app_id)?;
    push_tag_str(out, "path", &l.path)?;
    push_tag_str(out, "query", &l.query)?;
    push_tag_str_if(out, "source", &l.source)?;
    push_tag_str_if(out, "minversion", &l.min_version)?;
    push_tag_str_if(out, "istransparent", &l.is_transparent)?;
    push_tag_str_if(out, "hideicon", &l.hide_icon)?;
    push_tag_str_if(out, "thumburl", &l.thumb_url)?;
    push_tag_str_if(out, "srcid", &l.src_id)?;
    out.push_str("</liteApp>");
    Ok(())
}

pub(super) fn content_header_and_media(
    content: &SnsPostContent,
) -> (&str, &str, &str, &[SnsPostMediaItem]) {
    match content {
        SnsPostContent::Link {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::VideoLink {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::Music {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::MusicShare {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::TingListen {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::TingCategory {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::MiniProgram {
            title,
            description,
            url,
            media,
            ..
        }
        | SnsPostContent::LiteApp {
            title,
            description,
            url,
            media,
            ..
        } => (title, description, url, media),
        SnsPostContent::ChannelsVideo {
            title,
            description,
            url,
            ..
        }
        | SnsPostContent::ChannelsMegaVideo {
            title,
            description,
            url,
            ..
        }
        | SnsPostContent::ChannelsLive {
            title,
            description,
            url,
            ..
        }
        | SnsPostContent::Note {
            title,
            description,
            url,
            ..
        } => (title, description, url, &[]),
        SnsPostContent::ChatbotHistory {
            title, description, ..
        } => (title, description, "", &[]),
    }
}

pub(super) fn write_content_object(out: &mut String, request: &SnsPostRequest) -> Result<()> {
    out.push_str("<ContentObject>");
    push_tag_num(out, "contentStyle", request.content.content_style());
    if request.content_sub_style != 0 {
        push_tag_num(out, "contentSubStyle", request.content_sub_style);
    }
    let (title, description, url, media) = content_header_and_media(&request.content);
    push_tag_str_if(out, "title", title)?;
    push_tag_str_if(out, "description", description)?;
    push_tag_str_if(out, "contentUrl", url)?;
    write_media_list(out, media)?;

    match &request.content {
        SnsPostContent::Link {
            reader_share: Some(r),
            ..
        } => write_reader_share(out, r)?,
        SnsPostContent::ChannelsVideo { feed, .. } => write_finder_feed(out, feed)?,
        SnsPostContent::ChannelsMegaVideo { mega_video, .. } => {
            write_finder_mega_video(out, mega_video)?
        }
        SnsPostContent::ChannelsLive { live, .. } => write_finder_live(out, live)?,
        SnsPostContent::MusicShare { share, .. } => write_music_share_item(out, share)?,
        SnsPostContent::TingListen { listen, .. } => write_ting_listen(out, listen)?,
        SnsPostContent::TingCategory { category, .. } => write_ting_category(out, category)?,
        SnsPostContent::Note { note, .. } => write_note_info(out, note)?,
        SnsPostContent::ChatbotHistory { history, .. } => write_chatbot_history(out, history)?,
        SnsPostContent::Link {
            reader_share: None, ..
        }
        | SnsPostContent::VideoLink { .. }
        | SnsPostContent::Music { .. }
        | SnsPostContent::MiniProgram { .. }
        | SnsPostContent::LiteApp { .. } => {}
    }
    out.push_str("</ContentObject>");
    Ok(())
}

pub(super) fn write_timeline_extras(out: &mut String, content: &SnsPostContent) -> Result<()> {
    match content {
        SnsPostContent::Link { app_info, .. }
        | SnsPostContent::VideoLink { app_info, .. }
        | SnsPostContent::MusicShare { app_info, .. }
        | SnsPostContent::TingListen { app_info, .. }
        | SnsPostContent::TingCategory { app_info, .. } => {
            if let Some(app) = app_info {
                write_app_info(out, app)?;
            }
        }
        SnsPostContent::Music {
            music_info,
            app_info,
            ..
        } => {
            if let Some(app) = app_info {
                write_app_info(out, app)?;
            }
            write_music_info(out, music_info)?;
        }
        SnsPostContent::MiniProgram {
            weapp, app_info, ..
        } => {
            if let Some(app) = app_info {
                write_app_info(out, app)?;
            }
            write_weapp_info(out, weapp)?;
        }
        SnsPostContent::LiteApp {
            lite_app, app_info, ..
        } => {
            if let Some(app) = app_info {
                write_app_info(out, app)?;
            }
            write_lite_app(out, lite_app)?;
        }
        SnsPostContent::ChannelsVideo { .. }
        | SnsPostContent::ChannelsMegaVideo { .. }
        | SnsPostContent::ChannelsLive { .. }
        | SnsPostContent::Note { .. }
        | SnsPostContent::ChatbotHistory { .. } => {}
    }

    Ok(())
}

/// Build the `<TimelineObject>` XML string for a Moments post.
pub fn build_timeline_xml(request: &SnsPostRequest) -> Result<String> {
    validate_post(request)?;

    let mut out = String::with_capacity(512);
    out.push_str("<TimelineObject>");
    out.push_str("<id>0</id>");
    push_tag_str(&mut out, "username", &request.username)?;
    push_tag_num(&mut out, "createTime", request.create_time);
    push_tag_str(&mut out, "contentDesc", &request.caption)?;
    out.push_str("<contentDescShowType>0</contentDescShowType>");
    push_tag_num(&mut out, "contentDescScene", request.content_desc_scene);
    push_tag_num(
        &mut out,
        "private",
        u8::from(matches!(request.visibility, SnsPostVisibility::Private)),
    );
    if let SnsPostContent::Link {
        source_username,
        source_nickname,
        public_brand_contact_type,
        ..
    } = &request.content
    {
        push_tag_str_if(&mut out, "sourceUserName", source_username)?;
        push_tag_str_if(&mut out, "sourceNickName", source_nickname)?;
        if *public_brand_contact_type != 0 {
            push_tag_num(
                &mut out,
                "publicBrandContactType",
                *public_brand_contact_type,
            );
        }
    }
    out.push_str("<sightFolded>0</sightFolded>");
    out.push_str("<showFlag>0</showFlag>");
    if let Some(loc) = &request.location {
        write_location(&mut out, loc)?;
    }

    write_content_object(&mut out, request)?;
    write_timeline_extras(&mut out, &request.content)?;

    out.push_str("</TimelineObject>");
    ensure!(
        out.len() <= MAX_OBJECT_DESC_BYTES,
        "Moments TimelineObject XML exceeds {MAX_OBJECT_DESC_BYTES} bytes"
    );
    Ok(out)
}
