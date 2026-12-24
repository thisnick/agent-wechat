use super::*;

#[cfg(test)]
pub(crate) fn parse_quote_reference(
    message_id: Option<String>,
    server_id: Option<String>,
) -> Result<Option<wechat_core::QuoteSendReference>> {
    parse_quote_reference_with_partial(message_id, server_id, None, None)
}

pub(crate) fn parse_quote_reference_with_partial(
    message_id: Option<String>,
    server_id: Option<String>,
    quote_text: Option<String>,
    quote_occurrence: Option<u32>,
) -> Result<Option<wechat_core::QuoteSendReference>> {
    if message_id.is_none() && server_id.is_none() {
        if quote_text.is_some() || quote_occurrence.is_some() {
            bail!("--quote-text requires --quote-message-id or --quote-server-id");
        }
        return Ok(None);
    }
    if let Some(ref message_id) = message_id {
        if message_id.is_empty() || message_id.len() > 8192 {
            bail!("--quote-message-id must be a non-empty message ID");
        }
    }
    if let Some(ref server_id) = server_id {
        if server_id
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0)
            .is_none_or(|value| value.to_string() != *server_id)
        {
            bail!("--quote-server-id must be an exact positive server ID");
        }
    }
    let partial = match quote_text {
        Some(text) => {
            if text.is_empty()
                || text.len() > 16 * 1024
                || text.chars().any(|c| {
                    (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                        || matches!(c, '\u{fffe}' | '\u{ffff}')
                })
            {
                bail!("--quote-text must be non-empty text within 16 KiB");
            }
            let occurrence = match quote_occurrence {
                Some(0) => bail!("--quote-occurrence must be at least 1"),
                Some(n) => Some(n - 1),
                None => None,
            };
            Some(wechat_core::QuotePartialSelection { text, occurrence })
        }
        None => {
            if quote_occurrence.is_some() {
                bail!("--quote-occurrence requires --quote-text");
            }
            None
        }
    };
    Ok(Some(wechat_core::QuoteSendReference {
        message_id,
        server_id,
        partial,
    }))
}

pub(crate) fn receipt(
    config: &settings::File,
    r: &Remote,
    target: &str,
    kind: &str,
    hash: &str,
    key: &str,
    server_id: Option<&str>,
) -> Result<(PathBuf, Value)> {
    media_receipt(
        config, r, target, kind, hash, key, server_id, None, None, None,
    )
}
#[allow(clippy::too_many_arguments)]
pub(super) fn media_receipt(
    config: &settings::File,
    r: &Remote,
    target: &str,
    kind: &str,
    hash: &str,
    key: &str,
    server_id: Option<&str>,
    video_quality: Option<&str>,
    image_quality: Option<&str>,
    quote: Option<&wechat_core::QuoteSendReference>,
) -> Result<(PathBuf, Value)> {
    if key.is_empty() || key.len() > 200 || key.chars().any(char::is_control) {
        bail!("invalid idempotency key");
    }
    let directory = config
        .path
        .parent()
        .context("client config location missing")?
        .join("receipts");
    ensure_private_user_dir(&directory, "receipt directory")?;
    let path = directory.join(format!(
        "{:x}.json",
        Sha256::digest(format!("{}\0{}\0{key}", r.base, r.account()?).as_bytes())
    ));
    let target_field = match kind {
        "message_recall" => "messageId",
        "message_recall_batch" => "messages",
        _ => "threadId",
    };
    let mut value = json!({"schemaVersion":1,"endpoint":r.base.as_str(),"accountId":r.account()?,"kind":kind,"sourceSha256":hash,"idempotencyKey":key,"state":"prepared"});
    value[target_field] = json!(target);
    if let Some(quality) = video_quality {
        value["videoQuality"] = json!(quality);
    }
    if let Some(quality) = image_quality {
        value["imageQuality"] = json!(quality);
    }
    if let Some(server_id) = server_id {
        value["serverId"] = json!(server_id);
    }
    if let Some(quote) = quote {
        value["quote"] = serde_json::to_value(quote)?;
    }
    if path.exists() {
        let existing: Value = serde_json::from_slice(&private_input(&path, 65536)?)?;
        for field in [
            "endpoint",
            "accountId",
            target_field,
            "kind",
            "sourceSha256",
            "idempotencyKey",
            "serverId",
            "videoQuality",
            "imageQuality",
            "quote",
        ] {
            if existing[field] != value[field] {
                bail!("idempotency_conflict: receipt input changed");
            }
        }
        return Ok((path, existing));
    }
    private_output(&path, &serde_json::to_vec(&value)?)?;
    Ok((path, value))
}

