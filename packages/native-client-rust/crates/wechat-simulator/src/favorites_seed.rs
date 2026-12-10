//! Synthetic Favorites seeding fixtures for simulator scenes and tests.
use super::media::{
    derive_aes_key, pdf_fixture_bytes, render_jpeg, render_png, store_object, video_fixture_bytes,
    NOTE_PHOTO_HEIGHT, NOTE_PHOTO_WIDTH, PHOTO_HEIGHT, PHOTO_WIDTH, THUMB_HEIGHT, THUMB_WIDTH,
    VIDEO_COVER_HEIGHT, VIDEO_COVER_WIDTH,
};
use super::tags::find_or_create_tag;
use super::*;
use wechat_protocol::favorites::{
    favorite_note_body_digest, favorite_note_html, FavoriteCdnFile, FavoriteNoteMediaItem,
    FavoriteNoteMediaKind, FavoriteNotePart, FavoriteRichNoteItem,
};

/// `MM_FAV_ITEM_TYPE` numbers matching the official `favorite.db` schema.
const ITEM_TYPE_IMAGE: i32 = 2;
const ITEM_TYPE_VIDEO: i32 = 4;
const ITEM_TYPE_LINK: i32 = 5;
const ITEM_TYPE_LOCATION: i32 = 6;
const ITEM_TYPE_FILE: i32 = 8;
const ITEM_TYPE_CHAT_HISTORY: i32 = 14;
const ITEM_TYPE_MINI_PROGRAM: i32 = 19;
const ITEM_TYPE_CHANNELS: i32 = 20;

/// `MM_FAV_DATA_TYPE` numbers used inside `<dataitem datatype="...">`.
const DATA_TYPE_TEXT: i32 = 1;
const DATA_TYPE_IMAGE: i32 = 2;
const DATA_TYPE_VIDEO: i32 = 4;
const DATA_TYPE_FILE: i32 = 8;

/// Synthetic video duration in whole seconds for the seeded video favorite.
const SEEDED_VIDEO_DURATION_SECS: u32 = 12;
const SECONDS_PER_DAY: u32 = 86_400;
const DEVICE_ID_SEED: &str = "c2ltX2RldmljZV8wMDAwMDE=";

/// Answer [`Control::SeedFavorites`]: populate realistic synthetic Favorites
/// items (note, chat history, link, photo, file, location), tags and cloud
/// storage usage so UI scenes and smoke tests run against the real hub store.
///
/// When `include_media` is true, also stores encrypted synthetic CDN payloads
/// for image, video, file and rich-note (`WeNoteHtmlFile` + inline photo +
/// inline PDF) items so Favorites media listing, transfers and previews run
/// end-to-end against the simulator.
pub(in crate::engine) fn seed_favorites(
    db: &mut Connection,
    account: &str,
    notify: bool,
    include_media: bool,
) -> Result<Value> {
    validate_account(account)?;
    seed(db, account)?;
    let tx = db.transaction()?;
    ensure_stream(&tx, account)?;
    tx.execute(
        "UPDATE favorite_streams SET used_bytes=?2, total_bytes=?3 WHERE account=?1",
        params![
            account,
            SEEDED_USED_BYTES as i64,
            DEFAULT_TOTAL_BYTES as i64
        ],
    )?;
    let now = clock(&tx)?;
    let self_user = own(account);
    let mut created_tags = Vec::new();
    let travel = find_or_create_tag(&tx, account, "Travel", &mut created_tags)?;
    let design = find_or_create_tag(&tx, account, "Design", &mut created_tags)?;
    let receipts = find_or_create_tag(&tx, account, "Receipts", &mut created_tags)?;
    let seeded = if include_media {
        seeded_media_fixtures(&tx, account, &self_user, now, travel, design, receipts)?
    } else {
        seeded_basic_fixtures(&self_user, now, travel, design, receipts)
    };
    let mut item_ids = Vec::with_capacity(seeded.len());
    for fixture in seeded {
        let id = insert_seeded_item(&tx, account, fixture)?;
        item_ids.push(id);
    }
    if notify {
        tx.execute(
            "UPDATE favorite_streams SET waiting=1 WHERE account=?1",
            [account],
        )?;
    }
    tx.commit()?;
    Ok(json!({
        "ok": true,
        "itemIds": item_ids,
        "tagIds": [travel, design, receipts],
    }))
}

