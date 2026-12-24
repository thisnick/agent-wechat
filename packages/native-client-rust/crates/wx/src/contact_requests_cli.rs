use super::*;

#[derive(Args, Clone, Default)]
pub(crate) struct ContactRemarkOptions {
    /// Set your private name for this contact; outer spaces are removed. Change privacy or labels in a separate command.
    #[arg(long, conflicts_with_all = ["clear_remark", "chats_only", "hide_my_posts", "hide_their_posts"])]
    pub(crate) remark: Option<String>,
    /// Clear your private name for this contact.
    #[arg(long, conflicts_with_all = ["chats_only", "hide_my_posts", "hide_their_posts"])]
    pub(crate) clear_remark: bool,
}

/// The private description and remark image part of `wx contacts set`.
#[derive(Args, Clone, Default)]
pub(crate) struct ContactNoteOptions {
    /// Set your private description of this contact, up to 4,096 bytes; outer spaces are removed.
    /// Change other settings in a separate command.
    #[arg(long, conflicts_with = "clear_description")]
    pub(crate) description: Option<String>,
    /// Clear your private description of this contact.
    #[arg(long)]
    pub(crate) clear_description: bool,
    /// Set or replace your private image for this contact from this JPEG, PNG, WebP or GIF file
    /// (up to 10 MiB; `-` reads standard input). Change other settings in a separate command.
    /// This returns when WeChat has the image; `--wait` and `--detach` don't change that.
    #[arg(long, value_name = "PATH", conflicts_with = "clear_remark_image")]
    pub(crate) remark_image: Option<PathBuf>,
    /// Remove your private image for this contact.
    #[arg(long)]
    pub(crate) clear_remark_image: bool,
}

#[derive(Args, Clone, Copy, Default)]
pub(crate) struct ContactPrivacyOptions {
    /// Whether to restrict this relationship to chats (true or false).
    #[arg(long, action = clap::ArgAction::Set)]
    pub(crate) chats_only: Option<bool>,
    /// Whether to hide your posts from this contact (true or false).
    #[arg(long, action = clap::ArgAction::Set)]
    pub(crate) hide_my_posts: Option<bool>,
    /// Whether to hide this contact's posts (true or false).
    #[arg(long, action = clap::ArgAction::Set)]
    pub(crate) hide_their_posts: Option<bool>,
}

pub async fn requests(
    r: &Remote,
    config: &settings::File,
    command: ContactRequestCommand,
) -> Result<Value> {
    match command {
        ContactRequestCommand::List {
            direction,
            actionable,
            search,
            limit,
            cursor,
        } => {
            r.get(&query(
                r.path("contact-requests")?,
                &[
                    ("direction", direction),
                    ("actionable", actionable.then(|| "true".into())),
                    ("search", search),
                    ("limit", limit.map(|n| n.to_string())),
                    ("cursor", cursor),
                ],
            ))
            .await
        }
        ContactRequestCommand::Get { id } => {
            r.get(&r.path(&format!("contact-requests/{}", encode(&id)))?)
                .await
        }
        ContactRequestCommand::Send {
            recipient_ref,
            message,
            privacy,
            options,
        } => {
            let mut body = json!({"recipientRef":recipient_ref,"message":message});
            if let Some(value) = privacy_value(privacy) {
                body["privacy"] = value;
            }
            client_actions::mutation(
                r,
                config,
                reqwest::Method::POST,
                "contact-requests",
                body,
                options,
            )
            .await
        }
        ContactRequestCommand::Accept {
            id,
            expected_version,
            privacy,
            options,
        } => {
            let mut body = json!({"expectedVersion":expected_version});
            if let Some(value) = privacy_value(privacy) {
                body["privacy"] = value;
            }
            client_actions::mutation(
                r,
                config,
                reqwest::Method::POST,
                &format!("contact-requests/{}/accept", encode(&id)),
                body,
                options,
            )
            .await
        }
        ContactRequestCommand::Delete {
            id,
            expected_version,
            options,
        } => {
            client_actions::setting(
                r,
                reqwest::Method::DELETE,
                &format!("contact-requests/{}", encode(&id)),
                json!({"expectedVersion":expected_version}),
                options,
            )
            .await
        }
    }
}