#[allow(clippy::too_many_arguments)] // CLI send options and prepared payload.
pub(super) async fn submit_payload(
    r: &Remote,
    config: &settings::File,
    thread: String,
    kind: &str,
    bytes: Vec<u8>,
    name: Option<String>,
    structured_text: bool,
    video_quality: Option<String>,
    image_quality: Option<String>,
    quote: Option<&wechat_core::QuoteSendReference>,
    key: Option<String>,
    detach: bool,
    wait: u64,
) -> Result<(Value, bool)> {
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let key = key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let video_quality = (kind == "video").then(|| video_quality.unwrap_or_else(|| "normal".into()));
    // `standard` is the same request as leaving the option out, so only
    // `original` is recorded and sent. Receipts written before the option
    // existed then still match.
    let image_quality = image_quality.filter(|quality| kind == "image" && quality == "original");
    let media_quote = matches!(kind, "image" | "video" | "voice")
        .then_some(quote)
        .flatten();
    let (path, mut receipt) = media_receipt(
        config,
        r,
        &thread,
        kind,
        &hash,
        &key,
        None,
        video_quality.as_deref(),
        image_quality.as_deref(),
        media_quote,
    )?;
    eprintln!("Submission receipt: {}", path.display());
    if receipt["resourceId"].is_string() {
        let value = r
            .get(&query(
                r.path("sends/by-idempotency-key")?,
                &[("key", Some(key))],
            ))
            .await?;
        let mut value = value;
        value["receiptPath"] = json!(path);
        return Ok((value, true));
    }
    let (mut result, resource) = if kind == "text" || kind == "share" || kind == "contact_card" {
        (
            r.request(
                reqwest::Method::POST,
                &r.path("sends")?,
                Some(
                    if kind == "share" || kind == "contact_card" || structured_text {
                        serde_json::from_slice(&bytes)?
                    } else {
                        json!({"threadId":thread,"text":std::str::from_utf8(&bytes)?})
                    },
                ),
                Some(&key),
            )
            .await
            .with_context(|| {
                format!(
                    "submission response unavailable; inspect original receipt {}",
                    path.display()
                )
            })?,
            crate::wait::Polled::Send,
        )
    } else {
        let source_id = if let Some(id) = receipt["sourceId"].as_str() {
            id.to_string()
        } else {
            let source = r
                .upload(bytes, name.as_deref().context("source name missing")?)
                .await?;
            let id = source["id"]
                .as_str()
                .context("upload identity missing")?
                .to_string();
            receipt["sourceId"] = json!(id);
            write_replace(&path, &receipt)?;
            id
        };
        (
            r.request(
                reqwest::Method::POST,
                &r.path("sends")?,
                Some({
                    let mut request = json!({"threadId":thread,"kind":kind,"sourceId":source_id});
                    if let Some(quality) = video_quality {
                        request["videoQuality"] = quality.into();
                    }
                    if let Some(quality) = image_quality {
                        request["imageQuality"] = quality.into();
                    }
                    if let Some(quote) = media_quote {
                        request["quote"] = serde_json::to_value(quote)?;
                    }
                    request
                }),
                Some(&key),
            )
            .await
            .with_context(|| {
                format!(
                    "submission response unavailable; inspect original receipt {}",
                    path.display()
                )
            })?,
            crate::wait::Polled::MediaJob,
        )
    };
    receipt["resourceId"] = result["id"].clone();
    receipt["state"] = json!("accepted_by_daemon");
    write_replace(&path, &receipt)?;
    result = wait_resource(r, result, resource, if detach { 0 } else { wait }).await?;
    result["receiptPath"] = json!(path);
    Ok((result, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_receipt_binds_quote_and_preserves_unquoted_receipts() {
        let temp = tempfile::tempdir().unwrap();
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse("http://127.0.0.1:1/").unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        let config = settings::File {
            path: temp.path().join("client.toml"),
            settings: Default::default(),
        };
        let quote_a = wechat_core::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: Some("101".into()),
            partial: None,
        };
        let quote_b = wechat_core::QuoteSendReference {
            message_id: Some("msg_2".into()),
            server_id: Some("102".into()),
            partial: None,
        };
        let make = |key, quote: Option<&wechat_core::QuoteSendReference>| {
            media_receipt(
                &config,
                &remote,
                "filehelper",
                "image",
                "source-sha",
                key,
                None,
                None,
                None,
                quote,
            )
        };
        let (_, plain) = make("plain-key", None).unwrap();
        assert!(plain.get("quote").is_none());
        assert!(make("plain-key", None).is_ok());
        assert!(make("plain-key", Some(&quote_a))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));

        let (_, quoted) = make("quoted-key", Some(&quote_a)).unwrap();
        assert_eq!(
            quoted["quote"],
            json!({"messageId": "msg_1", "serverId": "101"})
        );
        assert!(make("quoted-key", Some(&quote_a)).is_ok());
        assert!(make("quoted-key", None)
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(make("quoted-key", Some(&quote_b))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));

        let (_, voice_quoted) = media_receipt(
            &config,
            &remote,
            "filehelper",
            "voice",
            "source-sha",
            "voice-quoted-key",
            None,
            None,
            None,
            Some(&quote_a),
        )
        .unwrap();
        assert_eq!(voice_quoted["kind"], "voice");
        assert_eq!(voice_quoted["quote"]["serverId"], "101");
        assert!(media_receipt(
            &config,
            &remote,
            "filehelper",
            "voice",
            "source-sha",
            "voice-quoted-key",
            None,
            None,
            None,
            None,
        )
        .unwrap_err()
        .to_string()
        .contains("idempotency_conflict"));
        assert!(media_receipt(
            &config,
            &remote,
            "filehelper",
            "voice",
            "source-sha",
            "voice-quoted-key",
            None,
            None,
            None,
            Some(&quote_b),
        )
        .unwrap_err()
        .to_string()
        .contains("idempotency_conflict"));
    }

    #[test]
    fn media_receipt_matches_legacy_both_fields_and_omits_absent_single_id_fields() {
        let temp = tempfile::tempdir().unwrap();
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse("http://127.0.0.1:1/").unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        let config = settings::File {
            path: temp.path().join("client.toml"),
            settings: Default::default(),
        };
        let both = wechat_core::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: Some("101".into()),
            partial: None,
        };
        let msg_only = wechat_core::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: None,
            partial: None,
        };
        let srv_only = wechat_core::QuoteSendReference {
            message_id: None,
            server_id: Some("101".into()),
            partial: None,
        };
        let make = |key, quote: Option<&wechat_core::QuoteSendReference>| {
            media_receipt(
                &config,
                &remote,
                "filehelper",
                "image",
                "source-sha",
                key,
                None,
                None,
                None,
                quote,
            )
        };
        let (quoted_path, _) = make("quoted-key", Some(&both)).unwrap();
        let legacy_receipt = json!({
            "schemaVersion": 1,
            "endpoint": "http://127.0.0.1:1/",
            "accountId": "synthetic",
            "threadId": "filehelper",
            "kind": "image",
            "sourceSha256": "source-sha",
            "idempotencyKey": "quoted-key",
            "state": "prepared",
            "quote": {"messageId": "msg_1", "serverId": "101"},
        });
        std::fs::write(&quoted_path, serde_json::to_vec(&legacy_receipt).unwrap()).unwrap();
        assert!(make("quoted-key", Some(&both)).is_ok());
        assert!(make("quoted-key", Some(&msg_only))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(make("quoted-key", Some(&srv_only))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));

        let (_, msg_receipt) = make("msg-only-key", Some(&msg_only)).unwrap();
        assert_eq!(msg_receipt["quote"], json!({"messageId": "msg_1"}));
        assert!(msg_receipt["quote"].get("serverId").is_none());
        assert!(make("msg-only-key", Some(&msg_only)).is_ok());
        assert!(make("msg-only-key", Some(&both))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));

        let (_, srv_receipt) = make("srv-only-key", Some(&srv_only)).unwrap();
        assert_eq!(srv_receipt["quote"], json!({"serverId": "101"}));
        assert!(srv_receipt["quote"].get("messageId").is_none());
        assert!(make("srv-only-key", Some(&srv_only)).is_ok());
        assert!(make("srv-only-key", Some(&both))
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
    }

    #[test]
    fn parse_quote_reference_accepts_either_or_both_and_validates_fields() {
        assert_eq!(parse_quote_reference(None, None).unwrap(), None);
        let msg_only = parse_quote_reference(Some("msg_1".into()), None)
            .unwrap()
            .unwrap();
        assert_eq!(msg_only.message_id.as_deref(), Some("msg_1"));
        assert_eq!(msg_only.server_id, None);
        let srv_only = parse_quote_reference(None, Some("42".into()))
            .unwrap()
            .unwrap();
        assert_eq!(srv_only.message_id, None);
        assert_eq!(srv_only.server_id.as_deref(), Some("42"));
        let both = parse_quote_reference(Some("msg_1".into()), Some("42".into()))
            .unwrap()
            .unwrap();
        assert_eq!(both.message_id.as_deref(), Some("msg_1"));
        assert_eq!(both.server_id.as_deref(), Some("42"));

        for bad in ["", "0", "01", "+1", "18446744073709551616", "not-a-num"] {
            assert!(parse_quote_reference(Some("msg_1".into()), Some(bad.into())).is_err());
            assert!(parse_quote_reference(None, Some(bad.into())).is_err());
        }
        assert!(parse_quote_reference(Some(String::new()), Some("42".into())).is_err());
        assert!(parse_quote_reference(Some(String::new()), None).is_err());
        assert!(parse_quote_reference(Some("a".repeat(8193)), None).is_err());
    }

    #[tokio::test]
    async fn voice_send_forwards_quote_to_daemon_and_receipt() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut captured_send_body = None;
            for step in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = std::str::from_utf8(&raw[..header_end]).unwrap();
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_len {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                }
                let body = &raw[header_end..header_end + content_len];
                let reply = if step == 0 {
                    r#"{"id":"src_voice_1"}"#
                } else {
                    captured_send_body = Some(serde_json::from_slice::<Value>(body).unwrap());
                    r#"{"id":"job_voice_1","kind":"send","state":"queued"}"#
                };
                let resp = format!(
                    "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
            }
            captured_send_body.unwrap()
        });

        let temp = tempfile::tempdir().unwrap();
        let voice_path = temp.path().join("note.wav");
        std::fs::write(&voice_path, b"synthetic-voice-bytes").unwrap();
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        let config = settings::File {
            path: temp.path().join("client.toml"),
            settings: Default::default(),
        };
        let result = send(
            &remote,
            &config,
            "filehelper".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            Some("msg_quoted".into()),
            Some("9000000000000000101".into()),
            vec![],
            false,
            None,
            None,
            None,
            None,
            None,
            Some(voice_path),
            Some("voice-quote-cli-key".into()),
            true,
            0,
        )
        .await
        .unwrap();
        let sent_body = server.await.unwrap();
        assert_eq!(result["id"], "job_voice_1");
        let receipt_path = result["receiptPath"].as_str().unwrap();
        let saved_receipt: Value =
            serde_json::from_slice(&std::fs::read(receipt_path).unwrap()).unwrap();
        assert_eq!(saved_receipt["kind"], "voice");
        assert_eq!(saved_receipt["resourceId"], "job_voice_1");
        assert_eq!(
            saved_receipt["quote"],
            json!({
                "messageId": "msg_quoted",
                "serverId": "9000000000000000101",
            })
        );
        assert_eq!(
            sent_body,
            json!({
                "threadId": "filehelper",
                "kind": "voice",
                "sourceId": "src_voice_1",
                "quote": {
                    "messageId": "msg_quoted",
                    "serverId": "9000000000000000101",
                }
            })
        );
    }

    #[tokio::test]
    async fn text_send_forwards_single_or_both_quote_ids_without_null_fields() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut captured = Vec::new();
            for step in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = std::str::from_utf8(&raw[..header_end]).unwrap();
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_len {
                    let n = socket.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                }
                let body = &raw[header_end..header_end + content_len];
                captured.push(serde_json::from_slice::<Value>(body).unwrap());
                let reply = format!(r#"{{"id":"send_{step}","state":"queued"}}"#);
                let resp = format!(
                    "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
            }
            captured
        });

        let temp = tempfile::tempdir().unwrap();
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&format!("http://{addr}/")).unwrap(),
            "synthetic-token",
            Some("synthetic".into()),
        );
        let config = settings::File {
            path: temp.path().join("client.toml"),
            settings: Default::default(),
        };
        let cases = [
            ("text-both", Some("msg_1"), Some("101")),
            ("text-msg-only", Some("msg_1"), None),
            ("text-srv-only", None, Some("101")),
        ];
        let mut receipt_hashes = Vec::new();
        for (key, msg_id, srv_id) in cases {
            let result = send(
                &remote,
                &config,
                "filehelper".into(),
                None,
                None,
                None,
                None,
                None,
                Some("Reply".into()),
                msg_id.map(str::to_owned),
                srv_id.map(str::to_owned),
                vec![],
                false,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(key.into()),
                true,
                0,
            )
            .await
            .unwrap();
            let saved: Value = serde_json::from_slice(
                &std::fs::read(result["receiptPath"].as_str().unwrap()).unwrap(),
            )
            .unwrap();
            receipt_hashes.push(saved["sourceSha256"].as_str().unwrap().to_owned());
        }
        let bodies = server.await.unwrap();
        assert_eq!(
            bodies[0],
            json!({"kind":"text","threadId":"filehelper","text":"Reply","quote":{"messageId":"msg_1","serverId":"101"}})
        );
        assert_eq!(
            bodies[1],
            json!({"kind":"text","threadId":"filehelper","text":"Reply","quote":{"messageId":"msg_1"}})
        );
        assert!(bodies[1]["quote"].get("serverId").is_none());
        assert_eq!(
            bodies[2],
            json!({"kind":"text","threadId":"filehelper","text":"Reply","quote":{"serverId":"101"}})
        );
        assert!(bodies[2]["quote"].get("messageId").is_none());
        let expected_legacy_text_sha = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "kind": "text",
                    "threadId": "filehelper",
                    "text": "Reply",
                    "quote": {"messageId": "msg_1", "serverId": "101"},
                }))
                .unwrap()
            )
        );
        assert_eq!(receipt_hashes[0], expected_legacy_text_sha);
        assert_ne!(receipt_hashes[1], receipt_hashes[0]);
        assert_ne!(receipt_hashes[2], receipt_hashes[0]);
        assert_ne!(receipt_hashes[1], receipt_hashes[2]);
    }
}