struct SeededItem {
    item_type: i32,
    source_id: &'static str,
    update_time: u32,
    xml: String,
    tags: Vec<u32>,
}

fn insert_seeded_item(tx: &Connection, account: &str, item: SeededItem) -> Result<u32> {
    if let Some((existing_id, existing_xml)) = tx
        .query_row(
            "SELECT id, xml FROM favorite_items WHERE account=?1 AND source_id=?2 AND flag=0",
            params![account, item.source_id],
            |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if existing_xml != item.xml {
            let seq = next_item_seq(tx, account)? as u32;
            tx.execute(
                "UPDATE favorite_items SET xml=?3, update_time=?4, update_seq=?5, \
                 edit_count=edit_count+1 WHERE account=?1 AND id=?2",
                params![
                    account,
                    i64::from(existing_id),
                    item.xml,
                    i64::from(item.update_time),
                    i64::from(seq),
                ],
            )?;
            append_item_change(
                tx,
                account,
                existing_id,
                item.item_type,
                0,
                item.update_time,
                seq,
            )?;
        }
        return Ok(existing_id);
    }
    let id: u32 = tx
        .query_row(
            "SELECT MAX(id) FROM favorite_items WHERE account=?1",
            [account],
            |r| r.get::<_, Option<u32>>(0),
        )?
        .map_or(FIRST_ITEM_ID, |last| last.saturating_add(1));
    let seq = next_item_seq(tx, account)? as u32;
    tx.execute(
        "INSERT INTO favorite_items(\
             account, id, item_type, flag, update_time, update_seq, edit_count, \
             source_id, client_id, xml\
         ) VALUES(?1, ?2, ?3, 0, ?4, ?5, 1, ?6, '', ?7)",
        params![
            account,
            i64::from(id),
            item.item_type,
            i64::from(item.update_time),
            i64::from(seq),
            item.source_id,
            item.xml,
        ],
    )?;
    for tag_id in item.tags {
        tx.execute(
            "INSERT OR IGNORE INTO favorite_item_tags(account, item_id, tag_id) \
             VALUES(?1, ?2, ?3)",
            params![account, i64::from(id), i64::from(tag_id)],
        )?;
    }
    append_item_change(tx, account, id, item.item_type, 0, item.update_time, seq)?;
    Ok(id)
}

fn cdn_data_tags(file: &FavoriteCdnFile) -> String {
    format!(
        "<cdn_dataurl>{}</cdn_dataurl><cdn_datakey>{}</cdn_datakey>\
         <head256md5>{}</head256md5><fullmd5>{}</fullmd5><fullsize>{}</fullsize>",
        file.url, file.key, file.digest.head256md5, file.digest.full_md5, file.digest.size,
    )
}

fn cdn_thumb_tags(file: &FavoriteCdnFile) -> String {
    format!(
        "<cdn_thumburl>{}</cdn_thumburl><cdn_thumbkey>{}</cdn_thumbkey>\
         <thumbhead256md5>{}</thumbhead256md5><thumbfullmd5>{}</thumbfullmd5>\
         <thumbfullsize>{}</thumbfullsize>",
        file.url, file.key, file.digest.head256md5, file.digest.full_md5, file.digest.size,
    )
}

