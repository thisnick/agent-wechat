use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use wechat_protocol::media::{
    MediaDescriptor, MediaQuality, PreparedUpload, UploadedImage, UploadedMedia, UploadedVideo,
};
#[path = "app_message_fixtures.rs"]
mod app_message_fixtures;
#[path = "chat_history_fixture.rs"]
mod chat_history;
#[path = "media_group_engine.rs"]
mod media_group;

pub(super) use media_group::{recall_message, receive_group, ReceiveGroupParams};

pub(super) fn request(
    db: &mut Connection,
    session: &Session,
    input: MediaRequest,
) -> Result<Value> {
    check_session(db, session)?;
    match input {
        MediaRequest::Sticker { descriptor } => {
            let bytes = include_bytes!("../fixtures/sticker.gif");
            ensure!(
                descriptor.url == sticker_url(&session.account)
                    && descriptor.expected_bytes == bytes.len() as u64
                    && descriptor.expected_md5 == hex(&wechat_protocol::crypto::md5(bytes))
                    && descriptor.expires_at.is_none(),
                "simulator_sticker_not_found"
            );
            Ok(json!(STANDARD.encode(bytes)))
        }
        MediaRequest::Upload {
            metadata,
            encrypted,
        } => {
            save_object(
                db,
                &session.account,
                &metadata,
                &STANDARD.decode(encrypted)?,
            )?;
            Ok(serde_json::to_value(metadata)?)
        }
        MediaRequest::Download { descriptor } => {
            let (raw, encrypted): (String, Vec<u8>) = db.query_row(
                "SELECT metadata,encrypted FROM media_objects WHERE account=?1 AND id=?2 AND quality=?3",
                params![session.account,descriptor.file_id,descriptor.quality.filetype()], |r| Ok((r.get(0)?,r.get(1)?)),
            ).context("simulator_media_not_found")?;
            let metadata: UploadedMedia = serde_json::from_str(&raw)?;
            ensure!(
                metadata.descriptor.aes_key == descriptor.aes_key,
                "simulator_media_key_mismatch"
            );
            let bytes = validate_object(&metadata, &encrypted)?;
            Ok(json!(STANDARD.encode(bytes)))
        }
        MediaRequest::Voice {
            server_id,
            length,
            offset,
        } => {
            let bytes: Vec<u8> = db
                .query_row(
                    "SELECT data FROM voice_objects WHERE account=?1 AND server_id=?2",
                    params![session.account, server_id.to_string()],
                    |r| r.get(0),
                )
                .context("simulator_media_not_found")?;
            ensure!(
                bytes.len() == length as usize && offset < length,
                "invalid_voice_offset"
            );
            let end = (offset as usize + 32 * 1024).min(bytes.len());
            Ok(json!(STANDARD.encode(&bytes[offset as usize..end])))
        }
        MediaRequest::Submit {
            destination,
            client_id,
            created_at,
            message_type,
            content,
            voice,
        } => submit_media(
            db,
            session,
            MediaSubmit {
                destination,
                client_id,
                created_at,
                message_type,
                content,
                voice,
            },
        ),
    }
}

struct MediaSubmit {
    destination: String,
    client_id: String,
    created_at: u32,
    message_type: u32,
    content: String,
    voice: Option<String>,
}

