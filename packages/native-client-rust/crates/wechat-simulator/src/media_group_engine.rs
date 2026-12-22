use super::*;

const GROUP_ARTS: &[&str] = &[
    "sunset",
    "forest",
    "coffee",
    "bench",
    "harbor",
    "editorial",
    "autumn",
    "live",
];

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn synthetic_group_uuid(seed_key: &str) -> String {
    let mut bytes: [u8; 16] = Sha256::digest(seed_key.as_bytes())[..16]
        .try_into()
        .expect("sha256 has at least 16 bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn valid_group_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '&' | '"' | '\''))
}

fn append_group_info(
    xml: &str,
    group_id: &str,
    count: u32,
    quote: Option<wechat_protocol::media_send::MediaQuote>,
) -> Result<String> {
    let end = xml.rfind("</msg>").context("invalid_group_media_xml")?;
    let mut out = String::with_capacity(xml.len() + 192);
    out.push_str(&xml[..end]);
    out.push_str("<extcommoninfo>");
    if let Some(quote) = quote {
        out.push_str(&format!(
            "<refermsg><svrid>{}</svrid><createtime>{}</createtime></refermsg>",
            quote.server_id(),
            quote.created_at()
        ));
    }
    out.push_str(&format!(
        "<groupinfo><type>1</type><id>{group_id}</id><count>{count}</count></groupinfo></extcommoninfo>"
    ));
    out.push_str(&xml[end..]);
    Ok(out)
}

pub(in crate::engine) struct ReceiveGroupParams<'a> {
    pub(in crate::engine) account: &'a str,
    pub(in crate::engine) peer: &'a str,
    pub(in crate::engine) items: &'a [MediaGroupSeedItem],
    pub(in crate::engine) sender: Option<&'a str>,
    pub(in crate::engine) group_id: Option<&'a str>,
    pub(in crate::engine) count: Option<u32>,
    pub(in crate::engine) self_sent: bool,
    pub(in crate::engine) reply_to: Option<&'a str>,
}

