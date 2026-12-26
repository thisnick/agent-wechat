//! Registry storage for issued scoped API tokens (access keys).
use super::*;
use std::collections::BTreeSet;
use wechat_error::codes;

/// Maximum number of active (non-revoked, non-expired) scoped tokens allowed per hub.
/// Keeps `access_tokens` bounded so registry scans remain tiny.
pub const MAX_ACTIVE_TOKENS: i64 = 100;

/// Permission scope granted to a scoped API token.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
pub enum TokenScope {
    /// Read chats, messages, contacts, groups and events.
    #[serde(rename = "read")]
    Read,
    /// Download attachments, avatars and Moments media, and configure auto-download limits.
    #[serde(rename = "media")]
    Media,
    /// Send and recall messages.
    #[serde(rename = "send")]
    Send,
    /// Mark chats and Moments notices as read.
    #[serde(rename = "read-state")]
    ReadState,
    /// Sign in, connect and disconnect accounts.
    #[serde(rename = "login")]
    Login,
    /// Read call state and events, control calls and exchange call audio.
    #[serde(rename = "calls")]
    Calls,
    /// Manage accounts, profile, groups, contacts, pins and mutes. Grants all other
    /// account scopes on allowed accounts, but never managing tokens, stopping the daemon,
    /// or calling `/unsafe/*` routes.
    #[serde(rename = "admin")]
    Admin,
    /// Opt-in unsafe scope for sending raw authenticated WeChat requests (`POST /unsafe/rpc`).
    /// Never implied by `send`, `admin`, or the default owner token (the owner token can mint
    /// tokens with this scope, so refusing it directly is an accident guard, not a boundary).
    #[serde(rename = "unsafe-rpc")]
    UnsafeRpc,
    /// Opt-in unsafe scope for reading unrecognized pushes and raw stored non-call messages
    /// (`GET /unsafe/pushes/*`, `POST /unsafe/pushes/{id}/ack`, `GET /unsafe/messages/{id}/raw`).
    /// Never implied by `read`, `admin`, or the default owner token.
    #[serde(rename = "unsafe-read")]
    UnsafeRead,
    /// Opt-in unsafe scope for writing and undoing local message projections under
    /// `/v1/accounts/{account}/unsafe/projections/*`. Never implied by `send`, `admin`,
    /// or the default owner token.
    #[serde(rename = "unsafe-save")]
    UnsafeSave,
}

impl TokenScope {
    /// Standard account scopes granted directly to the owner token in auth context.
    pub const STANDARD: &'static [Self] = &[
        Self::Read,
        Self::Media,
        Self::Send,
        Self::ReadState,
        Self::Login,
        Self::Calls,
        Self::Admin,
    ];

    /// Every supported token scope in canonical display order.
    pub const ALL: &'static [Self] = &[
        Self::Read,
        Self::Media,
        Self::Send,
        Self::ReadState,
        Self::Login,
        Self::Calls,
        Self::Admin,
        Self::UnsafeRpc,
        Self::UnsafeRead,
        Self::UnsafeSave,
    ];

    /// Wire name of this scope.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Media => "media",
            Self::Send => "send",
            Self::ReadState => "read-state",
            Self::Login => "login",
            Self::Calls => "calls",
            Self::Admin => "admin",
            Self::UnsafeRpc => "unsafe-rpc",
            Self::UnsafeRead => "unsafe-read",
            Self::UnsafeSave => "unsafe-save",
        }
    }

    /// Parse a wire scope name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "read" => Some(Self::Read),
            "media" => Some(Self::Media),
            "send" => Some(Self::Send),
            "read-state" => Some(Self::ReadState),
            "login" => Some(Self::Login),
            "calls" => Some(Self::Calls),
            "admin" => Some(Self::Admin),
            "unsafe-rpc" => Some(Self::UnsafeRpc),
            "unsafe-read" => Some(Self::UnsafeRead),
            "unsafe-save" => Some(Self::UnsafeSave),
            _ => None,
        }
    }
}

/// Stored record for an issued scoped API token (without its secret value).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessToken {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_prefix: Option<String>,
    pub accounts: Vec<String>,
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
}