fn seeded_note_xml(self_user: &str, created_at: u32, body_cdn: Option<&FavoriteCdnFile>) -> String {
    let note_text = "Kyoto autumn checklist\n\
                     • ICOCA card on phone wallet\n\
                     • Early train to Arashiyama (6:40am)\n\
                     • Book Philosopher's Path tea room";
    let note_html = favorite_note_html(note_text);
    let fallback_digest =
        favorite_note_body_digest(note_html.as_bytes()).expect("seeded note HTML digest");
    let body_tags = match body_cdn {
        Some(cdn) => cdn_data_tags(cdn),
        None => format!(
            "<head256md5>{}</head256md5><fullmd5>{}</fullmd5><fullsize>{}</fullsize>",
            fallback_digest.head256md5, fallback_digest.full_md5, fallback_digest.size
        ),
    };
    let body_size = body_cdn.map_or(fallback_digest.size, |cdn| cdn.digest.size);
    format!(
        "<favitem type=\"{ITEM_TYPE_NOTE}\"><ctrlflag>127</ctrlflag><version>1</version>\
         <deviceid>{DEVICE_ID_SEED}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"sim_seed_note_1\">\
         <fromusr>{self_user}</fromusr><createtime>{created_at}</createtime></source>\
         <datalist>\
         <dataitem datatype=\"{DATA_TYPE_FILE}\" dataid=\"simnote0\" \
         datasourceid=\"sim_seed_note_1\" htmlid=\"WeNoteHtmlFile\">\
         <datafmt>.htm</datafmt><datatitle>simnote0.htm</datatitle>\
         <datadesc>{body_size}B</datadesc>{body_tags}</dataitem>\
         <dataitem datatype=\"{DATA_TYPE_TEXT}\" dataid=\"simnote1\" htmlid=\"-1\">\
         <datadesc>{note_text}\n</datadesc></dataitem>\
         </datalist></favitem>",
    )
}

fn seeded_chat_xml(now: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_CHAT_HISTORY}\"><title>Weekend Trail Crew</title>\
         <desc>Mei Chen: Meeting at Tennessee Valley trailhead at 8:00am.</desc>\
         <source sourcetype=\"22\" sourceid=\"sim_seed_chat_1\">\
         <fromusr>sim_mei</fromusr><createtime>{}</createtime></source>\
         <datalist>\
         <dataitem datatype=\"{DATA_TYPE_TEXT}\">\
         <datasrcname>Mei Chen</datasrcname><datasrctime>2023-11-13 18:10</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Meeting at Tennessee Valley trailhead at 8:00am. Bringing thermoses for the ridge stop.</datadesc>\
         </dataitem>\
         <dataitem datatype=\"{DATA_TYPE_TEXT}\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Uploaded two trail maps and the parking lot pin.</datadesc>\
         </dataitem>\
         <dataitem datatype=\"{DATA_TYPE_IMAGE}\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datatitle>trail-loop-map.jpg</datatitle><datadesc>trail-loop-map.jpg</datadesc>\
         <datafmt>jpg</datafmt><fullsize>1843200</fullsize>\
         </dataitem>\
         <dataitem datatype=\"{DATA_TYPE_IMAGE}\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datatitle>parking.jpg</datatitle><datadesc>parking.jpg</datadesc>\
         <datafmt>jpg</datafmt><fullsize>1420800</fullsize>\
         </dataitem>\
         <dataitem datatype=\"{DATA_TYPE_TEXT}\">\
         <datasrcname>Alex Morgan</datasrcname><datasrctime>2023-11-13 18:19</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Count me in — bringing cardamom buns from the bakery.</datadesc>\
         </dataitem>\
         </datalist></favitem>",
        now.saturating_sub(SECONDS_PER_DAY),
        now.saturating_sub(SECONDS_PER_DAY + 600),
        now.saturating_sub(SECONDS_PER_DAY + 360),
        now.saturating_sub(SECONDS_PER_DAY + 350),
        now.saturating_sub(SECONDS_PER_DAY + 340),
        now.saturating_sub(SECONDS_PER_DAY + 60),
    )
}

fn seeded_link_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_LINK}\">\
         <source sourcetype=\"21\" sourceid=\"sim_seed_link_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{created_at}</createtime>\
         <link>https://example.invalid/quiet-desktop-software</link></source>\
         <weburlitem>\
         <pagetitle>Designing Quiet Desktop Software</pagetitle>\
         <pagedesc>Design Systems Weekly — Calm hierarchy and progressive disclosure.</pagedesc>\
         <clean_url>https://example.invalid/quiet-desktop-software</clean_url>\
         </weburlitem></favitem>",
    )
}

