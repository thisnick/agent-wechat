//! `wx official-accounts`: list, inspect, refresh, read the feed, search, follow, unfollow, and star Official Accounts.
use super::*;
use clap::{Subcommand, ValueEnum};

/// Category filter for `wx official-accounts list --kind`.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum OfficialAccountKindArg {
    /// Subscription Accounts (`service_type == 0`).
    Subscription,
    /// Service Accounts (`service_type == 1`).
    Service,
    /// Any other Official Account category.
    Other,
}

impl OfficialAccountKindArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::Service => "service",
            Self::Other => "other",
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum OfficialAccountsCommand {
    /// List followed Official Accounts from the saved profile.
    List {
        /// Filter locally by text or Chinese pinyin matching name, remark, alias, ID, intro or verification info (also accepts --search).
        #[arg(long, alias = "search")]
        q: Option<String>,
        /// Filter by Official Account category.
        #[arg(long, value_enum)]
        kind: Option<OfficialAccountKindArg>,
        /// Show only starred Official Accounts.
        #[arg(long)]
        starred: bool,
        /// Maximum number of accounts to return (1 to 200).
        #[arg(long)]
        limit: Option<u32>,
        /// Continuation cursor from the previous page's nextCursor.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show one followed Official Account's profile, flags and menu summary.
    Get {
        /// Official Account username (for example gh_... or weixin).
        id: String,
    },
    /// Fetch the latest public attributes and menu metadata for one followed Official Account from WeChat.
    Refresh {
        /// Official Account username (for example gh_... or weixin).
        id: String,
    },
    /// Read saved Official Account article pushes in newest-first order, including every item in multi-article pushes.
    Feed {
        /// Show only pushes from this Official Account username.
        #[arg(long = "account-id")]
        account_id: Option<String>,
        /// Local text search over saved article titles, digests, URLs and publisher names or pinyin (also accepts --q).
        #[arg(long, alias = "q")]
        search: Option<String>,
        /// Maximum number of pushes to return (1 to 200).
        #[arg(long)]
        limit: Option<u32>,
        /// Continuation cursor from the previous page's nextCursor.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Search for an Official Account by exact public WeChat ID or alias.
    Search {
        /// Exact public WeChat ID or alias to look up.
        query: String,
    },
    /// Follow an Official Account by direct ID (gh_...) or by --target-ref from `search`.
    Follow {
        /// Direct Official Account username (for example gh_...). Omit when passing --target-ref.
        #[arg(conflicts_with = "target_ref", required_unless_present = "target_ref")]
        id: Option<String>,
        /// Opaque targetRef returned by `wx official-accounts search`.
        #[arg(
            long = "target-ref",
            conflicts_with = "id",
            required_unless_present = "id"
        )]
        target_ref: Option<String>,
        /// Stable idempotency key for this follow request. Generated automatically if omitted.
        #[arg(long = "idempotency-key")]
        idempotency_key: Option<String>,
        /// Seconds to wait for the operation to finish (0 returns immediately).
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// Return the queued operation immediately without waiting.
        #[arg(long)]
        detach: bool,
    },
    /// Unfollow a saved Official Account while keeping local chat history.
    Unfollow {
        /// Official Account username to unfollow.
        id: String,
        /// Seconds to wait for the operation to finish (0 returns immediately).
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// Return the queued operation immediately without waiting.
        #[arg(long)]
        detach: bool,
    },
    /// Star a followed Official Account so it sorts at the top of the list.
    Star {
        /// Official Account username to star.
        id: String,
        /// Seconds to wait for the operation to finish (0 returns immediately).
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// Return the queued operation immediately without waiting.
        #[arg(long)]
        detach: bool,
    },
    /// Remove the star from a followed Official Account.
    Unstar {
        /// Official Account username to unstar.
        id: String,
        /// Seconds to wait for the operation to finish (0 returns immediately).
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// Return the queued operation immediately without waiting.
        #[arg(long)]
        detach: bool,
    },
    /// Show an Official Account's custom menu, or click one of its menu buttons.
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Menu {
        #[command(subcommand)]
        command: Option<OfficialAccountMenuCommand>,
        /// Official Account username to inspect.
        #[arg(required = true)]
        id: Option<String>,
    },
    /// Read subscribe-message notification settings for a saved Official Account (read-only).
    Notices {
        /// Official Account username to query.
        id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum OfficialAccountMenuCommand {
    /// Click a custom menu button (`type: click`) on a followed Official Account.
    Click {
        /// Official Account username.
        id: String,
        /// Server-assigned button ID from `wx official-accounts menu <ID>`.
        #[arg(long = "button-id")]
        button_id: u32,
        /// Event key of the click button from `wx official-accounts menu <ID>`.
        #[arg(long)]
        key: String,
        /// Stable idempotency key for this click request. Generated automatically if omitted.
        #[arg(long = "idempotency-key")]
        idempotency_key: Option<String>,
        /// Seconds to wait for the operation to finish (0 returns immediately).
        #[arg(long, default_value_t = 30)]
        wait: u64,
        /// Return the queued operation immediately without waiting.
        #[arg(long)]
        detach: bool,
    },
}

pub(crate) async fn run(r: &Remote, command: OfficialAccountsCommand) -> Result<Value> {
    match command {
        OfficialAccountsCommand::List {
            q,
            kind,
            starred,
            limit,
            cursor,
        } => {
            r.get(&query(
                r.path("official-accounts")?,
                &[
                    ("q", q),
                    ("kind", kind.map(|k| k.as_str().to_owned())),
                    ("starred", starred.then(|| "true".to_owned())),
                    ("limit", limit.map(|n| n.to_string())),
                    ("cursor", cursor),
                ],
            ))
            .await
        }
        OfficialAccountsCommand::Get { id } => {
            r.get(&r.path(&format!("official-accounts/{}", encode(&id)))?)
                .await
        }
        OfficialAccountsCommand::Refresh { id } => {
            r.post(
                &r.path(&format!("official-accounts/{}/refresh", encode(&id)))?,
                json!({}),
            )
            .await
        }
        OfficialAccountsCommand::Feed {
            account_id,
            search,
            limit,
            cursor,
        } => {
            r.get(&query(
                r.path("official-accounts/feed")?,
                &[
                    ("accountId", account_id),
                    ("search", search),
                    ("limit", limit.map(|n| n.to_string())),
                    ("cursor", cursor),
                ],
            ))
            .await
        }
        OfficialAccountsCommand::Search { query: q } => {
            r.post(&r.path("official-accounts/search")?, json!({ "query": q }))
                .await
        }
        OfficialAccountsCommand::Follow {
            id,
            target_ref,
            idempotency_key,
            wait,
            detach,
        } => {
            let key = idempotency_key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let body = if let Some(reference) = target_ref {
                json!({ "targetRef": reference })
            } else {
                json!({ "id": id.unwrap_or_default() })
            };
            let op = r
                .request(
                    reqwest::Method::POST,
                    &r.path("official-accounts")?,
                    Some(body),
                    Some(&key),
                )
                .await?;
            wait::wait_operation_until(r, op, if detach { 0 } else { wait }, |op| {
                wait::is_active_operation(op) || wait::is_awaiting_contact_sync(op)
            })
            .await
        }
        OfficialAccountsCommand::Unfollow { id, wait, detach } => {
            let op = r
                .request(
                    reqwest::Method::DELETE,
                    &r.path(&format!("official-accounts/{}", encode(&id)))?,
                    None,
                    None,
                )
                .await?;
            wait::wait_operation_until(r, op, if detach { 0 } else { wait }, |op| {
                wait::is_active_operation(op) || wait::is_awaiting_contact_sync(op)
            })
            .await
        }
        OfficialAccountsCommand::Star { id, wait, detach } => {
            let op = r
                .request(
                    reqwest::Method::PUT,
                    &r.path(&format!("official-accounts/{}/star", encode(&id)))?,
                    Some(json!({ "starred": true })),
                    None,
                )
                .await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await
        }
        OfficialAccountsCommand::Unstar { id, wait, detach } => {
            let op = r
                .request(
                    reqwest::Method::PUT,
                    &r.path(&format!("official-accounts/{}/star", encode(&id)))?,
                    Some(json!({ "starred": false })),
                    None,
                )
                .await?;
            wait_operation(r, op, if detach { 0 } else { wait }).await
        }
        OfficialAccountsCommand::Menu { command, id } => match command {
            Some(OfficialAccountMenuCommand::Click {
                id,
                button_id,
                key,
                idempotency_key,
                wait,
                detach,
            }) => {
                let idem = idempotency_key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let op = r
                    .request(
                        reqwest::Method::POST,
                        &r.path(&format!("official-accounts/{}/menu-clicks", encode(&id)))?,
                        Some(json!({ "buttonId": button_id, "key": key })),
                        Some(&idem),
                    )
                    .await?;
                wait_operation(r, op, if detach { 0 } else { wait }).await
            }
            None => {
                let id = id.unwrap_or_default();
                r.get(&r.path(&format!("official-accounts/{}/menu", encode(&id)))?)
                    .await
            }
        },
        OfficialAccountsCommand::Notices { id } => {
            r.get(&r.path(&format!("official-accounts/{}/notices", encode(&id)))?)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    #[test]
    fn official_accounts_cli_parses_menu_read_and_click() {
        Cli::command().debug_assert();

        let read_cli = Cli::try_parse_from(["wx", "official-accounts", "menu", "gh_demo"]).unwrap();
        match read_cli.command {
            Command::OfficialAccounts {
                command: OfficialAccountsCommand::Menu { command: None, id },
            } => assert_eq!(id.as_deref(), Some("gh_demo")),
            _ => panic!("expected menu read command"),
        }

        let click_cli = Cli::try_parse_from([
            "wx",
            "official-accounts",
            "menu",
            "click",
            "gh_demo",
            "--button-id",
            "42",
            "--key",
            "rselfmenu_0_1",
        ])
        .unwrap();
        match click_cli.command {
            Command::OfficialAccounts {
                command:
                    OfficialAccountsCommand::Menu {
                        command:
                            Some(OfficialAccountMenuCommand::Click {
                                id, button_id, key, ..
                            }),
                        id: None,
                    },
            } => {
                assert_eq!(id, "gh_demo");
                assert_eq!(button_id, 42);
                assert_eq!(key, "rselfmenu_0_1");
            }
            _ => panic!("expected menu click command"),
        }

        assert!(Cli::try_parse_from(["wx", "official-accounts", "menu"]).is_err());
    }

    #[test]
    fn official_accounts_cli_parses_list_and_feed_search_flags_and_aliases() {
        for flag in ["--q", "--search"] {
            let cli =
                Cli::try_parse_from(["wx", "official-accounts", "list", flag, "sspai"]).unwrap();
            match cli.command {
                Command::OfficialAccounts {
                    command: OfficialAccountsCommand::List { q, .. },
                } => assert_eq!(q.as_deref(), Some("sspai"), "flag={flag}"),
                _ => panic!("expected list command for {flag}"),
            }
        }

        for flag in ["--search", "--q"] {
            let cli =
                Cli::try_parse_from(["wx", "official-accounts", "feed", flag, "coffee"]).unwrap();
            match cli.command {
                Command::OfficialAccounts {
                    command: OfficialAccountsCommand::Feed { search, .. },
                } => assert_eq!(search.as_deref(), Some("coffee"), "flag={flag}"),
                _ => panic!("expected feed command for {flag}"),
            }
        }
    }
}