fn validate_token_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        bail!(codes::INVALID_TOKEN_NAME);
    }
    Ok(trimmed.to_owned())
}

fn validate_token_prefix(prefix: Option<&str>) -> Result<Option<String>> {
    let Some(prefix) = prefix else {
        return Ok(None);
    };
    if prefix.is_empty() || prefix.len() > 32 || !prefix.bytes().all(|byte| byte.is_ascii_graphic())
    {
        bail!(codes::INVALID_REQUEST);
    }
    Ok(Some(prefix.to_owned()))
}

fn normalize_token_accounts(accounts: &[String]) -> Result<Vec<String>> {
    if accounts.is_empty() || accounts.len() > 100 {
        bail!(codes::INVALID_TOKEN_ACCOUNTS);
    }
    let mut normalized = Vec::with_capacity(accounts.len());
    let mut has_wildcard = false;
    for raw in accounts {
        let account = raw.trim();
        if account.is_empty() || account.chars().any(char::is_control) {
            bail!(codes::INVALID_TOKEN_ACCOUNTS);
        }
        if account == "*" {
            has_wildcard = true;
        }
        if !normalized.iter().any(|existing| existing == account) {
            normalized.push(account.to_owned());
        }
    }
    if normalized.is_empty() || (has_wildcard && normalized.len() > 1) {
        bail!(codes::INVALID_TOKEN_ACCOUNTS);
    }
    Ok(normalized)
}

fn normalize_token_scopes(scopes: &[String]) -> Result<Vec<String>> {
    if scopes.is_empty() {
        bail!(codes::INVALID_TOKEN_SCOPES);
    }
    let mut parsed = BTreeSet::new();
    for raw in scopes {
        let scope =
            TokenScope::parse(raw).ok_or_else(|| anyhow::anyhow!(codes::INVALID_TOKEN_SCOPES))?;
        parsed.insert(scope);
    }
    Ok(parsed
        .into_iter()
        .map(|scope| scope.as_str().to_owned())
        .collect())
}

impl Store {
    /// Issue a scoped API token without recording a display prefix.
    pub fn issue_token(
        &self,
        name: &str,
        digest: &str,
        accounts: &[String],
        scopes: &[String],
        expires_at: Option<i64>,
    ) -> Result<AccessToken> {
        self.issue_token_with_prefix(name, digest, None, accounts, scopes, expires_at)
    }

    /// Issue a scoped API token, validating grants, expiry and active-token bounds.
    pub fn issue_token_with_prefix(
        &self,
        name: &str,
        digest: &str,
        token_prefix: Option<&str>,
        accounts: &[String],
        scopes: &[String],
        expires_at: Option<i64>,
    ) -> Result<AccessToken> {
        let name = validate_token_name(name)?;
        let token_prefix = validate_token_prefix(token_prefix)?;
        let accounts = normalize_token_accounts(accounts)?;
        let scopes = normalize_token_scopes(scopes)?;
        let now = unix_seconds();
        if expires_at.is_some_and(|expiry| expiry <= now) {
            bail!(codes::INVALID_TOKEN_EXPIRY);
        }
        let mut db = self.registry()?;
        for account in &accounts {
            if account != "*" {
                db.require_registered(account)?;
            }
        }
        let active: i64 = db.query_row(
            "SELECT COUNT(*) FROM access_tokens \
             WHERE revoked=0 AND (expires_at IS NULL OR expires_at>?1)",
            [now],
            |r| r.get(0),
        )?;
        if active >= MAX_ACTIVE_TOKENS {
            bail!(codes::TOKEN_LIMIT_REACHED);
        }
        let token = AccessToken {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            digest: digest.into(),
            token_prefix,
            accounts,
            scopes,
            created_at: Some(now),
            expires_at,
            last_used_at: None,
            revoked: false,
            revoked_at: None,
        };
        db.execute(
            "INSERT INTO access_tokens(\
                 id,name,digest,token_prefix,accounts_json,scopes_json,\
                 created_at,expires_at,last_used_at,revoked,revoked_at\
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,NULL,0,NULL)",
            params![
                token.id,
                token.name,
                token.digest,
                token.token_prefix,
                serde_json::to_string(&token.accounts)?,
                serde_json::to_string(&token.scopes)?,
                token.created_at,
                token.expires_at
            ],
        )?;
        Ok(token)
    }