fn partial_privacy(options: ContactPrivacyOptions) -> Option<Value> {
    let mut privacy = serde_json::Map::new();
    for (name, value) in [
        ("chatsOnly", options.chats_only),
        ("hideMyPosts", options.hide_my_posts),
        ("hideTheirPosts", options.hide_their_posts),
    ] {
        if let Some(value) = value {
            privacy.insert(name.into(), json!(value));
        }
    }
    (!privacy.is_empty()).then_some(Value::Object(privacy))
}
fn privacy_value(options: ContactPrivacyOptions) -> Option<Value> {
    partial_privacy(options).map(|_| {
        json!({
            "chatsOnly":options.chats_only.unwrap_or(false),
            "hideMyPosts":options.hide_my_posts.unwrap_or(false),
            "hideTheirPosts":options.hide_their_posts.unwrap_or(false),
        })
    })
}

fn checked_privacy(value: &Value) -> Result<Value> {
    let mut privacy = serde_json::Map::new();
    for name in ["chatsOnly", "hideMyPosts", "hideTheirPosts"] {
        privacy.insert(
            name.into(),
            json!(value[name]
                .as_bool()
                .context("incomplete contact privacy snapshot")?),
        );
    }
    Ok(Value::Object(privacy))
}
/// The remark part of the caller's input: a trimmed string, or `null` to clear.
fn remark_input(options: ContactRemarkOptions) -> Option<Value> {
    if options.clear_remark {
        return Some(json!({"remark":null}));
    }
    options.remark.map(|text| {
        let text = text.trim();
        json!({"remark":if text.is_empty() { Value::Null } else { json!(text) }})
    })
}
/// The description part of the caller's input: a trimmed string, or `null` to
/// clear.
fn description_input(options: &ContactNoteOptions) -> Option<Value> {
    if options.clear_description {
        return Some(json!({"description":null}));
    }
    options.description.as_deref().map(|text| {
        let text = text.trim().replace("\r\n", "\n");
        json!({"description":if text.is_empty() { Value::Null } else { json!(text) }})
    })
}
fn checked_description(value: &Value) -> Result<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(text) if wechat_core::validate_contact_description(text).is_ok() => {
            Ok(json!(text))
        }
        _ => bail!("invalid contact description"),
    }
}
fn checked_remark(value: &Value) -> Result<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(text)
            if text.len() <= wechat_core::MAX_CONTACT_REMARK_BYTES
                && !text.chars().any(char::is_control)
                && text.trim() == text =>
        {
            Ok(json!(text))
        }
        _ => bail!("invalid contact remark"),
    }
}
/// A saved label ID list: distinct non-zero IDs.
fn checked_label_ids(value: &Value) -> Result<Value> {
    let ids = value.as_array().context("invalid contact labels")?;
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        let id = id
            .as_u64()
            .filter(|id| *id != 0 && *id < u64::from(u32::MAX))
            .context("invalid contact label ID")?;
        if !seen.insert(id) || seen.len() > 4096 {
            bail!("invalid contact labels");
        }
    }
    Ok(value.clone())
}
fn checked_update_body(value: &Value) -> Result<Value> {
    let version = value["expectedVersion"]
        .as_str()
        .filter(|value| !value.is_empty())
        .context("missing contact version")?;
    if version.len() > 4096 || version.chars().any(char::is_control) {
        bail!("invalid contact version");
    }
    let body = if value.get("remark").is_some() {
        json!({"remark":checked_remark(&value["remark"])?,"expectedVersion":version})
    } else if value.get("description").is_some() {
        json!({"description":checked_description(&value["description"])?,"expectedVersion":version})
    } else if value.get("labelIds").is_some() {
        json!({"labelIds":checked_label_ids(&value["labelIds"])?,"expectedVersion":version})
    } else if let Some(field) = ["starred", "blocked"]
        .into_iter()
        .find(|f| value.get(*f).is_some())
    {
        let on = value[field].as_bool().context("invalid contact setting")?;
        json!({field:on,"expectedVersion":version})
    } else {
        json!({"privacy":checked_privacy(&value["privacy"])?,"expectedVersion":version})
    };
    if &body != value {
        bail!("invalid saved contact update");
    }
    Ok(body)
}
/// The star and block part of `wx contacts set`.
#[derive(Args, Clone, Copy, Default)]
pub(crate) struct ContactMarkOptions {
    /// Star (true) or unstar (false) this contact. Change other settings in a separate command.
    #[arg(long, action = clap::ArgAction::Set)]
    pub(crate) starred: Option<bool>,
    /// Block (true) or unblock (false) this contact; it stays in `wx contacts list`. Change other
    /// settings in a separate command.
    #[arg(long, action = clap::ArgAction::Set)]
    pub(crate) blocked: Option<bool>,
}

