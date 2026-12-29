//! The commands sent to the daemon through the HTTP client, one handler per
//! command group.

use super::run_startup::Session;
use super::*;

#[path = "media_batch_cli.rs"]
mod media_batch_cli;
#[path = "request_send_cli.rs"]
mod request_send_cli;
use reqwest::Method;

#[path = "group_note_cli.rs"]
mod group_note_cli;

pub(crate) async fn calls(
    session: Session,
    command: Option<calls_cli::CallsCommand>,
    json: bool,
    parent: Option<parent_watch::ParentWatch>,
) -> Result<()> {
    let Session {
        r,
        resolved_token_file,
        env_token,
        ca_cert_file,
        ..
    } = session;
    let spawn = calls_cli::session::SessionSpawnContext {
        endpoint: r.base.as_str().trim_end_matches('/').to_owned(),
        account: r.account.clone().unwrap_or_default(),
        token_file: resolved_token_file,
        ephemeral_token: env_token,
        ca_cert_file,
    };
    calls_cli::run(
        &r,
        &spawn,
        command.context("choose a calls command")?,
        json,
        parent,
    )
    .await
}

async fn lookup_contacts(r: &Remote, ids: Vec<String>) -> Result<Value> {
    r.post(&r.path("contacts/lookup")?, json!({"ids":ids}))
        .await
}

async fn contacts(
    r: &Remote,
    settings: &settings::File,
    command: Option<ContactCommand>,
    search: Option<String>,
    cursor: Option<String>,
) -> Result<Value> {
    let Some(command) = command else {
        return r
            .get(&query(
                r.path("contacts")?,
                &[("cursor", cursor), ("search", search)],
            ))
            .await;
    };
    match command {
        ContactCommand::Search { query, group } => {
            let mut body = json!({"query":query});
            if let Some(group) = group {
                body["groupId"] = json!(group);
            }
            r.post(&r.path("search/contacts")?, body).await
        }
        ContactCommand::Requests { command } => {
            contact_requests_cli::requests(r, settings, command).await
        }
        ContactCommand::Labels { command } => contact_labels_cli::labels(r, command).await,
        ContactCommand::Set {
            id,
            marks,
            privacy,
            remark,
            notes,
            labels,
            options,
        } => {
            let change = contact_requests_cli::ContactChange {
                privacy,
                remark,
                notes,
                labels,
                marks,
            };
            contact_requests_cli::set_contact(r, id, change, options).await
        }
        ContactCommand::RemarkImage { id, output } => {
            contact_requests_cli::download_remark_image(r, &id, output).await
        }
        ContactCommand::Remove { id, options } => {
            client_actions::setting(
                r,
                Method::DELETE,
                &format!("contacts/{}", encode(&id)),
                json!({}),
                options,
            )
            .await
        }
        ContactCommand::Lookup { ids } => lookup_contacts(r, ids).await,
        ContactCommand::List { limit, cursor, all } => {
            client_actions::catalog_list(r, "contacts", limit, cursor, all.then_some("all")).await
        }
        ContactCommand::Catalog(command) => {
            client_actions::catalog(r, settings, "contacts", command).await
        }
    }
}