fn seeded_location_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_LOCATION}\">\
         <source sourcetype=\"21\" sourceid=\"sim_seed_loc_1\">\
         <fromusr>sim_mei</fromusr><createtime>{created_at}</createtime></source>\
         <locitem><poiname>Tennessee Valley Trailhead</poiname>\
         <label>591 Tennessee Valley Rd, Mill Valley, CA</label>\
         <lat>37.8612</lat><lng>-122.5364</lng></locitem></favitem>",
    )
}

fn seeded_article_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_LINK}\">\
         <source sourcetype=\"21\" sourceid=\"sim_seed_article_1\">\
         <fromusr>sim_mei</fromusr><createtime>{created_at}</createtime>\
         <link>http://mp.weixin.qq.com/s/simulator-article</link></source>\
         <weburlitem>\
         <pagetitle>Five quiet trails for an autumn weekend</pagetitle>\
         <pagedesc>Routes, travel times and what to pack.</pagedesc>\
         <clean_url>http://mp.weixin.qq.com/s/simulator-article</clean_url>\
         </weburlitem></favitem>",
    )
}

fn seeded_channels_video_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_CHANNELS}\"><title>Coastal Trails's video</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_channels_video_1\">\
         <fromusr>sim_mei</fromusr><createtime>{created_at}</createtime></source>\
         <finderFeed><objectId>14200000000000000888</objectId>\
         <objectNonceId>99123456_simfavnonce</objectNonceId><feedType>4</feedType>\
         <nickname>Coastal Trails</nickname>\
         <desc>Morning fog rolling across the Marin headlands</desc>\
         <mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>\
         <thumbUrl>https://channels.simulator.invalid/fav-cover.jpg</thumbUrl>\
         <coverUrl>https://channels.simulator.invalid/fav-cover.jpg</coverUrl>\
         <width>720</width><height>1280</height><videoPlayDuration>96</videoPlayDuration>\
         </media></mediaList></finderFeed></favitem>",
    )
}

fn seeded_channels_live_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_CHANNELS}\"><title>Late-night acoustic session</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_channels_live_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{created_at}</createtime></source>\
         <finderLive><finderLiveID>14539281726354999999</finderLiveID>\
         <finderObjectID>14200000000000000889</finderObjectID>\
         <nickname>Studio Acoustic</nickname><desc>Late-night acoustic session</desc>\
         <liveStatus>2</liveStatus></finderLive></favitem>",
    )
}

fn seeded_miniprogram_xml(created_at: u32) -> String {
    format!(
        "<favitem type=\"{ITEM_TYPE_MINI_PROGRAM}\"><title>Trail Pass</title>\
         <desc>Park entry pass and offline trail map</desc>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_miniprogram_1\">\
         <fromusr>sim_mei</fromusr><createtime>{created_at}</createtime></source>\
         <appbranditem><username>gh_sim_trailpass@app</username>\
         <appid>wxsimtrailpass001</appid><title>Trail Pass</title></appbranditem></favitem>",
    )
}