fn submit_media(db: &mut Connection, session: &Session, submit: MediaSubmit) -> Result<Value> {
    let MediaSubmit {
        destination,
        client_id,
        created_at,
        message_type,
        content,
        voice,
    } = submit;
    validate_destination(db, &session.account, &destination)?;
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 200
            && !client_id.chars().any(char::is_control)
            && created_at > 0
            && [3, 34, 43, 49].contains(&message_type)
            && !content.is_empty()
            && content.len() <= MAX_BODY,
        "invalid_media_send"
    );
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &destination,
            created_at,
            message_type,
            &content,
            &voice
        ))?)
    );
    let existing: Option<(String, Option<String>, bool)> = db
        .query_row(
            "SELECT hash,server_id,accepted FROM media_sends WHERE account=?1 AND client_id=?2",
            params![session.account, client_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((old, server_id, accepted)) = existing {
        ensure!(old == hash, "simulator_send_identity_conflict");
        return Ok(serde_json::to_value(SendReply {
            accepted,
            server_id,
            service_code: if accepted { 0 } else { -1 },
        })?);
    }
    let encoded = voice.map(|value| STANDARD.decode(value)).transpose()?;
    ensure!(
        (message_type == 34) == encoded.is_some(),
        "invalid_voice_payload"
    );
    if let Some(bytes) = &encoded {
        wechat_protocol::silk::decode(bytes)?;
    }
    let tx = db.transaction()?;
    let fault: String = tx.query_row(
        "SELECT fault FROM accounts WHERE id=?1",
        [&session.account],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE accounts SET fault='none' WHERE id=?1",
        [&session.account],
    )?;
    let (accepted, service_code) = inbound::parse_send_fault(&fault);
    let server_id = if accepted {
        let (server, _) = store_message(
            &tx,
            &session.account,
            message_type,
            &own(&session.account),
            &destination,
            (content.as_bytes(), "<msgsource/>"),
            created_at,
        )?;
        if let Some(bytes) = encoded {
            tx.execute(
                "INSERT INTO voice_objects VALUES(?1,?2,?3)",
                params![session.account, server, bytes],
            )?;
        }
        Some(server)
    } else {
        None
    };
    tx.execute(
        "INSERT INTO media_sends VALUES(?1,?2,?3,?4,?5)",
        params![session.account, client_id, hash, server_id, accepted],
    )?;
    tx.commit()?;
    if fault == "lost_acknowledgment" {
        bail!("simulated_lost_acknowledgment");
    }
    Ok(serde_json::to_value(SendReply {
        accepted,
        server_id,
        service_code,
    })?)
}
fn validate_object(metadata: &UploadedMedia, encrypted: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        metadata.descriptor.file_id.starts_with("simm_")
            && metadata.descriptor.file_id.len() <= 128
            && metadata.descriptor.aes_key.len() == 16
            && metadata.plaintext_bytes > 0
            && metadata.plaintext_bytes as usize <= wechat_core::MAX_SOURCE_BYTES
            && encrypted.len() == (metadata.plaintext_bytes as usize / 16 + 1) * 16,
        "invalid_simulator_media"
    );
    let bytes = wechat_protocol::media::decrypt_cdn(encrypted, &metadata.descriptor.aes_key)?;
    let md5 = hex(&wechat_protocol::crypto::md5(&bytes));
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    ensure!(
        bytes.len() == metadata.plaintext_bytes as usize
            && metadata.md5 == md5
            && metadata.sha256 == sha256
            && metadata.descriptor.expected_md5.as_deref() == Some(md5.as_str())
            && metadata.descriptor.expected_bytes == Some(bytes.len() as u64),
        "media_integrity_failed"
    );
    Ok(bytes)
}
fn save_object(
    db: &Connection,
    account: &str,
    metadata: &UploadedMedia,
    encrypted: &[u8],
) -> Result<()> {
    validate_object(metadata, encrypted)?;
    let previous: Option<String> = db
        .query_row(
            "SELECT metadata FROM media_objects WHERE account=?1 AND id=?2 AND quality=?3",
            params![
                account,
                metadata.descriptor.file_id,
                metadata.descriptor.quality.filetype()
            ],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(previous) = previous {
        let old: UploadedMedia = serde_json::from_str(&previous)?;
        ensure!(
            old.sha256 == metadata.sha256 && old.descriptor.aes_key == metadata.descriptor.aes_key,
            "simulator_media_identity_conflict"
        );
        return Ok(());
    }
    db.execute(
        "INSERT INTO media_objects VALUES(?1,?2,?3,?4,?5)",
        params![
            account,
            metadata.descriptor.file_id,
            metadata.descriptor.quality.filetype(),
            serde_json::to_string(metadata)?,
            encrypted
        ],
    )?;
    Ok(())
}
#[path = "upload_engine.rs"]
mod upload;

/// The simulator's file fixture, also announced by `file_upload_notice`.
const FILE_NAME: &str = "simulator-note.txt";
const FILE_BYTES: &[u8] = b"A file from the local AgentWechat simulator.\n";

pub(in crate::engine) struct ReceiveMediaParams<'a> {
    pub(in crate::engine) account: &'a str,
    pub(in crate::engine) peer: &'a str,
    pub(in crate::engine) kind: &'a str,
    pub(in crate::engine) sender: Option<&'a str>,
    pub(in crate::engine) reply_to: Option<&'a str>,
    pub(in crate::engine) self_sent: bool,
}