async fn accounts(
    session: &Session,
    settings: &mut settings::File,
    command: AccountCommand,
) -> Result<Value> {
    let r = &session.r;
    Ok(match command {
        AccountCommand::List => r.get("v1/accounts").await?,
        AccountCommand::Create { id, alias } => {
            if id.is_none() && alias.is_none() {
                bail!("choose an account ID or --alias");
            }
            let mut body = json!({});
            if let Some(id) = id {
                body["id"] = json!(id);
            }
            if let Some(alias) = alias {
                body["alias"] = json!(alias);
            }
            r.post("v1/accounts", body).await?
        }
        AccountCommand::Get { id } => {
            let path = if let Some(id) = id {
                format!("v1/accounts/{}", encode(&id))
            } else {
                r.path("")?.trim_end_matches('/').to_string()
            };
            r.get(&path).await?
        }
        AccountCommand::Alias { id, alias } => {
            r.request(
                Method::PATCH,
                &format!("v1/accounts/{}", encode(&id)),
                Some(json!({"alias":alias})),
                None,
            )
            .await?
        }
        AccountCommand::Remove { id, confirm } => {
            if id != confirm {
                bail!("Account confirmation does not match");
            }
            r.request(
                Method::DELETE,
                &format!("v1/accounts/{}", encode(&id)),
                Some(json!({"confirmAccountId":confirm})),
                None,
            )
            .await?
        }
        AccountCommand::Select { id } => {
            let account = r.get(&format!("v1/accounts/{}", encode(&id))).await?;
            let id = account["id"].as_str().context("invalid account response")?;
            if let Some(server) = &session.selected_server {
                settings
                    .settings
                    .servers
                    .get_mut(server)
                    .context("saved server not found")?
                    .default_account_id = Some(id.into());
                settings.save()?;
                json!({"server":server,"accountId":id})
            } else if session.target.is_local_default {
                settings.settings.default_account_id = Some(id.into());
                settings.save()?;
                json!({"server":Value::Null,"accountId":id})
            } else {
                bail!(
                    "save a server with wx config servers add, then run wx config servers select NAME before selecting its default account"
                );
            }
        }
        AccountCommand::Settings {
            auto_download_max_mb,
        } => {
            let path = r.path("settings")?;
            if let Some(mb) = auto_download_max_mb {
                r.request(
                    Method::PATCH,
                    &path,
                    Some(json!({"autoDownloadMaxBytes":mb * 1024 * 1024})),
                    None,
                )
                .await?
            } else {
                r.get(&path).await?
            }
        }
        AccountCommand::Status => r.get(r.path("")?.trim_end_matches('/')).await?,
        AccountCommand::Capabilities => r.get(&r.path("capabilities")?).await?,
        AccountCommand::Disconnect => r.post(&r.path("disconnect")?, json!({})).await?,
        AccountCommand::Connect { detach, wait } => {
            let op = r.post(&r.path("connect")?, json!({})).await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await?
        }
    })
}

async fn auth(
    r: &Remote,
    settings: &settings::File,
    command: AuthCommand,
    json: bool,
) -> Result<Value> {
    Ok(match command {
        AuthCommand::Attempts { command } => job_commands::operation(r, command).await?,
        AuthCommand::Status => r.get(r.path("")?.trim_end_matches('/')).await?,
        AuthCommand::Login {
            official: _,
            idempotency_key,
            force_qr,
            no_qr,
            timeout,
            detach,
            qr_output,
            strategy,
            qr_refresh,
            max_refreshes,
        } => {
            login::login(
                r,
                settings,
                login::Options {
                    idempotency_key,
                    force_qr,
                    no_qr,
                    timeout,
                    detach,
                    qr_output,
                    strategy,
                    qr_refresh,
                    max_refreshes,
                    json,
                },
            )
            .await?
        }
        AuthCommand::Operation { id } => {
            job_commands::operation(r, OperationAction::Get { id }).await?
        }
        AuthCommand::Cancel { id } => {
            job_commands::operation(r, OperationAction::Cancel { id }).await?
        }
        AuthCommand::Qr { id, output } => login::qr(r, settings, &id, output, json).await?,
        AuthCommand::Disconnect => r.post(&r.path("auth/disconnect")?, json!({})).await?,
        AuthCommand::LogoutLocal | AuthCommand::Logout { local: true, .. } => {
            r.post(&r.path("auth/logout-local")?, json!({})).await?
        }
        AuthCommand::Logout {
            local: false,
            idempotency_key,
            detach,
            wait,
        } => {
            let key = idempotency_key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let op = r
                .request(
                    Method::POST,
                    &r.path("logout")?,
                    Some(json!({})),
                    Some(&key),
                )
                .await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await?
        }
        AuthCommand::Forget {
            yes: _,
            idempotency_key,
        } => {
            r.request(
                Method::POST,
                &r.path("forget-credentials")?,
                Some(json!({"confirm":true})),
                Some(&idempotency_key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string())),
            )
            .await?
        }
    })
}

async fn sends(r: &Remote, command: SendAction) -> Result<Value> {
    match command {
        SendAction::Get { id } => r.get(&r.path(&format!("sends/{}", encode(&id)))?).await,
        SendAction::Cancel { id } => {
            r.post(
                &r.path(&format!("sends/{}/cancel", encode(&id)))?,
                json!({}),
            )
            .await
        }
        SendAction::Lookup { idempotency_key } => {
            r.get(&query(
                r.path("sends/by-idempotency-key")?,
                &[("key", Some(idempotency_key))],
            ))
            .await
        }
    }
}

