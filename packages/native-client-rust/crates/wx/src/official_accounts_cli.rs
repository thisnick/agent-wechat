//! `wx official-accounts`: list, inspect, refresh and read the feed of followed Official Accounts.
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
        /// Filter by case-insensitive text matching name, alias, ID, intro or verification info.
        #[arg(long)]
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
        /// Maximum number of pushes to return (1 to 200).
        #[arg(long)]
        limit: Option<u32>,
        /// Continuation cursor from the previous page's nextCursor.
        #[arg(long)]
        cursor: Option<String>,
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
            limit,
            cursor,
        } => {
            r.get(&query(
                r.path("official-accounts/feed")?,
                &[
                    ("accountId", account_id),
                    ("limit", limit.map(|n| n.to_string())),
                    ("cursor", cursor),
                ],
            ))
            .await
        }
    }
}
