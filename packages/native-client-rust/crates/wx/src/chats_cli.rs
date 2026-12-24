//! `wx chats` subcommands: list, find and read chats, and change their
//! pin, mute and fold settings.
use super::*;

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum TypingModeArg {
    /// Text typing indicator ("Typing...").
    Typing,
    /// Voice-recording indicator ("Speaking...").
    Recording,
}

impl TypingModeArg {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Typing => "typing",
            Self::Recording => "recording",
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum ChatCommand {
    /// Pin an ordinary direct chat or group to the top of the thread list.
    Pin {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Unpin an ordinary direct chat or group.
    Unpin {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Mute a direct chat or group.
    Mute {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Unmute a direct chat or group.
    Unmute {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Fold a muted chat into "Minimized Groups"; a pinned chat is also unpinned.
    Fold {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// Take a chat out of "Minimized Groups".
    Unfold {
        /// Chat ID from wx chats list.
        id: String,
        #[command(flatten)]
        options: SettingOptions,
    },
    /// List chats with optional pagination and kind filtering.
    List {
        /// Return at most this many items.
        #[arg(long)]
        limit: Option<usize>,
        /// Continue from the next-page cursor of the previous result.
        #[arg(long)]
        cursor: Option<String>,
        /// Only list chats of this kind: direct, group or system.
        #[arg(long)]
        kind: Option<String>,
        /// Only list folded chats (true) or only the others (false).
        #[arg(long)]
        folded: Option<bool>,
    },
    /// Show one chat and its current read-state version.
    Get {
        /// Chat ID from wx chats list.
        id: String,
    },
    /// Find chats matching a name or ID.
    Find {
        /// Name or ID text to search for.
        query: String,
        /// Only find chats of this kind: direct, group or system.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Mark the whole chat read using its current read-state version.
    Read {
        /// Chat ID from wx chats list.
        id: String,
        /// Read-state version from wx chats get; refused if the chat changed since.
        #[arg(long)]
        expected_version: String,
    },
    /// Mark a chat unread here and on your other devices; wx chats read removes the mark.
    Unread {
        /// Chat ID from wx chats list.
        id: String,
    },
    /// Send or clear a typing or voice-recording indicator in a 1:1 personal chat.
    Typing {
        /// Chat ID from wx chats list.
        id: String,
        /// Clear the active indicator instead of starting or refreshing it.
        #[arg(long)]
        stop: bool,
        /// Indicator mode: typing or recording.
        #[arg(long, value_enum, default_value_t = TypingModeArg::Typing)]
        mode: TypingModeArg,
    },
    /// Retained for compatibility; opening a native GUI is unsupported.
    #[command(hide = true)]
    Open {
        /// Chat ID from wx chats list.
        id: String,
    },
}

pub(crate) async fn chats(r: &Remote, command: ChatCommand) -> Result<Value> {
    Ok(match command {
        ChatCommand::Pin { id, options } => {
            client_actions::pin_thread(r, &id, true, options).await?
        }
        ChatCommand::Unpin { id, options } => {
            client_actions::pin_thread(r, &id, false, options).await?
        }
        ChatCommand::Mute { id, options } => {
            client_actions::setting(
                r,
                reqwest::Method::PUT,
                &format!("threads/{}/notifications", encode(&id)),
                json!({"muted":true}),
                options,
            )
            .await?
        }
        ChatCommand::Unmute { id, options } => {
            client_actions::setting(
                r,
                reqwest::Method::PUT,
                &format!("threads/{}/notifications", encode(&id)),
                json!({"muted":false}),
                options,
            )
            .await?
        }
        ChatCommand::Fold { id, options } => fold(r, &id, true, options).await?,
        ChatCommand::Unfold { id, options } => fold(r, &id, false, options).await?,
        ChatCommand::List {
            limit,
            cursor,
            kind,
            folded,
        } => {
            r.get(&query(
                r.path("threads")?,
                &[
                    ("limit", limit.map(|v| v.to_string())),
                    ("cursor", cursor),
                    ("kind", kind),
                    ("folded", folded.map(|v| v.to_string())),
                ],
            ))
            .await?
        }
        ChatCommand::Get { id } => r.get(&r.path(&format!("threads/{}", encode(&id)))?).await?,
        ChatCommand::Find {
            query: search,
            kind,
        } => {
            r.get(&query(
                r.path("threads")?,
                &[("query", Some(search)), ("kind", kind)],
            ))
            .await?
        }
        ChatCommand::Read {
            id,
            expected_version,
        } => {
            let body = json!({"expectedVersion":expected_version});
            r.post(
                &r.path(&format!("threads/{}/read-state", encode(&id)))?,
                body,
            )
            .await?
        }
        ChatCommand::Unread { id } => {
            r.request(
                reqwest::Method::PUT,
                &r.path(&format!("threads/{}/unread-mark", encode(&id)))?,
                None,
                None,
            )
            .await?
        }
        ChatCommand::Typing { id, stop, mode } => {
            let body = json!({
                "active": !stop,
                "mode": mode.as_str(),
            });
            r.request(
                reqwest::Method::PUT,
                &r.path(&format!("threads/{}/typing", encode(&id)))?,
                Some(body),
                None,
            )
            .await?
        }
        ChatCommand::Open { id: _ } => {
            bail!("unsupported_capability: native has no GUI; use chats get or explicit chats read")
        }
    })
}

async fn fold(r: &Remote, id: &str, folded: bool, options: SettingOptions) -> Result<Value> {
    client_actions::setting(
        r,
        reqwest::Method::PUT,
        &format!("threads/{}/fold", encode(id)),
        json!({"folded":folded}),
        options,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Path, http::Method, routing::any, Json, Router};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn unread_puts_the_mark_with_no_body() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let requests = seen.clone();
        let app = Router::new().route(
            "/v1/accounts/{a}/threads/{thread}/unread-mark",
            any(
                move |method: Method,
                      Path((account, thread)): Path<(String, String)>,
                      body: axum::body::Bytes| async move {
                    let mut requests = requests.lock().unwrap();
                    requests.push((method, account, thread, body.len()));
                    Json(json!({"markedUnread": true}))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let remote = Remote::from_parts(
            reqwest::Client::new(),
            reqwest::Url::parse(&url).unwrap(),
            "synthetic-bearer",
            Some("one".into()),
        );
        let command = ChatCommand::Unread {
            id: "1@chatroom".into(),
        };
        let result = chats(&remote, command).await.unwrap();
        assert_eq!(result["markedUnread"], true);
        let expected = (Method::PUT, "one".into(), "1@chatroom".into(), 0);
        assert_eq!(*seen.lock().unwrap(), [expected]);
        server.abort();
    }
}