fn seeded_basic_fixtures(
    self_user: &str,
    now: u32,
    travel: u32,
    design: u32,
    receipts: u32,
) -> Vec<SeededItem> {
    let image_xml = format!(
        "<favitem type=\"{ITEM_TYPE_IMAGE}\"><title>Marin Headlands Sunset</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_image_1\">\
         <fromusr>sim_mei</fromusr><createtime>{}</createtime></source>\
         <datalist><dataitem datatype=\"{DATA_TYPE_IMAGE}\">\
         <datatitle>marin-headlands-sunset.jpg</datatitle>\
         <datafmt>jpg</datafmt><fullsize>3460300</fullsize>\
         </dataitem></datalist></favitem>",
        now.saturating_sub(SECONDS_PER_DAY * 7),
    );
    let file_xml = format!(
        "<favitem type=\"{ITEM_TYPE_FILE}\"><title>Kyoto-Ryokan-Receipt.pdf</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_file_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{}</createtime></source>\
         <datalist><dataitem datatype=\"{DATA_TYPE_FILE}\">\
         <datatitle>Kyoto-Ryokan-Receipt.pdf</datatitle>\
         <datafmt>pdf</datafmt><fullsize>428032</fullsize>\
         </dataitem></datalist></favitem>",
        now.saturating_sub(SECONDS_PER_DAY * 10),
    );
    vec![
        SeededItem {
            item_type: ITEM_TYPE_CHAT_HISTORY,
            source_id: "sim_seed_chat_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY),
            xml: seeded_chat_xml(now),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_NOTE,
            source_id: "sim_seed_note_1",
            update_time: now.saturating_sub(3_600),
            xml: seeded_note_xml(self_user, now.saturating_sub(3_600), None),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_LINK,
            source_id: "sim_seed_link_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 4),
            xml: seeded_link_xml(now.saturating_sub(SECONDS_PER_DAY * 4)),
            tags: vec![design],
        },
        SeededItem {
            item_type: ITEM_TYPE_IMAGE,
            source_id: "sim_seed_image_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 7),
            xml: image_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_FILE,
            source_id: "sim_seed_file_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 10),
            xml: file_xml,
            tags: vec![receipts],
        },
        SeededItem {
            item_type: ITEM_TYPE_LOCATION,
            source_id: "sim_seed_loc_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 12),
            xml: seeded_location_xml(now.saturating_sub(SECONDS_PER_DAY * 12)),
            tags: vec![travel],
        },
    ]
}

fn build_rich_note_xml(
    tx: &Connection,
    account: &str,
    self_user: &str,
    created_at: u32,
) -> Result<String> {
    let thumb_bytes = render_png("forest", THUMB_WIDTH, THUMB_HEIGHT)?;
    let photo_bytes = render_png("forest", NOTE_PHOTO_WIDTH, NOTE_PHOTO_HEIGHT)?;
    let pdf_bytes = pdf_fixture_bytes(
        "Ridge Route Notes",
        "Marin Headlands overlook loop and trailhead timings",
    );
    let img_thumb = store_object(
        tx,
        account,
        "simfav_thumb_rich_1",
        &derive_aes_key(account, "rich_thumb_1"),
        &thumb_bytes,
        false,
    )?;
    let img_full = store_object(
        tx,
        account,
        "simfav_data_rich_1",
        &derive_aes_key(account, "rich_data_1"),
        &photo_bytes,
        false,
    )?;
    let pdf_data = store_object(
        tx,
        account,
        "simfav_data_rich_2",
        &derive_aes_key(account, "rich_file_2"),
        &pdf_bytes,
        false,
    )?;
    let mut note = FavoriteRichNoteItem {
        parts: vec![
            FavoriteNotePart::Text(
                "Marin Headlands Field Notes\n\
                 Morning fog cleared around 8:30am along the coastal ridge.\n\
                 Brought spare camera battery and trail map for the overlook loop."
                    .into(),
            ),
            FavoriteNotePart::Media(Box::new(FavoriteNoteMediaItem {
                kind: FavoriteNoteMediaKind::Image,
                data_id: "simrichimg1".into(),
                html_id: "WeNote_1".into(),
                data_source_id: "sim_seed_rich_note_1".into(),
                format: "png".into(),
                title: "trail-overlook.png".into(),
                desc: String::new(),
                duration: 0,
                data: Some(img_full),
                thumb: Some(img_thumb),
                carried_over: false,
            })),
            FavoriteNotePart::Text(
                "Attached the printable ridge route sheet for next weekend.".into(),
            ),
            FavoriteNotePart::Media(Box::new(FavoriteNoteMediaItem {
                kind: FavoriteNoteMediaKind::File,
                data_id: "simrichfile1".into(),
                html_id: "WeNote_2".into(),
                data_source_id: "sim_seed_rich_note_1".into(),
                format: "pdf".into(),
                title: "ridge-route-notes.pdf".into(),
                desc: String::new(),
                duration: 0,
                data: Some(pdf_data),
                thumb: None,
                carried_over: false,
            })),
        ],
        own_username: self_user.to_owned(),
        device_id: DEVICE_ID_SEED.into(),
        source_id: "sim_seed_rich_note_1".into(),
        created_at,
        version: 1,
        body_data_id: "simrichbody".into(),
        body: None,
        text_data_id: "simrichtext".into(),
    };
    let html = note.html()?;
    let body_cdn = store_object(
        tx,
        account,
        "simfav_body_rich_1",
        &derive_aes_key(account, "rich_body_1"),
        html.as_bytes(),
        true,
    )?;
    note.body = Some(body_cdn);
    note.xml()
}

