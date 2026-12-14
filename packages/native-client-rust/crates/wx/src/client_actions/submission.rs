use super::*;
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
    image_group: Option<&str>,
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
    let target_field = if kind == "message_recall" {
        "messageId"
    } else {
        "threadId"
    };
    let mut value = json!({"schemaVersion":1,"endpoint":r.base.as_str(),"accountId":r.account()?,"kind":kind,"sourceSha256":hash,"idempotencyKey":key,"state":"prepared"});
    value[target_field] = json!(target);
    if let Some(quality) = video_quality {
        value["videoQuality"] = json!(quality);
    }
    if let Some(quality) = image_quality {
        value["imageQuality"] = json!(quality);
    }
    if let Some(group) = image_group {
        value["imageGroup"] = json!(group);
    }
    if let Some(server_id) = server_id {
        value["serverId"] = json!(server_id);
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
            "imageGroup",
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
    image_group: Option<String>,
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
        image_group.as_deref(),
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
                    if let Some(group) = image_group {
                        request["imageGroup"] = group.into();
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