/// The change `wx contacts set` asks for: privacy settings, the remark, the
/// description, the remark image, labels, a star or a block.
pub(crate) struct ContactChange {
    pub(crate) privacy: ContactPrivacyOptions,
    pub(crate) remark: ContactRemarkOptions,
    pub(crate) notes: ContactNoteOptions,
    pub(crate) labels: contact_labels_cli::ContactLabelOptions,
    pub(crate) marks: ContactMarkOptions,
}

/// What one `wx contacts set` sends.
enum CallerChange {
    /// Fields of the contact, changed against its version.
    Fields(Value),
    /// A new remark image from this file.
    SetRemarkImage(PathBuf),
    RemoveRemarkImage,
}

/// The caller's input for one change. Privacy, the remark, the description,
/// the remark image, labels, star and block are separate WeChat requests, so
/// one command changes one of them.
fn caller_change(change: ContactChange) -> Result<CallerChange> {
    let fields = [
        description_input(&change.notes),
        partial_privacy(change.privacy),
        remark_input(change.remark),
        change.labels.input(),
        change.marks.starred.map(|on| json!({"starred":on})),
        change.marks.blocked.map(|on| json!({"blocked":on})),
    ];
    let mut supplied = fields
        .into_iter()
        .flatten()
        .map(CallerChange::Fields)
        .chain(
            change
                .notes
                .remark_image
                .map(CallerChange::SetRemarkImage)
                .or(change
                    .notes
                    .clear_remark_image
                    .then_some(CallerChange::RemoveRemarkImage)),
        );
    let Some(input) = supplied.next() else {
        bail!("supply a privacy setting, a remark, a description, a remark image, labels, a star or a block");
    };
    if supplied.next().is_some() {
        return Err(outcome::failure(
            2,
            "one_contact_change_per_request",
            "change privacy, the remark, the description, the remark image, labels, star and block in separate commands",
        ));
    }
    Ok(input)
}

/// The request body for the caller's input against the contact's current
/// version; privacy merges into the contact's current settings.
fn resolved_body(caller_input: &Value, contact: &Value, version: &str) -> Result<Value> {
    for field in ["remark", "description", "labelIds", "starred", "blocked"] {
        if let Some(value) = caller_input.get(field) {
            let mut body = serde_json::Map::new();
            body.insert(field.into(), value.clone());
            body.insert("expectedVersion".into(), json!(version));
            return checked_update_body(&Value::Object(body));
        }
    }
    let mut merged = checked_privacy(&contact["privacy"])?;
    for (name, value) in caller_input
        .as_object()
        .context("invalid contact update input")?
    {
        merged[name] = value.clone();
    }
    checked_update_body(&json!({"privacy":merged,"expectedVersion":version}))
}

/// Save a contact's private remark image to a new file.
pub async fn download_remark_image(r: &Remote, id: &str, output: PathBuf) -> Result<Value> {
    downloads_cli::check_output_noclobber(&output)?;
    let path = r.path(&format!("contacts/{}/remark-image", encode(id)))?;
    let response = r.response(reqwest::Method::GET, &path, None, None).await?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_owned();
    let bytes = bounded_bytes(response, 16 * 1024 * 1024).await?;
    private_output(&output, &bytes)?;
    Ok(json!({"output":output,"contentType":content_type,"byteLength":bytes.len()}))
}