    /// List all issued API tokens, active newest-first.
    pub fn access_tokens(&self) -> Result<Vec<AccessToken>> {
        let db = self.registry()?;
        let mut q = db.prepare(
            "SELECT id,name,digest,token_prefix,accounts_json,scopes_json,\
                    created_at,expires_at,last_used_at,revoked,revoked_at \
             FROM access_tokens \
             ORDER BY revoked ASC, COALESCE(created_at, 0) DESC, rowid DESC, id ASC",
        )?;
        let rows = q.query_map([], |r| {
            let accounts_raw: String = r.get(4)?;
            let scopes_raw: String = r.get(5)?;
            Ok(AccessToken {
                id: r.get(0)?,
                name: r.get(1)?,
                digest: r.get(2)?,
                token_prefix: r.get(3)?,
                accounts: serde_json::from_str(&accounts_raw).unwrap_or_default(),
                scopes: serde_json::from_str(&scopes_raw).unwrap_or_default(),
                created_at: r.get(6)?,
                expires_at: r.get(7)?,
                last_used_at: r.get(8)?,
                revoked: r.get(9)?,
                revoked_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Mark an issued API token revoked and record the first revocation timestamp.
    pub fn revoke_token(&self, id: &str) -> Result<bool> {
        let db = self.registry()?;
        let now = unix_seconds();
        let changed = db.execute(
            "UPDATE access_tokens \
             SET revoked=1, revoked_at=COALESCE(revoked_at, ?1) \
             WHERE id=?2",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Record when a scoped token was most recently accepted by the API.
    pub fn touch_token_last_used(&self, id: &str, now: i64) -> Result<()> {
        let db = self.registry()?;
        db.execute(
            "UPDATE access_tokens \
             SET last_used_at=?1 \
             WHERE id=?2 AND (last_used_at IS NULL OR last_used_at<?1)",
            params![now, id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_error::ErrorCode;

    fn setup() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("data")).unwrap();
        store.create_account("test").unwrap();
        (tmp, store)
    }

    #[test]
    fn token_validation_uses_declared_error_codes_and_normalizes_grants() {
        let (_t, store) = setup();
        let now = unix_seconds();

        let err = store
            .issue_token("   ", "hash", &["test".into()], &["read".into()], None)
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_NAME));

        let err = store
            .issue_token(
                "bad\nname",
                "hash",
                &["test".into()],
                &["read".into()],
                None,
            )
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_NAME));

        let err = store
            .issue_token("no-accts", "hash", &[], &["read".into()], None)
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_ACCOUNTS));

        let err = store
            .issue_token(
                "mixed-wildcard",
                "hash",
                &["*".into(), "test".into()],
                &["read".into()],
                None,
            )
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_ACCOUNTS));

        let err = store
            .issue_token(
                "unknown-scope",
                "hash",
                &["test".into()],
                &["bogus".into()],
                None,
            )
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_SCOPES));

        let err = store
            .issue_token(
                "past",
                "hash",
                &["test".into()],
                &["read".into()],
                Some(now - 5),
            )
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::INVALID_TOKEN_EXPIRY));

        let grant = store
            .issue_token_with_prefix(
                "  Archiver  ",
                "sha256-secret-digest",
                Some("wxk_12345678"),
                &["test".into(), "test".into()],
                &["send".into(), "read".into(), "read".into()],
                Some(now + 3600),
            )
            .unwrap();
        assert_eq!(grant.name, "Archiver");
        assert_eq!(grant.token_prefix.as_deref(), Some("wxk_12345678"));
        assert_eq!(grant.accounts, vec!["test"]);
        assert_eq!(grant.scopes, vec!["read", "send"]);
        assert!(grant.created_at.is_some());
        assert!(grant.last_used_at.is_none());
        assert!(grant.revoked_at.is_none());

        let json = serde_json::to_string(&grant).unwrap();
        assert!(!json.contains("sha256-secret-digest"));
        assert!(!json.contains("digest"));

        store.touch_token_last_used(&grant.id, now + 10).unwrap();
        store.touch_token_last_used(&grant.id, now + 5).unwrap();
        let listed = store.access_tokens().unwrap();
        assert_eq!(listed[0].last_used_at, Some(now + 10));

        assert!(store.revoke_token(&grant.id).unwrap());
        let first_revoked_at = store.access_tokens().unwrap()[0].revoked_at;
        assert!(first_revoked_at.is_some());
        assert!(store.revoke_token(&grant.id).unwrap());
        assert_eq!(
            store.access_tokens().unwrap()[0].revoked_at,
            first_revoked_at
        );
    }

    #[test]
    fn same_second_tokens_sort_deterministically_newest_first() {
        let (_t, store) = setup();
        let first = store
            .issue_token("first", "hash-1", &["*".into()], &["read".into()], None)
            .unwrap();
        let second = store
            .issue_token("second", "hash-2", &["*".into()], &["read".into()], None)
            .unwrap();
        let third = store
            .issue_token("third", "hash-3", &["*".into()], &["read".into()], None)
            .unwrap();
        // Force identical created_at so ordering exercises the rowid tie-breaker.
        let fixed_ts = first.created_at.unwrap();
        store
            .registry()
            .unwrap()
            .execute("UPDATE access_tokens SET created_at=?1", [fixed_ts])
            .unwrap();
        let ids: Vec<String> = store
            .access_tokens()
            .unwrap()
            .into_iter()
            .map(|token| token.id)
            .collect();
        assert_eq!(ids, vec![third.id, second.id, first.id]);
    }

    #[test]
    fn active_token_cap_enforces_limit_and_allows_replacement_after_revoke() {
        let (_t, store) = setup();
        let mut first_id = String::new();
        for index in 0..MAX_ACTIVE_TOKENS {
            let grant = store
                .issue_token(
                    &format!("tok-{index}"),
                    &format!("hash-{index}"),
                    &["*".into()],
                    &["read".into()],
                    None,
                )
                .unwrap();
            if index == 0 {
                first_id = grant.id;
            }
        }
        let err = store
            .issue_token(
                "over-limit",
                "hash-over",
                &["*".into()],
                &["read".into()],
                None,
            )
            .unwrap_err();
        assert_eq!(ErrorCode::of(&err), Some(codes::TOKEN_LIMIT_REACHED));

        assert!(store.revoke_token(&first_id).unwrap());
        let replacement = store
            .issue_token(
                "replacement",
                "hash-new",
                &["*".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        assert_eq!(replacement.name, "replacement");
    }

    #[test]
    fn v4_registry_migrates_to_v5_preserving_legacy_tokens_with_null_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        private_dir(&root).unwrap();
        let db_path = root.join("registry.sqlite");
        {
            wechat_platform::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&db_path)
                .unwrap();
            let db = Connection::open(&db_path).unwrap();
            db.execute_batch(include_str!("../migrations/registry/V001__registry.sql"))
                .unwrap();
            db.execute(
                "INSERT INTO metadata(key,value) VALUES('server_id','srv-1')",
                [],
            )
            .unwrap();
            db.execute_batch(include_str!(
                "../migrations/registry/V002__account_settings_tokens.sql"
            ))
            .unwrap();
            db.execute_batch(include_str!(
                "../migrations/registry/V003__removed_accounts.sql"
            ))
            .unwrap();
            db.execute_batch(include_str!(
                "../migrations/registry/V004__media_download_settings.sql"
            ))
            .unwrap();
            db.execute(
                "INSERT INTO access_tokens(id,name,digest,accounts_json,scopes_json,expires_at,revoked) \
                 VALUES('legacy-1','Legacy','digest-1','[\"*\"]','[\"read\"]',NULL,0)",
                [],
            )
            .unwrap();
        }
        let store = Store::open_existing(&root).unwrap();
        let tokens = store.access_tokens().unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].id, "legacy-1");
        assert_eq!(tokens[0].name, "Legacy");
        assert_eq!(tokens[0].token_prefix, None);
        assert_eq!(tokens[0].created_at, None);
        assert_eq!(tokens[0].last_used_at, None);
        assert_eq!(tokens[0].revoked_at, None);
        assert!(!tokens[0].revoked);
    }
}