/// Sends a message. The flag says whether the daemon replayed an earlier send.
async fn send(
    r: &Remote,
    settings: &settings::File,
    args: MessageSendArgs,
) -> Result<(Value, bool)> {
    let MessageSendArgs {
        thread,
        share,
        title,
        description,
        thumbnail_url,
        music,
        contact_card,
        location,
        text,
        group_note_title,
        group_note_format,
        group_note_extra,
        group_note_join,
        quote_message_id,
        quote_server_id,
        quote_text,
        quote_occurrence,
        mention,
        mention_all,
        media,
        as_set,
        file,
        video_quality,
        image_quality,
        voice,
        pat,
        pat_message,
        detach,
        wait,
        idempotency_key,
    } = args;
    if group_note_title.is_some() || group_note_join.is_some() {
        let request = wechat_core::GroupNoteSendRequest::GroupNote {
            thread_id: thread,
            join_message_id: group_note_join,
            title: group_note_title,
            format: group_note_format,
            extra: group_note_extra,
            text: text.unwrap_or_default(),
        };
        let wait = if detach { 0 } else { wait };
        return group_note_cli::send(r, settings, request, idempotency_key, wait).await;
    }
    if let Some(user_id) = pat {
        let request = wechat_core::PatSendRequest::Pat {
            thread_id: thread,
            user_id,
            reference_message_id: pat_message,
        };
        request.validate()?;
        let (thread, body) = (
            request.thread_id().to_owned(),
            serde_json::to_value(&request)?,
        );
        let send = request_send_cli::JsonSend::new("pat", thread, body, idempotency_key);
        return send.run(r, settings, detach, wait).await;
    }
    if let Some(request) = music.request(&thread, title.clone()) {
        request.validate()?;
        let body = serde_json::to_value(&request)?;
        let send = request_send_cli::JsonSend::new("music", thread, body, idempotency_key);
        return send.run(r, settings, detach, wait).await;
    }
    if let Some(request) = location.request(&thread, title.clone()) {
        request.validate()?;
        let body = serde_json::to_value(&request)?;
        let send = request_send_cli::JsonSend::new("location", thread, body, idempotency_key);
        return send.run(r, settings, detach, wait).await;
    }
    if as_set || media.items.len() > 1 {
        let quote = client_actions::parse_quote_reference_with_partial(
            quote_message_id,
            quote_server_id,
            quote_text,
            quote_occurrence,
        )?;
        let batch = media_batch_cli::MediaBatchSend {
            thread,
            items: media.items,
            as_set,
            image_quality,
            video_quality,
            quote,
            key: idempotency_key,
        };
        return batch.run(r, settings, detach, wait).await;
    }
    let (mut image, mut video) = (None, None);
    for (kind, path) in media.items {
        match kind {
            wechat_core::MediaKind::Video => video = Some(path),
            _ => image = Some(path),
        }
    }
    client_actions::send_with_replay_status(
        r,
        settings,
        thread,
        share,
        title,
        description,
        thumbnail_url,
        contact_card,
        text,
        quote_message_id,
        quote_server_id,
        quote_text,
        quote_occurrence,
        mention,
        mention_all,
        image,
        file,
        video,
        video_quality,
        image_quality,
        voice,
        idempotency_key,
        detach,
        wait,
    )
    .await
}