pub(super) fn parse_reply_to(
    reply_to: &str,
    created_at: u32,
) -> Result<wechat_protocol::media_send::MediaQuote> {
    let server_id = inbound::validate_reply_to(reply_to)?;
    wechat_protocol::media_send::MediaQuote::new(server_id, created_at)
}

fn attach_media_quote(
    xml: String,
    quote: Option<wechat_protocol::media_send::MediaQuote>,
) -> Result<String> {
    let Some(quote) = quote else {
        return Ok(xml);
    };
    let end = xml
        .rfind("</msg>")
        .context(wechat_error::codes::UNSUPPORTED_SIMULATOR_OPERATION)?;
    let ext = quote.to_string();
    let mut out = String::with_capacity(xml.len() + ext.len());
    out.push_str(&xml[..end]);
    out.push_str(&ext);
    out.push_str(&xml[end..]);
    Ok(out)
}

fn build_fixture_media(
    tx: &Connection,
    account: &str,
    peer: &str,
    kind: &str,
    sender: Option<&str>,
    app_fixture: Option<app_message_fixtures::Fixture>,
) -> Result<(u32, String, Option<Vec<u8>>)> {
    let image = image_bytes()?;
    if let Some(fixture) = app_fixture {
        return Ok((49, fixture.xml(sender.unwrap_or(peer)), None));
    }
    if kind == "chat_history" {
        return Ok((
            49,
            chat_history::message_xml(tx, account, peer, sender.unwrap_or(peer))?,
            None,
        ));
    }
    if kind == "sticker" {
        let bytes = include_bytes!("../fixtures/sticker.gif");
        return Ok((
            47,
            format!(
                "<msg><emoji cdnurl=\"{}\" len=\"{}\" md5=\"{}\" /></msg>",
                sticker_url(account),
                bytes.len(),
                hex(&wechat_protocol::crypto::md5(bytes))
            ),
            None,
        ));
    }
    if kind == "file_upload_notice" {
        let xml = upload::notice_xml(sender.unwrap_or(peer), FILE_NAME, FILE_BYTES.len());
        return Ok((49, xml, None));
    }
    if kind == "voice" {
        let pcm: Vec<i16> = (0..16000)
            .map(|n| ((n as f32 * 440.0 * std::f32::consts::TAU / 16000.0).sin() * 1800.0) as i16)
            .collect();
        let bytes = wechat_protocol::silk::encode(&pcm)?;
        return Ok((
            34,
            wechat_protocol::media_send::local_voice_xml(bytes.len(), 1000)?,
            Some(bytes),
        ));
    }
    let (bytes, quality, name) = match kind {
        "image" => (image, MediaQuality::Original, "simulator-image.png"),
        "video" => (
            include_bytes!("../fixtures/sample.mp4").to_vec(),
            MediaQuality::Video,
            "simulator-video.mp4",
        ),
        _ => (FILE_BYTES.to_vec(), MediaQuality::File, FILE_NAME),
    };
    let material = format!(
        "{:x}",
        Sha256::digest(format!("{account}:{kind}:{}", head(tx, account)?))
    );
    let prepared =
        PreparedUpload::with_material(&bytes, quality, name, peer, &[7; 16], &material[..32])?;
    let primary = fixture_object(tx, account, &prepared, quality, &bytes)?;
    let (message_type, xml) = if kind == "image" {
        let standard = fixture_object(tx, account, &prepared, MediaQuality::Standard, &bytes)?;
        let thumbnail = fixture_object(tx, account, &prepared, MediaQuality::Thumbnail, &bytes)?;
        (
            3,
            wechat_protocol::media_send::local_image_xml(&UploadedImage {
                original: Some(primary),
                standard,
                thumbnail,
            })?,
        )
    } else if kind == "video" {
        let thumbnail_bytes = image_bytes_as(image::ImageFormat::Jpeg)?;
        let thumbnail = fixture_object(
            tx,
            account,
            &prepared,
            MediaQuality::Thumbnail,
            &thumbnail_bytes,
        )?;
        let thumb_md5 = thumbnail.md5.clone();
        let xml = wechat_protocol::media_send::local_video_xml(
            &UploadedVideo {
                video: primary,
                thumbnail,
                original: None,
            },
            1,
        )?;
        // Incoming WeChat `<videomsg>` carries `cdnthumbmd5` so profile
        // hardlinks can be located by MD5 after sidecar asset rows prune.
        let xml = xml.replacen(
            "/></msg>",
            &format!(" cdnthumbmd5=\"{thumb_md5}\"/></msg>"),
            1,
        );
        (43, xml)
    } else {
        let xml = wechat_protocol::media_send::local_file_xml(peer, &primary)?;
        if kind == "uploaded_file" {
            (49, upload::name_notice(tx, account, peer, &xml)?)
        } else {
            (49, xml)
        }
    };
    Ok((message_type, xml, None))
}