pub(in crate::engine) fn receive_group(
    db: &mut Connection,
    params: ReceiveGroupParams<'_>,
) -> Result<Value> {
    let ReceiveGroupParams {
        account,
        peer,
        items,
        sender,
        group_id,
        count,
        self_sent,
        reply_to,
    } = params;
    ensure!(
        !items.is_empty() && items.len() <= 99,
        "invalid_simulator_media_group"
    );
    let envelope = if self_sent {
        validate_peer(peer)?;
        ensure!(sender.is_none(), "sender_requires_group");
        String::new()
    } else {
        validate_destination(db, account, peer)?;
        group_envelope(db, account, peer, sender)?
    };
    seed(db, account)?;
    let tx = db.transaction()?;
    let time = clock(&tx)?;
    let first_quote = reply_to
        .map(|server_id| parse_reply_to(server_id, time))
        .transpose()?;
    let group_id = match group_id {
        Some(id) => {
            ensure!(valid_group_id(id), "invalid_simulator_media_group");
            id.to_owned()
        }
        None => synthetic_group_uuid(&format!("{account}:{peer}:{}", head(&tx, account)?)),
    };
    let declared_count = count.unwrap_or(items.len() as u32);
    let (from, to) = if self_sent {
        (own(account), peer.to_owned())
    } else {
        (peer.to_owned(), own(account))
    };
    let mut server_ids = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let art = item
            .art
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(GROUP_ARTS[index % GROUP_ARTS.len()]);
        let material = format!(
            "{:x}",
            Sha256::digest(format!(
                "{account}:group:{group_id}:{index}:{}",
                head(&tx, account)?
            ))
        );
        let (message_type, base_xml) = match item.kind.as_str() {
            "image" => {
                let bytes = moments::render_png(art, 320, 240)?;
                let name = format!("simulator-set-{}-{art}.png", index + 1);
                let prepared = PreparedUpload::with_material(
                    &bytes,
                    MediaQuality::Original,
                    &name,
                    peer,
                    &[7; 16],
                    &material[..32],
                )?;
                let original =
                    fixture_object(&tx, account, &prepared, MediaQuality::Original, &bytes)?;
                let standard =
                    fixture_object(&tx, account, &prepared, MediaQuality::Standard, &bytes)?;
                let thumbnail =
                    fixture_object(&tx, account, &prepared, MediaQuality::Thumbnail, &bytes)?;
                (
                    3,
                    wechat_protocol::media_send::local_image_xml(&UploadedImage {
                        original: Some(original),
                        standard,
                        thumbnail,
                    })?,
                )
            }
            "video" => {
                let video_bytes = include_bytes!("../fixtures/sample.mp4").to_vec();
                let thumb_bytes = moments::render_jpeg(art, 320, 240)?;
                let name = format!("simulator-set-{}-{art}.mp4", index + 1);
                let prepared = PreparedUpload::with_material(
                    &video_bytes,
                    MediaQuality::Video,
                    &name,
                    peer,
                    &[7; 16],
                    &material[..32],
                )?;
                let video =
                    fixture_object(&tx, account, &prepared, MediaQuality::Video, &video_bytes)?;
                let thumbnail = fixture_object(
                    &tx,
                    account,
                    &prepared,
                    MediaQuality::Thumbnail,
                    &thumb_bytes,
                )?;
                let thumb_md5 = thumbnail.md5.clone();
                let xml = wechat_protocol::media_send::local_video_xml(
                    &UploadedVideo {
                        video,
                        thumbnail,
                        original: None,
                    },
                    1,
                )?;
                let xml = xml.replacen(
                    "/></msg>",
                    &format!(" cdnthumbmd5=\"{thumb_md5}\"/></msg>"),
                    1,
                );
                (43, xml)
            }
            _ => bail!("unsupported_simulator_media"),
        };
        let grouped_xml = append_group_info(
            &base_xml,
            &group_id,
            declared_count,
            (index == 0).then(|| first_quote.clone()).flatten(),
        )?;
        let full_xml = format!("{envelope}{grouped_xml}");
        let (server_id, command) = store_message(
            &tx,
            account,
            message_type,
            &from,
            &to,
            (full_xml.as_bytes(), "<msgsource/>"),
            time,
        )?;
        append(&tx, account, &command)?;
        server_ids.push(server_id);
    }
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(json!({
        "ok": true,
        "clock": time,
        "group_id": group_id,
        "server_ids": server_ids,
    }))
}

pub(in crate::engine) fn recall_message(
    db: &mut Connection,
    account: &str,
    peer: &str,
    server_id: &str,
    replacement_text: Option<&str>,
    sender: Option<&str>,
) -> Result<()> {
    validate_destination(db, account, peer)?;
    let parsed: u64 = server_id.parse().context("invalid_recall_server_id")?;
    ensure!(
        parsed > 0 && parsed.to_string() == server_id,
        "invalid_recall_server_id"
    );
    let envelope = group_envelope(db, account, peer, sender)?;
    let notice = escape_xml(
        replacement_text
            .filter(|text| !text.is_empty())
            .unwrap_or("Message recalled"),
    );
    let session_xml = escape_xml(peer);
    let xml = format!(
        "{envelope}<sysmsg type=\"revokemsg\"><revokemsg><session>{session_xml}</session>\
         <newmsgid>{server_id}</newmsgid><replacemsg>{notice}</replacemsg></revokemsg></sysmsg>"
    );
    seed(db, account)?;
    let tx = db.transaction()?;
    let (_, command) = store_message(
        &tx,
        account,
        10002,
        peer,
        &own(account),
        (xml.as_bytes(), "<msgsource/>"),
        clock(&tx)?,
    )?;
    append(&tx, account, &command)?;
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(())
}
