//! Synthetic Favorites seeding fixtures for simulator scenes and tests.
use super::tags::find_or_create_tag;
use super::*;

/// Answer [`Control::SeedFavorites`]: populate realistic synthetic Favorites
/// items (note, chat history, link, photo, file, location), tags and cloud
/// storage usage so UI scenes and smoke tests run against the real hub store.
pub(in crate::engine) fn seed_favorites(
    db: &mut Connection,
    account: &str,
    notify: bool,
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
    let seeded = seeded_fixtures(&self_user, now, travel, design, receipts);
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
    if let Some(existing) = tx
        .query_row(
            "SELECT id FROM favorite_items WHERE account=?1 AND source_id=?2 AND flag=0",
            params![account, item.source_id],
            |r| r.get::<_, u32>(0),
        )
        .optional()?
    {
        return Ok(existing);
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

fn seeded_note_xml(self_user: &str, created_at: u32) -> String {
    let note_text = "Kyoto autumn checklist\n\
                     • ICOCA card on phone wallet\n\
                     • Early train to Arashiyama (6:40am)\n\
                     • Book Philosopher's Path tea room";
    let note_html = wechat_protocol::favorites::favorite_note_html(note_text);
    let note_digest = wechat_protocol::favorites::favorite_note_body_digest(note_html.as_bytes())
        .expect("seeded note HTML digest");
    format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>\
         <deviceid>c2ltX2RldmljZV8wMDAwMDE=</deviceid>\
         <source sourcetype=\"6\" sourceid=\"sim_seed_note_1\">\
         <fromusr>{self_user}</fromusr><createtime>{created_at}</createtime></source>\
         <datalist>\
         <dataitem datatype=\"8\" dataid=\"simnote0\" datasourceid=\"sim_seed_note_1\" \
         htmlid=\"WeNoteHtmlFile\">\
         <datafmt>.htm</datafmt><datatitle>simnote0.htm</datatitle>\
         <datadesc>{}B</datadesc>\
         <head256md5>{}</head256md5><fullmd5>{}</fullmd5>\
         <fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"1\" dataid=\"simnote1\" htmlid=\"-1\">\
         <datadesc>{note_text}\n</datadesc></dataitem>\
         </datalist></favitem>",
        note_digest.size, note_digest.head256md5, note_digest.full_md5, note_digest.size,
    )
}

fn seeded_fixtures(
    self_user: &str,
    now: u32,
    travel: u32,
    design: u32,
    receipts: u32,
) -> Vec<SeededItem> {
    let day = 86_400;
    let note_xml = seeded_note_xml(self_user, now.saturating_sub(3_600));
    let chat_xml = format!(
        "<favitem type=\"14\"><title>Weekend Trail Crew</title>\
         <desc>Mei Chen: Meeting at Tennessee Valley trailhead at 8:00am.</desc>\
         <source sourcetype=\"22\" sourceid=\"sim_seed_chat_1\">\
         <fromusr>sim_mei</fromusr><createtime>{}</createtime></source>\
         <datalist>\
         <dataitem datatype=\"1\">\
         <datasrcname>Mei Chen</datasrcname><datasrctime>2023-11-13 18:10</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Meeting at Tennessee Valley trailhead at 8:00am. Bringing thermoses for the ridge stop.</datadesc>\
         </dataitem>\
         <dataitem datatype=\"1\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Uploaded two trail maps and the parking lot pin.</datadesc>\
         </dataitem>\
         <dataitem datatype=\"2\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datatitle>trail-loop-map.jpg</datatitle><datadesc>trail-loop-map.jpg</datadesc>\
         <datafmt>jpg</datafmt><fullsize>1843200</fullsize>\
         </dataitem>\
         <dataitem datatype=\"2\">\
         <datasrcname>Daniel Park</datasrcname><datasrctime>2023-11-13 18:14</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datatitle>parking.jpg</datatitle><datadesc>parking.jpg</datadesc>\
         <datafmt>jpg</datafmt><fullsize>1420800</fullsize>\
         </dataitem>\
         <dataitem datatype=\"1\">\
         <datasrcname>Alex Morgan</datasrcname><datasrctime>2023-11-13 18:19</datasrctime>\
         <srcmsgcreatetime>{}</srcmsgcreatetime>\
         <datadesc>Count me in — bringing cardamom buns from the bakery.</datadesc>\
         </dataitem>\
         </datalist></favitem>",
        now.saturating_sub(day),
        now.saturating_sub(day + 600),
        now.saturating_sub(day + 360),
        now.saturating_sub(day + 350),
        now.saturating_sub(day + 340),
        now.saturating_sub(day + 60),
    );
    let link_xml = format!(
        "<favitem type=\"5\">\
         <source sourcetype=\"21\" sourceid=\"sim_seed_link_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{}</createtime>\
         <link>https://example.invalid/quiet-desktop-software</link></source>\
         <weburlitem>\
         <pagetitle>Designing Quiet Desktop Software</pagetitle>\
         <pagedesc>Design Systems Weekly — Calm hierarchy and progressive disclosure.</pagedesc>\
         <clean_url>https://example.invalid/quiet-desktop-software</clean_url>\
         </weburlitem></favitem>",
        now.saturating_sub(day * 4),
    );
    let image_xml = format!(
        "<favitem type=\"2\"><title>Marin Headlands Sunset</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_image_1\">\
         <fromusr>sim_mei</fromusr><createtime>{}</createtime></source>\
         <datalist><dataitem datatype=\"2\">\
         <datatitle>marin-headlands-sunset.jpg</datatitle>\
         <datafmt>jpg</datafmt><fullsize>3460300</fullsize>\
         </dataitem></datalist></favitem>",
        now.saturating_sub(day * 7),
    );
    let file_xml = format!(
        "<favitem type=\"8\"><title>Kyoto-Ryokan-Receipt.pdf</title>\
         <source sourcetype=\"21\" sourceid=\"sim_seed_file_1\">\
         <fromusr>sim_daniel</fromusr><createtime>{}</createtime></source>\
         <datalist><dataitem datatype=\"8\">\
         <datatitle>Kyoto-Ryokan-Receipt.pdf</datatitle>\
         <datafmt>pdf</datafmt><fullsize>428032</fullsize>\
         </dataitem></datalist></favitem>",
        now.saturating_sub(day * 10),
    );
    let location_xml = format!(
        "<favitem type=\"6\">\
         <source sourcetype=\"21\" sourceid=\"sim_seed_loc_1\">\
         <fromusr>sim_mei</fromusr><createtime>{}</createtime></source>\
         <locitem><poiname>Tennessee Valley Trailhead</poiname>\
         <label>591 Tennessee Valley Rd, Mill Valley, CA</label>\
         <lat>37.8612</lat><lng>-122.5364</lng></locitem></favitem>",
        now.saturating_sub(day * 12),
    );
    vec![
        SeededItem {
            item_type: 14,
            source_id: "sim_seed_chat_1",
            update_time: now.saturating_sub(day),
            xml: chat_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: 18,
            source_id: "sim_seed_note_1",
            update_time: now.saturating_sub(3_600),
            xml: note_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: 5,
            source_id: "sim_seed_link_1",
            update_time: now.saturating_sub(day * 4),
            xml: link_xml,
            tags: vec![design],
        },
        SeededItem {
            item_type: 2,
            source_id: "sim_seed_image_1",
            update_time: now.saturating_sub(day * 7),
            xml: image_xml,
            tags: vec![travel],
        },
        SeededItem {
            item_type: 8,
            source_id: "sim_seed_file_1",
            update_time: now.saturating_sub(day * 10),
            xml: file_xml,
            tags: vec![receipts],
        },
        SeededItem {
            item_type: 6,
            source_id: "sim_seed_loc_1",
            update_time: now.saturating_sub(day * 12),
            xml: location_xml,
            tags: vec![travel],
        },
    ]
}