pub(super) fn receive(db: &mut Connection, params: ReceiveMediaParams<'_>) -> Result<()> {
    let ReceiveMediaParams {
        account,
        peer,
        kind,
        sender,
        reply_to,
        self_sent,
    } = params;
    let envelope = if self_sent {
        validate_peer(peer)?;
        ensure!(sender.is_none(), "sender_requires_group");
        String::new()
    } else {
        validate_destination(db, account, peer)?;
        group_envelope(db, account, peer, sender)?
    };
    let app_fixture =
        serde_json::from_value::<app_message_fixtures::Fixture>(Value::String(kind.into())).ok();
    ensure!(
        [
            "image",
            "file",
            "video",
            "voice",
            "sticker",
            "chat_history",
            "file_upload_notice",
            "uploaded_file",
        ]
        .contains(&kind)
            || app_fixture.is_some(),
        "unsupported_simulator_media"
    );
    ensure!(
        reply_to.is_none() || matches!(kind, "image" | "voice" | "video" | "sticker"),
        wechat_error::codes::UNSUPPORTED_QUOTE_SEND_KIND
    );
    seed(db, account)?;
    let tx = db.transaction()?;
    let time = clock(&tx)?;
    let quote = reply_to
        .map(|server_id| parse_reply_to(server_id, time))
        .transpose()?;
    let (message_type, xml, voice) =
        build_fixture_media(&tx, account, peer, kind, sender, app_fixture)?;
    let xml = format!("{envelope}{}", attach_media_quote(xml, quote)?);
    let (from, to) = if self_sent {
        (own(account), peer.to_owned())
    } else {
        (peer.to_owned(), own(account))
    };
    let (server, command) = store_message(
        &tx,
        account,
        message_type,
        &from,
        &to,
        (xml.as_bytes(), "<msgsource/>"),
        time,
    )?;
    if let Some(bytes) = voice {
        tx.execute(
            "INSERT INTO voice_objects VALUES(?1,?2,?3)",
            params![account, server, bytes],
        )?;
    }
    if kind == "file_upload_notice" {
        upload::remember_notice(&tx, account, peer, &server)?;
    }
    append(&tx, account, &command)?;
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(())
}
fn fixture_object(
    db: &Connection,
    account: &str,
    original: &PreparedUpload,
    quality: MediaQuality,
    bytes: &[u8],
) -> Result<UploadedMedia> {
    let metadata = UploadedMedia {
        descriptor: MediaDescriptor {
            file_id: format!("simm_{}", original.file_key),
            aes_key: original.aes_key.clone(),
            quality,
            expected_bytes: Some(bytes.len() as u64),
            expected_md5: Some(hex(&wechat_protocol::crypto::md5(bytes))),
            strict_size: true,
            expires_at: None,
        },
        plaintext_bytes: bytes.len() as u32,
        md5: hex(&wechat_protocol::crypto::md5(bytes)),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        file_name: original.file_name.clone(),
        width: Some(256),
        height: Some(160),
    };
    let prepared = PreparedUpload::with_material(
        bytes,
        original.kind,
        &original.file_name,
        &original.destination,
        &original.aes_key,
        &original.file_key,
    )?;
    save_object(db, account, &metadata, &prepared.encrypted)?;
    Ok(metadata)
}
fn image_bytes() -> Result<Vec<u8>> {
    image_bytes_as(image::ImageFormat::Png)
}
fn image_bytes_as(format: image::ImageFormat) -> Result<Vec<u8>> {
    let image = image::RgbImage::from_fn(256, 160, |x, y| {
        image::Rgb([189, (70 + x / 4) as u8, (25 + y / 2) as u8])
    });
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format)?;
    Ok(out.into_inner())
}
fn sticker_url(account: &str) -> String {
    // Only metadata uses this approved host. Simulator retrieval is a local RPC
    // with exact fixture identity checks and never resolves or fetches this URL.
    format!("https://snsvideo.c2c.wechat.com/agentwechat-simulator/{account}/sticker.gif")
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn login(engine: &Engine, account: &str) -> Session {
        let challenge = engine
            .request(Request::StartLogin {
                account: account.into(),
                device: DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap(),
                computer_name: "fixture".into(),
                saved: false,
            })
            .unwrap();
        engine
            .control(Control::Login {
                account: account.into(),
                status: LoginStatus::Approved,
            })
            .unwrap();
        let reply: Authorization = serde_json::from_value(
            engine
                .request(Request::CompleteLogin {
                    challenge: challenge["id"].as_str().unwrap().into(),
                })
                .unwrap(),
        )
        .unwrap();
        Session {
            account: account.into(),
            generation: u64::from_le_bytes(reply.state.cookie.as_slice().try_into().unwrap()),
        }
    }
    #[test]
    fn fixture_bytes_are_account_scoped_and_integrity_checked() {
        let temp = wechat_platform::private_tempdir("sim-media-test-").unwrap();
        let engine = Engine::open(&temp.path().join("state.sqlite")).unwrap();
        let first = login(&engine, "first");
        let other = login(&engine, "other");
        for kind in ["image", "file", "video", "voice"] {
            engine
                .control(Control::ReceiveMedia {
                    account: first.account.clone(),
                    peer: "sim_mei".into(),
                    kind: kind.into(),
                    sender: None,
                    reply_to: None,
                    self_sent: false,
                })
                .unwrap();
        }
        let descriptor: MediaDescriptor = {
            let db = engine.db.lock().unwrap();
            let raw:String=db.query_row("SELECT metadata FROM media_objects WHERE account='first' AND quality=?1 LIMIT 1",[MediaQuality::Original.filetype()],|r|r.get(0)).unwrap();
            serde_json::from_str::<UploadedMedia>(&raw)
                .unwrap()
                .descriptor
                .clone()
        };
        let encoded = engine
            .request(Request::Media {
                session: first,
                request: MediaRequest::Download {
                    descriptor: descriptor.clone(),
                },
            })
            .unwrap();
        let bytes = STANDARD.decode(encoded.as_str().unwrap()).unwrap();
        assert_eq!(bytes, image_bytes().unwrap());
        assert!(engine
            .request(Request::Media {
                session: other,
                request: MediaRequest::Download {
                    descriptor: descriptor.clone()
                }
            })
            .is_err());
        let db = engine.db.lock().unwrap();
        let raw: String = db
            .query_row("SELECT metadata FROM media_objects LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut metadata: UploadedMedia = serde_json::from_str(&raw).unwrap();
        metadata.sha256 = "invalid".into();
        assert!(save_object(&db, "first", &metadata, &[0; 16]).is_err());
    }
    #[test]
    fn chat_history_items_reference_objects_the_simulator_serves() {
        let temp = wechat_platform::private_tempdir("sim-history-test-").unwrap();
        let engine = Engine::open(&temp.path().join("state.sqlite")).unwrap();
        let session = login(&engine, "first");
        engine
            .control(Control::ReceiveMedia {
                account: "first".into(),
                peer: "sim_mei".into(),
                kind: "chat_history".into(),
                sender: None,
                reply_to: None,
                self_sent: false,
            })
            .unwrap();
        let (xml, objects) = {
            let db = engine.db.lock().unwrap();
            let raw: String = db
                .query_row(
                    "SELECT command FROM messages WHERE account='first' ORDER BY sequence DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let payload = serde_json::from_str::<SyncCommand>(&raw).unwrap().payload;
            let objects: Vec<String> = db
                .prepare("SELECT metadata FROM media_objects WHERE account='first'")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (String::from_utf8_lossy(&payload).into_owned(), objects)
        };
        // An escaped record whose nested history is an element inside it, as clients send.
        assert!(xml.contains("<type>19</type><showtype>0</showtype>"));
        assert!(xml.contains("<recorditem>&lt;recordinfo&gt;"));
        assert!(xml.contains("&lt;recordxml&gt;&lt;recordinfo&gt;"));
        // The image and its thumbnail, the video and its thumbnail, and the file.
        assert_eq!(objects.len(), 5);
        for raw in objects {
            let descriptor = serde_json::from_str::<UploadedMedia>(&raw)
                .unwrap()
                .descriptor;
            let (id, key) = (&descriptor.file_id, hex(&descriptor.aes_key));
            assert!(
                xml.contains(&format!(
                    "&gt;{id}&lt;/cdndataurl&gt;&lt;cdndatakey&gt;{key}&lt;"
                )) || xml.contains(&format!(
                    "&gt;{id}&lt;/cdnthumburl&gt;&lt;cdnthumbkey&gt;{key}&lt;"
                )),
                "{id} is not referenced with its key"
            );
            engine
                .request(Request::Media {
                    session: session.clone(),
                    request: MediaRequest::Download { descriptor },
                })
                .unwrap();
        }
    }
    #[test]
    fn animated_sticker_fixture_is_checked_and_never_fetches_a_url() {
        let temp = wechat_platform::private_tempdir("sim-sticker-test-").unwrap();
        let engine = Engine::open(&temp.path().join("state.sqlite")).unwrap();
        let first = login(&engine, "first");
        let other = login(&engine, "other");
        let bytes = include_bytes!("../fixtures/sticker.gif");
        let descriptor = wechat_protocol::media::StickerDescriptor {
            url: sticker_url("first"),
            expected_bytes: bytes.len() as u64,
            expected_md5: hex(&wechat_protocol::crypto::md5(bytes)),
            expires_at: None,
        };
        let encoded = engine
            .request(Request::Media {
                session: first.clone(),
                request: MediaRequest::Sticker {
                    descriptor: descriptor.clone(),
                },
            })
            .unwrap();
        let decoded = STANDARD.decode(encoded.as_str().unwrap()).unwrap();
        let inspection = wechat_protocol::media::inspect_image(&decoded).unwrap();
        assert_eq!(inspection.content_type, "image/gif");
        assert_eq!(inspection.frames, 2);
        assert!(engine
            .request(Request::Media {
                session: other,
                request: MediaRequest::Sticker {
                    descriptor: descriptor.clone()
                },
            })
            .is_err());
        for (index, mut changed) in [descriptor.clone(), descriptor.clone()]
            .into_iter()
            .enumerate()
        {
            if index == 0 {
                changed.expected_bytes += 1;
            } else {
                changed.expected_md5 = "0".repeat(32);
            }
            assert!(engine
                .request(Request::Media {
                    session: first.clone(),
                    request: MediaRequest::Sticker {
                        descriptor: changed
                    },
                })
                .is_err());
        }
        let mut changed = descriptor;
        changed.url = "https://snsvideo.c2c.wechat.com/other".into();
        assert!(engine
            .request(Request::Media {
                session: first,
                request: MediaRequest::Sticker {
                    descriptor: changed
                },
            })
            .is_err());
    }
    #[test]
    fn media_acceptance_survives_a_lost_acknowledgment_without_duplicate_submission() {
        let temp = wechat_platform::private_tempdir("sim-media-send-").unwrap();
        let engine = Engine::open(&temp.path().join("state.sqlite")).unwrap();
        let session = login(&engine, "one");
        engine
            .control(Control::SendFault {
                account: "one".into(),
                fault: SendFault::LostAcknowledgment,
                service_code: None,
            })
            .unwrap();
        let send = || Request::Media {
            session: session.clone(),
            request: MediaRequest::Submit {
                destination: "sim_mei".into(),
                client_id: "durable-media-key".into(),
                created_at: INITIAL_TIME,
                message_type: 49,
                content: "<msg><appmsg><type>6</type></appmsg></msg>".into(),
                voice: None,
            },
        };
        assert!(engine.request(send()).is_err());
        let first = engine.request(send()).unwrap();
        let second = engine.request(send()).unwrap();
        assert_eq!(first, second);
        assert_eq!(first["accepted"], true);
        let db = engine.db.lock().unwrap();
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM media_sends WHERE account='one'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn receive_media_group_emits_distinct_grouped_items_and_supports_recall() {
        let temp = wechat_platform::private_tempdir("sim-media-group-").unwrap();
        let engine = Engine::open(&temp.path().join("state.sqlite")).unwrap();
        let session = login(&engine, "first");
        let reply = engine
            .control(Control::ReceiveMediaGroup {
                account: "first".into(),
                peer: "sim_mei".into(),
                items: vec![
                    MediaGroupSeedItem {
                        kind: "image".into(),
                        art: Some("sunset".into()),
                    },
                    MediaGroupSeedItem {
                        kind: "video".into(),
                        art: Some("forest".into()),
                    },
                    MediaGroupSeedItem {
                        kind: "image".into(),
                        art: Some("coffee".into()),
                    },
                ],
                sender: None,
                group_id: None,
                count: None,
                self_sent: false,
                reply_to: None,
            })
            .unwrap();
        let group_id = reply["group_id"].as_str().unwrap().to_owned();
        let server_ids: Vec<String> = reply["server_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(server_ids.len(), 3);
        let payloads: Vec<String> = {
            let db = engine.db.lock().unwrap();
            let mut stmt = db
                .prepare("SELECT command FROM messages WHERE account='first' ORDER BY sequence ASC")
                .unwrap();
            let rows: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|raw| {
                    String::from_utf8_lossy(
                        &serde_json::from_str::<SyncCommand>(&raw.unwrap())
                            .unwrap()
                            .payload,
                    )
                    .into_owned()
                })
                .collect();
            rows
        };
        let expected_tag = format!(
            "<extcommoninfo><groupinfo><type>1</type><id>{group_id}</id><count>3</count></groupinfo></extcommoninfo>"
        );
        let grouped_payloads: Vec<&String> = payloads
            .iter()
            .filter(|xml| xml.contains(&expected_tag))
            .collect();
        assert_eq!(grouped_payloads.len(), 3);
        let descriptors: Vec<MediaDescriptor> = {
            let db = engine.db.lock().unwrap();
            let mut stmt = db
                .prepare("SELECT metadata FROM media_objects WHERE account='first'")
                .unwrap();
            let rows: Vec<MediaDescriptor> = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|raw| {
                    serde_json::from_str::<UploadedMedia>(&raw.unwrap())
                        .unwrap()
                        .descriptor
                })
                .collect();
            rows
        };
        assert_eq!(descriptors.len(), 8);
        for descriptor in descriptors {
            engine
                .request(Request::Media {
                    session: session.clone(),
                    request: MediaRequest::Download { descriptor },
                })
                .unwrap();
        }
        engine
            .control(Control::RecallMessage {
                account: "first".into(),
                peer: "sim_mei".into(),
                server_id: server_ids[1].clone(),
                replacement_text: Some("Mei recalled a message".into()),
                sender: None,
            })
            .unwrap();
        let last_payload = {
            let db = engine.db.lock().unwrap();
            let raw: String = db
                .query_row(
                    "SELECT command FROM messages WHERE account='first' ORDER BY sequence DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            String::from_utf8_lossy(&serde_json::from_str::<SyncCommand>(&raw).unwrap().payload)
                .into_owned()
        };
        assert!(last_payload.contains("<sysmsg type=\"revokemsg\">"));
        assert!(last_payload.contains(&format!("<newmsgid>{}</newmsgid>", server_ids[1])));
        assert!(last_payload.contains("<replacemsg>Mei recalled a message</replacemsg>"));
    }
}