fn build_media_image_xml(tx: &Connection, account: &str, created_at: u32) -> Result<String> {
    let thumb_bytes = render_jpeg("sunset", THUMB_WIDTH, THUMB_HEIGHT)?;
    let photo_bytes = render_jpeg("sunset", PHOTO_WIDTH, PHOTO_HEIGHT)?;
    let thumb = store_object(
        tx,
        account,
        "simfav_thumb_image_1",
        &derive_aes_key(account, "image_thumb_1"),
        &thumb_bytes,
        false,
    )?;
    let data = store_object(
        tx,
        account,
        "simfav_data_image_1",
        &derive_aes_key(account, "image_data_1"),
        &photo_bytes,
        false,
    )?;
    Ok(format!(
        "<favitem type=\"{ITEM_TYPE_IMAGE}\"><title>Marin Headlands Sunset</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_image_1\">\
         <fromusr>sim_mei</fromusr><createtime>{created_at}</createtime></source>\
         <datalist><dataitem datatype=\"{DATA_TYPE_IMAGE}\" dataid=\"simimg1\">\
         <datatitle>marin-headlands-sunset.jpg</datatitle><datafmt>jpg</datafmt>\
         {}{}</dataitem></datalist></favitem>",
        cdn_thumb_tags(&thumb),
        cdn_data_tags(&data),
    ))
}

fn build_media_video_xml(tx: &Connection, account: &str, created_at: u32) -> Result<String> {
    let cover_bytes = render_jpeg("harbor", VIDEO_COVER_WIDTH, VIDEO_COVER_HEIGHT)?;
    let video_bytes = video_fixture_bytes();
    let thumb = store_object(
        tx,
        account,
        "simfav_thumb_video_1",
        &derive_aes_key(account, "video_thumb_1"),
        &cover_bytes,
        false,
    )?;
    let data = store_object(
        tx,
        account,
        "simfav_data_video_1",
        &derive_aes_key(account, "video_data_1"),
        video_bytes,
        false,
    )?;
    Ok(format!(
        "<favitem type=\"{ITEM_TYPE_VIDEO}\"><title>Harbor Ferry Dusk</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_video_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{created_at}</createtime></source>\
         <datalist><dataitem datatype=\"{DATA_TYPE_VIDEO}\" dataid=\"simvid1\">\
         <datatitle>harbor-ferry-dusk.mp4</datatitle><datafmt>mp4</datafmt>\
         <duration>{SEEDED_VIDEO_DURATION_SECS}</duration>{}{}</dataitem></datalist></favitem>",
        cdn_thumb_tags(&thumb),
        cdn_data_tags(&data),
    ))
}

fn build_media_file_xml(tx: &Connection, account: &str, created_at: u32) -> Result<String> {
    let pdf_bytes = pdf_fixture_bytes(
        "Kyoto Ryokan Receipt",
        "Autumn reservation confirmation for two nights",
    );
    let data = store_object(
        tx,
        account,
        "simfav_data_file_1",
        &derive_aes_key(account, "file_data_1"),
        &pdf_bytes,
        false,
    )?;
    Ok(format!(
        "<favitem type=\"{ITEM_TYPE_FILE}\"><title>Kyoto-Ryokan-Receipt.pdf</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_file_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{created_at}</createtime></source>\
         <datalist><dataitem datatype=\"{DATA_TYPE_FILE}\" dataid=\"simfile1\">\
         <datatitle>Kyoto-Ryokan-Receipt.pdf</datatitle><datafmt>pdf</datafmt>\
         {}</dataitem></datalist></favitem>",
        cdn_data_tags(&data),
    ))
}