/// Runs a `wx messages` command. `None` means the command wrote its own output.
async fn messages(
    r: &Remote,
    settings: &settings::File,
    command: MessageCommand,
    output: Output,
    count_send: &mut bool,
) -> Result<Option<Value>> {
    Ok(Some(match command {
        MessageCommand::Recall(args) => recall_cli::run(r, settings, args).await?,
        MessageCommand::Transfer(command) => transfer_commands::run(r, command).await?,
        MessageCommand::RedPacket(command) => red_packet_commands::run(r, command).await?,
        MessageCommand::Watch { after, cursor_file } => {
            events::watch(r, after, cursor_file, true, output.is_json()).await?;
            return Ok(None);
        }
        MessageCommand::Media {
            thread,
            id,
            item,
            quality,
            output,
            cached_only,
            detach,
            wait,
        } => {
            let target = media_cli::MediaTarget {
                thread: &thread,
                message: &id,
                item: item.as_deref(),
            };
            media_cli::media(r, target, &quality, output, cached_only, detach, wait).await?
        }
        MessageCommand::Voice { command } => job_commands::media_job(r, command).await?,
        MessageCommand::Sends { command } => sends(r, command).await?,
        MessageCommand::List {
            thread,
            search,
            kind,
            cursor,
            limit,
        } => {
            let route = match thread {
                Some(thread) => r.path(&format!("threads/{}/messages", encode(&thread)))?,
                None => r.path("messages")?,
            };
            let page = r
                .get(&query(
                    route,
                    &[
                        ("search", search),
                        ("kind", kind),
                        ("cursor", cursor),
                        ("limit", limit.map(|v| v.to_string())),
                    ],
                ))
                .await?;
            output.messages(&page)?;
            return Ok(None);
        }
        MessageCommand::Get { thread_or_id, id } => {
            let message = r
                .get(&r.path(&format!(
                    "messages/{}",
                    encode(id.as_deref().unwrap_or(&thread_or_id))
                ))?)
                .await?;
            if id.is_some() && message["threadId"] != thread_or_id {
                bail!("message does not belong to selected thread");
            }
            output.message(&message)?;
            return Ok(None);
        }
        MessageCommand::Batch(args) => {
            return messages_batch_cli::run(r, args, output).await.map(|_| None);
        }
        MessageCommand::Article(args) => {
            article_cli::run(r, &args.id, args.item, output).await?;
            return Ok(None);
        }
        MessageCommand::Translate(args) => {
            translate_cli::run(r, args, output).await?;
            return Ok(None);
        }
        MessageCommand::Transcribe(args) => {
            transcribe_cli::run(r, args, output).await?;
            return Ok(None);
        }
        MessageCommand::Reminders(command) => reminders_cli::run(r, command).await?,
        MessageCommand::Send(args) => {
            let (value, replayed) = send(r, settings, *args).await?;
            *count_send = !replayed;
            value
        }
        MessageCommand::Forward {
            destination,
            message_ids,
            from,
            mode,
            title,
            note,
            idempotency_key,
            detach,
            wait,
        } => {
            client_actions::forward(
                r,
                settings,
                destination,
                message_ids,
                from,
                mode,
                title,
                note,
                idempotency_key,
                detach,
                wait,
            )
            .await?
        }
        MessageCommand::Download(args) => downloads_cli::run_download(r, *args).await?,
        MessageCommand::Downloads { command } => {
            downloads_cli::run_downloads_action(r, command).await?
        }
        MessageCommand::SendStatus { id } => {
            r.get(&r.path(&format!("sends/{}", encode(&id)))?).await?
        }
        MessageCommand::Read {
            thread,
            expected_version,
        } => {
            r.post(
                &r.path(&format!("threads/{}/read-state", encode(&thread)))?,
                json!({"expectedVersion":expected_version}),
            )
            .await?
        }
        MessageCommand::Sync => r.post(&r.path("sync")?, json!({})).await?,
    }))
}

async fn tokens(r: &Remote, command: TokenCommand, output: Output) -> Result<Option<Value>> {
    match command {
        TokenCommand::List => {
            let value = r.get("v1/tokens").await?;
            output.tokens(&value)?;
            Ok(None)
        }
        TokenCommand::Create {
            name,
            accounts,
            scopes,
            expires_at,
        } => Ok(Some(
            r.post(
                "v1/tokens",
                json!({"name":name,"accounts":accounts,"scopes":scopes,"expiresAt":expires_at}),
            )
            .await?,
        )),
        TokenCommand::Revoke { id } => Ok(Some(
            r.request(
                Method::DELETE,
                &format!("v1/tokens/{}", encode(&id)),
                None,
                None,
            )
            .await?,
        )),
    }
}