/// Resolve a partial edit against the contact's current version and submit
/// it. It sets values, so after an uncertain result, run the command again.
pub async fn set_contact(
    r: &Remote,
    id: String,
    change: ContactChange,
    options: SettingOptions,
) -> Result<Value> {
    if id.is_empty() || id.len() > 512 || id.chars().any(char::is_control) {
        bail!("invalid contact identity");
    }
    let request_path = format!("contacts/{}", encode(&id));
    let image_path = format!("{request_path}/remark-image");
    let caller_input = match caller_change(change)? {
        CallerChange::Fields(input) => input,
        CallerChange::SetRemarkImage(path) => {
            let (bytes, mime) = me_cli::read_image_input(&path)?;
            return r.put_bytes(&r.path(&image_path)?, bytes, mime).await;
        }
        CallerChange::RemoveRemarkImage => {
            let path = r.path(&image_path)?;
            return r.request(reqwest::Method::DELETE, &path, None, None).await;
        }
    };
    let body = {
        let contact = r.get(&r.path(&request_path)?).await?;
        if contact["relation"] != "friend" {
            return Err(outcome::failure(
                9,
                "ordinary_contact_required",
                "only a friend's privacy, remark, description, labels, star and block can be changed",
            ));
        }
        if contact["privacyPending"].as_bool().unwrap_or(false) {
            return Err(outcome::failure(
                9,
                "contact_privacy_pending",
                "an earlier privacy change is still settling; try again shortly",
            ));
        }
        let Some(version) = contact["privacyVersion"]
            .as_str()
            .filter(|value| !value.is_empty())
        else {
            // The contact says why it can't be edited; keep that code.
            const KNOWN: [&str; 3] = [
                "ordinary_contact_required",
                "profile_identity_unavailable",
                "contact_flags_unresolved",
            ];
            let code = contact["privacyUnavailable"]
                .as_str()
                .filter(|code| KNOWN.contains(code))
                .unwrap_or("contact_privacy_unresolved");
            let message = if code == "ordinary_contact_required" {
                "this contact's privacy, remark, description, labels, star and block can't be changed here"
                    .to_owned()
            } else {
                format!("this contact can't be edited yet ({code}); run `wx contacts refresh {id}` and try again")
            };
            return Err(outcome::failure(9, code, &message));
        };
        resolved_body(&caller_input, &contact, version)?
    };
    client_actions::setting(r, reqwest::Method::PATCH, &request_path, body, options).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::mpsc,
    };

    fn parse(args: &[&str]) -> std::result::Result<ContactCommand, clap::Error> {
        let cli = Cli::try_parse_from(["wx", "contacts"].into_iter().chain(args.iter().copied()))?;
        let Command::Contacts {
            command: Some(command),
            ..
        } = cli.command
        else {
            panic!("contact command required")
        };
        Ok(command)
    }
    #[derive(Debug)]
    struct Captured {
        method: String,
        path: String,
        key: Option<String>,
        body: Option<Value>,
    }
    struct Mock {
        remote: Remote,
        captured: mpsc::UnboundedReceiver<Captured>,
        gets: Arc<AtomicUsize>,
        patches: Arc<AtomicUsize>,
        server: tokio::task::JoinHandle<()>,
    }
    fn operation() -> Value {
        json!({"id":"op-privacy","accountId":"test-account","kind":"contact_mutation","state":"running"})
    }
    async fn mock_daemon(drop_first: bool, stale: bool) -> Mock {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, captured) = mpsc::unbounded_channel();
        let gets = Arc::new(AtomicUsize::new(0));
        let patches = Arc::new(AtomicUsize::new(0));
        let server_gets = gets.clone();
        let server_patches = patches.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0; 2048];
                let header_end = loop {
                    let n = stream.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        break None;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    assert!(raw.len() < 16384);
                    if let Some(index) = raw.windows(4).position(|value| value == b"\r\n\r\n") {
                        break Some(index + 4);
                    }
                };
                let Some(header_end) = header_end else {
                    continue;
                };
                let header = std::str::from_utf8(&raw[..header_end]).unwrap();
                let mut lines = header.lines();
                let request_line = lines.next().unwrap();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap().to_owned();
                let path = parts.next().unwrap().to_owned();
                let headers: std::collections::HashMap<_, _> = lines
                    .filter_map(|line| line.split_once(':'))
                    .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
                    .collect();
                assert_eq!(
                    headers.get("authorization").map(String::as_str),
                    Some("Bearer synthetic-bearer")
                );
                let length = headers
                    .get("content-length")
                    .map(|value| value.parse::<usize>().unwrap())
                    .unwrap_or(0);
                assert!(length <= 8192);
                while raw.len() < header_end + length {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert_ne!(n, 0);
                    raw.extend_from_slice(&chunk[..n]);
                }
                let body: Option<Value> = if length == 0 {
                    None
                } else {
                    Some(serde_json::from_slice(&raw[header_end..header_end + length]).unwrap())
                };
                let key = headers.get("idempotency-key").cloned();
                let is_patch = method == "PATCH";
                sender
                    .send(Captured {
                        method: method.clone(),
                        path: path.clone(),
                        key,
                        body,
                    })
                    .unwrap();
                let (status, value) = if method == "GET" && path.contains("/contacts/") {
                    server_gets.fetch_add(1, Ordering::SeqCst);
                    if server_patches.load(Ordering::SeqCst) == 0 {
                        (
                            "200 OK",
                            json!({"id":"peer value","relation":"friend","privacy":{"chatsOnly":false,"hideMyPosts":true,"hideTheirPosts":false},"privacyVersion":"v1"}),
                        )
                    } else {
                        (
                            "200 OK",
                            json!({"id":"peer value","relation":"friend","privacy":{"chatsOnly":false,"hideMyPosts":false,"hideTheirPosts":true},"privacyVersion":"v2"}),
                        )
                    }
                } else if is_patch {
                    let prior = server_patches.fetch_add(1, Ordering::SeqCst);
                    if drop_first && prior == 0 {
                        stream.shutdown().await.unwrap();
                        continue;
                    }
                    if stale {
                        (
                            "409 Conflict",
                            json!({"error":{"code":"stale_contact_privacy"}}),
                        )
                    } else {
                        ("200 OK", operation())
                    }
                } else {
                    ("200 OK", operation())
                };
                let bytes = serde_json::to_vec(&value).unwrap();
                let response = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",bytes.len());
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
                stream.shutdown().await.unwrap();
            }
        });
        Mock {
            remote: Remote::from_parts(
                reqwest::Client::new(),
                reqwest::Url::parse(&format!("http://{address}/")).unwrap(),
                "synthetic-bearer",
                Some("test-account".into()),
            ),
            captured,
            gets,
            patches,
            server,
        }
    }
    fn config(directory: &Path) -> settings::File {
        settings::File {
            path: directory.join("client.toml"),
            settings: Default::default(),
        }
    }
    async fn dispatch(remote: &Remote, config: &settings::File, args: &[&str]) -> Result<Value> {
        match parse(args).unwrap() {
            ContactCommand::Requests { command } => requests(remote, config, command).await,
            ContactCommand::Set {
                id,
                marks,
                privacy,
                remark,
                notes,
                labels,
                options,
            } => {
                let change = ContactChange {
                    privacy,
                    remark,
                    notes,
                    labels,
                    marks,
                };
                set_contact(remote, id, change, options).await
            }
            _ => panic!("privacy or request command required"),
        }
    }
    fn edit_args() -> [&'static str; 6] {
        [
            "set",
            "peer value",
            "--chats-only",
            "true",
            "--detach",
            "--json",
        ]
    }
    fn expected_body() -> Value {
        json!({"privacy":{"chatsOnly":true,"hideMyPosts":true,"hideTheirPosts":false},"expectedVersion":"v1"})
    }
    #[tokio::test]
    async fn set_merges_only_supplied_flags_and_sends_no_key() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        dispatch(&mock.remote, &config, &edit_args()).await.unwrap();
        let get = mock.captured.recv().await.unwrap();
        assert_eq!(get.method, "GET");
        assert_eq!(get.path, "/v1/accounts/test-account/contacts/peer%20value");
        assert!(get.key.is_none());
        assert!(get.body.is_none());
        let patch = mock.captured.recv().await.unwrap();
        assert_eq!(patch.method, "PATCH");
        assert_eq!(
            patch.path,
            "/v1/accounts/test-account/contacts/peer%20value"
        );
        assert!(patch.key.is_none());
        assert_eq!(patch.body, Some(expected_body()));
        // No intent file: a setter needs nothing to recover a lost reply.
        assert!(!temp.path().join("receipts").exists());
        assert!(parse(&["set", "p", "--chats-only", "true", "--idempotency-key", "k"]).is_err());
        mock.server.abort();
    }
    #[tokio::test]
    async fn set_remark_sends_the_trimmed_remark_with_the_contact_version() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        let args = ["set", "peer value", "--remark", "  Monster  ", "--detach"];
        dispatch(&mock.remote, &config, &args).await.unwrap();
        let get = mock.captured.recv().await.unwrap();
        assert_eq!(get.method, "GET");
        let patch = mock.captured.recv().await.unwrap();
        assert_eq!(patch.method, "PATCH");
        assert!(patch.key.is_none());
        assert_eq!(
            patch.body,
            Some(json!({"remark":"Monster","expectedVersion":"v1"}))
        );
        mock.server.abort();
    }
    #[tokio::test]
    async fn a_description_and_a_remark_image_are_changes_of_their_own() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        // The mock's version moves to v2 after its first PATCH.
        for (args, description, version) in [
            (
                &["--description", " Met in\r\nLisbon "][..],
                json!("Met in\nLisbon"),
                "v1",
            ),
            (&["--clear-description"][..], Value::Null, "v2"),
        ] {
            let args = [&["set", "peer value", "--detach"][..], args].concat();
            dispatch(&mock.remote, &config, &args).await.unwrap();
            assert_eq!(mock.captured.recv().await.unwrap().method, "GET");
            assert_eq!(
                mock.captured.recv().await.unwrap().body,
                Some(json!({"description":description,"expectedVersion":version}))
            );
        }
        let clear = ["set", "peer value", "--clear-remark-image"];
        dispatch(&mock.remote, &config, &clear).await.unwrap();
        let delete = mock.captured.recv().await.unwrap();
        assert_eq!(delete.method, "DELETE");
        assert_eq!(
            delete.path,
            "/v1/accounts/test-account/contacts/peer%20value/remark-image"
        );
        let both = ["set", "p", "--description", "a", "--clear-remark-image"];
        assert!(dispatch(&mock.remote, &config, &both).await.is_err());
        assert!(mock.captured.try_recv().is_err());
        mock.server.abort();
    }
    #[tokio::test]
    async fn star_and_block_send_their_setting_with_the_contact_version() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        // The mock's version moves to v2 after its first PATCH.
        for (flag, value, field, version) in [
            ("--starred", "true", "starred", "v1"),
            ("--blocked", "false", "blocked", "v2"),
        ] {
            let args = ["set", "peer value", flag, value, "--detach"];
            dispatch(&mock.remote, &config, &args).await.unwrap();
            assert_eq!(mock.captured.recv().await.unwrap().method, "GET");
            let patch = mock.captured.recv().await.unwrap();
            let on = value == "true";
            assert_eq!(
                patch.body,
                Some(json!({field:on,"expectedVersion":version}))
            );
        }
        assert!(parse(&["set", "p", "--starred", "true", "--blocked", "true"]).is_ok());
        mock.server.abort();
    }
    #[tokio::test]
    async fn request_delete_sends_its_version_and_no_key() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        let args = [
            "requests",
            "delete",
            "request value",
            "--expected-version",
            "v1",
            "--detach",
        ];
        dispatch(&mock.remote, &config, &args).await.unwrap();
        let delete = mock.captured.recv().await.unwrap();
        assert_eq!(delete.method, "DELETE");
        assert_eq!(
            delete.path,
            "/v1/accounts/test-account/contact-requests/request%20value"
        );
        assert!(delete.key.is_none());
        assert_eq!(delete.body, Some(json!({"expectedVersion":"v1"})));
        assert!(parse(&[
            "requests",
            "delete",
            "r",
            "--expected-version",
            "v",
            "--idempotency-key",
            "k"
        ])
        .is_err());
        assert!(parse(&["remove", "p", "--idempotency-key", "k"]).is_err());
        mock.server.abort();
    }
    #[test]
    fn saved_update_bodies_accept_privacy_or_a_remark_but_not_both() {
        let privacy = json!({"chatsOnly":false,"hideMyPosts":true,"hideTheirPosts":false});
        assert!(checked_update_body(&json!({"privacy":privacy,"expectedVersion":"v"})).is_ok());
        assert!(checked_update_body(&json!({"remark":"Name","expectedVersion":"v"})).is_ok());
        assert!(checked_update_body(&json!({"remark":null,"expectedVersion":"v"})).is_ok());
        for bad in [
            json!({"remark":"Name","privacy":privacy,"expectedVersion":"v"}),
            json!({"remark":" padded","expectedVersion":"v"}),
            json!({"remark":42,"expectedVersion":"v"}),
            json!({"remark":"Name"}),
        ] {
            assert!(checked_update_body(&bad).is_err(), "{bad}");
        }
    }
    #[tokio::test]
    async fn a_lost_reply_is_not_retried_and_running_again_reads_the_contact_again() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(true, false).await;
        assert!(dispatch(&mock.remote, &config, &edit_args()).await.is_err());
        assert_eq!(mock.gets.load(Ordering::SeqCst), 1);
        assert_eq!(mock.patches.load(Ordering::SeqCst), 1);
        mock.captured.recv().await.unwrap();
        let first = mock.captured.recv().await.unwrap();
        assert_eq!(first.body, Some(expected_body()));
        // Running it again merges into the contact's current settings and
        // version; repeating a setter is harmless.
        dispatch(&mock.remote, &config, &edit_args()).await.unwrap();
        let get = mock.captured.recv().await.unwrap();
        assert_eq!(get.method, "GET");
        let again = mock.captured.recv().await.unwrap();
        assert_eq!(
            again.body,
            Some(
                json!({"privacy":{"chatsOnly":true,"hideMyPosts":false,"hideTheirPosts":true},"expectedVersion":"v2"})
            )
        );
        assert_eq!(mock.gets.load(Ordering::SeqCst), 2);
        assert_eq!(mock.patches.load(Ordering::SeqCst), 2);
        mock.server.abort();
    }
    #[tokio::test]
    async fn a_stale_version_is_reported_and_not_retried() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, true).await;
        let args = [
            "set",
            "peer value",
            "--hide-their-posts",
            "true",
            "--detach",
        ];
        assert!(dispatch(&mock.remote, &config, &args).await.is_err());
        assert_eq!(mock.gets.load(Ordering::SeqCst), 1);
        assert_eq!(mock.patches.load(Ordering::SeqCst), 1);
        mock.captured.recv().await.unwrap();
        let patch = mock.captured.recv().await.unwrap();
        assert!(patch.key.is_none());
        assert!(mock.captured.try_recv().is_err());
        mock.server.abort();
    }
    #[tokio::test]
    async fn send_and_accept_partial_privacy_use_fresh_defaults_and_omission_preserves_legacy_bodies(
    ) {
        let temp = tempfile::tempdir().unwrap();
        let config = config(temp.path());
        let mut mock = mock_daemon(false, false).await;
        for (action, prefix, path, body) in [
            (
                "send",
                vec!["requests", "send", "reference", "--message", "hello"],
                "/v1/accounts/test-account/contact-requests",
                json!({"recipientRef":"reference","message":"hello"}),
            ),
            (
                "accept",
                vec![
                    "requests",
                    "accept",
                    "request value",
                    "--expected-version",
                    "v1",
                ],
                "/v1/accounts/test-account/contact-requests/request%20value/accept",
                json!({"expectedVersion":"v1"}),
            ),
        ] {
            for include in [false, true] {
                let key = format!("{action}-{include}");
                let mut args = prefix.clone();
                args.extend(["--idempotency-key", key.as_str(), "--detach"]);
                if include {
                    args.extend(["--hide-my-posts", "true"]);
                }
                dispatch(&mock.remote, &config, &args).await.unwrap();
                let request = mock.captured.recv().await.unwrap();
                assert_eq!(request.method, "POST");
                assert_eq!(request.path, path);
                assert_eq!(request.key.as_deref(), Some(key.as_str()));
                let mut expected = body.clone();
                if include {
                    expected["privacy"] =
                        json!({"chatsOnly":false,"hideMyPosts":true,"hideTheirPosts":false});
                }
                assert_eq!(request.body, Some(expected));
            }
        }
        mock.server.abort();
    }
}