fn seeded_media_fixtures(
    tx: &Connection,
    account: &str,
    self_user: &str,
    now: u32,
    travel: u32,
    design: u32,
    receipts: u32,
) -> Result<Vec<SeededItem>> {
    let rich_note_time = now.saturating_sub(1_800);
    let image_time = now.saturating_sub(2_700);
    let video_time = now.saturating_sub(3_000);
    let plain_note_time = now.saturating_sub(3_600);
    let file_time = now.saturating_sub(SECONDS_PER_DAY * 2);

    let plain_note_html = favorite_note_html(
        "Kyoto autumn checklist\n\
         • ICOCA card on phone wallet\n\
         • Early train to Arashiyama (6:40am)\n\
         • Book Philosopher's Path tea room",
    );
    let plain_note_cdn = store_object(
        tx,
        account,
        "simfav_body_note_1",
        &derive_aes_key(account, "note_body_1"),
        plain_note_html.as_bytes(),
        true,
    )?;
    let rich_note_xml = build_rich_note_xml(tx, account, self_user, rich_note_time)?;
    let image_xml = build_media_image_xml(tx, account, image_time)?;
    let video_xml = build_media_video_xml(tx, account, video_time)?;
    let file_xml = build_media_file_xml(tx, account, file_time)?;
    let plain_note_xml = seeded_note_xml(self_user, plain_note_time, Some(&plain_note_cdn));

    Ok(vec![
        SeededItem {
            item_type: ITEM_TYPE_NOTE,
            source_id: "sim_seed_rich_note_1",
            update_time: rich_note_time,
            xml: rich_note_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_IMAGE,
            source_id: "sim_seed_image_1",
            update_time: image_time,
            xml: image_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_VIDEO,
            source_id: "sim_seed_video_1",
            update_time: video_time,
            xml: video_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_NOTE,
            source_id: "sim_seed_note_1",
            update_time: plain_note_time,
            xml: plain_note_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_CHAT_HISTORY,
            source_id: "sim_seed_chat_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY),
            xml: seeded_chat_xml(now),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_FILE,
            source_id: "sim_seed_file_1",
            update_time: file_time,
            xml: file_xml,
            tags: vec![receipts],
        },
        SeededItem {
            item_type: ITEM_TYPE_LINK,
            source_id: "sim_seed_article_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 3),
            xml: seeded_article_xml(now.saturating_sub(SECONDS_PER_DAY * 3)),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_CHANNELS,
            source_id: "sim_seed_channels_video_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 3 + 1_800),
            xml: seeded_channels_video_xml(now.saturating_sub(SECONDS_PER_DAY * 3 + 1_800)),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_CHANNELS,
            source_id: "sim_seed_channels_live_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 5),
            xml: seeded_channels_live_xml(now.saturating_sub(SECONDS_PER_DAY * 5)),
            tags: vec![design],
        },
        SeededItem {
            item_type: ITEM_TYPE_MINI_PROGRAM,
            source_id: "sim_seed_miniprogram_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 6),
            xml: seeded_miniprogram_xml(now.saturating_sub(SECONDS_PER_DAY * 6)),
            tags: vec![travel],
        },
        SeededItem {
            item_type: ITEM_TYPE_LINK,
            source_id: "sim_seed_link_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 4),
            xml: seeded_link_xml(now.saturating_sub(SECONDS_PER_DAY * 4)),
            tags: vec![design],
        },
        SeededItem {
            item_type: ITEM_TYPE_LOCATION,
            source_id: "sim_seed_loc_1",
            update_time: now.saturating_sub(SECONDS_PER_DAY * 12),
            xml: seeded_location_xml(now.saturating_sub(SECONDS_PER_DAY * 12)),
            tags: vec![travel],
        },
    ])
}