/// Runs a `wx events` command. `None` means the command wrote its own output.
async fn event_commands(
    r: &Remote,
    command: Option<EventCommand>,
    after: Option<String>,
    watch: bool,
    json: bool,
) -> Result<Option<Value>> {
    Ok(Some(match command {
        Some(EventCommand::Watch { after, cursor_file }) => {
            events::watch(r, after, cursor_file, false, json).await?;
            return Ok(None);
        }
        Some(EventCommand::List { after, limit }) => events::list(r, after, Some(limit)).await?,
        Some(EventCommand::Ack { consumer, through }) => {
            r.post(
                &r.path(&format!("consumers/{}/ack", encode(&consumer)))?,
                json!({"cursor":through}),
            )
            .await?
        }
        None => {
            if watch {
                events::watch(r, after, None, false, json).await?;
                return Ok(None);
            }
            events::list(r, after, None).await?
        }
    }))
}

/// Runs a daemon command and returns the value to print. `None` means the
/// command wrote its own output.
pub(crate) async fn dispatch(
    command: Command,
    session: &Session,
    settings: &mut settings::File,
    output: Output,
    count_send: &mut bool,
) -> Result<Option<Value>> {
    let r = &session.r;
    let json = output.is_json();
    Ok(Some(match command {
        Command::Status => {
            let mut status = r.get("v1/status").await?;
            if let Some(object) = status.as_object_mut() {
                object.insert("client".into(), session.target.status_client_json());
            }
            status
        }
        Command::Stickers { command } => stickers_cli::run(r, command).await?,
        Command::Me { command } => {
            return me_cli::run(r, command, output).await;
        }
        Command::MiniProgram { command } => miniprogram_cli::run(r, command).await?,
        Command::OfficialAccounts { command } => official_accounts_cli::run(r, command).await?,
        Command::Moments {
            command: moments_cli::MomentsCommand::Article { id },
        } => {
            if id.is_empty() || id.len() > 8192 {
                bail!("invalid moment ID");
            }
            article_cli::run_path(r, &format!("moments/{}/article", encode(&id)), output).await?;
            return Ok(None);
        }
        Command::Moments { command } => moments_cli::run(r, settings, command).await?,
        Command::Favorites {
            command: favorites_cli::FavoriteCommand::Article { id },
        } => {
            article_cli::run_path(r, &format!("favorites/{id}/article"), output).await?;
            return Ok(None);
        }
        Command::Favorites { command } => favorites_cli::run(r, command).await?,
        Command::Contacts {
            command,
            search,
            cursor,
        } => contacts(r, settings, command, search, cursor).await?,
        Command::LookupContacts { ids } => lookup_contacts(r, ids).await?,
        Command::LookupGroup { room, version } => {
            client_actions::group(r, settings, GroupCommand::Lookup { room, version }).await?
        }
        Command::Accounts { command } => accounts(session, settings, command).await?,
        Command::Threads { cursor, limit } => {
            r.get(&query(
                r.path("threads")?,
                &[("cursor", cursor), ("limit", limit.map(|v| v.to_string()))],
            ))
            .await?
        }
        Command::Groups {
            command: Some(command),
            ..
        } => client_actions::group(r, settings, command).await?,
        Command::Groups {
            command: None,
            search,
            cursor,
        } => {
            r.get(&query(
                r.path("groups")?,
                &[("cursor", cursor), ("search", search)],
            ))
            .await?
        }
        Command::Auth { command } => auth(r, settings, command, json).await?,
        Command::Sync { detach, wait } => {
            let op = r.post(&r.path("sync")?, json!({})).await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await?
        }
        Command::Chats { command } => chats_cli::chats(r, command).await?,
        Command::Transfers { command } => transfer_commands::transfers(r, command).await?,
        Command::MediaJobs { command } => job_commands::media_jobs(r, command).await?,
        Command::AccountOperations { command } => job_commands::operation(r, command).await?,
        Command::Messages { command } => {
            return messages(r, settings, command, output, count_send).await
        }
        Command::Tokens { command } => return tokens(r, command, output).await,
        Command::Unsafe { command } => return unsafe_cli::run(r, command, output).await,
        Command::Events {
            command,
            after,
            watch,
        } => return event_commands(r, command, after, watch, json).await,
        Command::Version
        | Command::Feedback { .. }
        | Command::Licenses
        | Command::Completions { .. }
        | Command::Config { .. }
        | Command::Serve { .. }
        | Command::Store { .. }
        | Command::Profiles { .. }
        | Command::Calls { .. }
        | Command::Daemon { .. } => {
            unreachable!()
        }
    }))
}
