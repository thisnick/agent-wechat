//! Owner-only API token (access key) management routes and wire contracts.
use super::*;
use axum::http::header;
use rand::RngCore;
use wechat_error::codes;
use wechat_store::{AccessToken, TokenScope};

/// Distinguishable prefix added to newly minted scoped bearer tokens.
const SCOPED_TOKEN_TAG: &str = "wxk_";
/// Number of leading characters stored as the non-secret display prefix (`wxk_` + 8 hex chars).
/// Exposes 32 bits of the 256-bit random secret, leaving 224 bits secret.
const DISPLAY_PREFIX_LEN: usize = 12;
/// Minimum interval between persisted `last_used_at` updates for one token.
const LAST_USED_THROTTLE_SECS: i64 = 60;

/// Whether the active bearer token is the hub's owner token or an issued scoped token.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NativeTokenKind {
    /// Full-privilege hub owner token, which can also manage API tokens and stop the daemon.
    Owner,
    /// Issued least-privilege API token limited to chosen accounts and scopes.
    Scoped,
}

/// Capabilities and identity of the bearer token authenticating the current request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAuthContext {
    /// Whether this request uses the hub's owner token or a scoped API token.
    pub kind: NativeTokenKind,
    /// True when this token may list, create and revoke API tokens (`/v1/tokens`).
    pub can_manage_tokens: bool,
    /// Stable ID of the scoped token. Omitted for the owner token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token_id: Option<String>,
    /// Human-readable label of the scoped token. Omitted for the owner token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token_name: Option<String>,
    /// Account IDs this token may access, or `["*"]` for every account.
    pub accounts: Vec<String>,
    /// Permission scopes granted to this token (all standard scopes for the owner token,
    /// excluding opt-in `unsafe-*` scopes).
    pub scopes: Vec<TokenScope>,
    /// Unix time in seconds when this token expires. Omitted when it does not expire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub expires_at: Option<i64>,
}

/// Request to issue a scoped API token.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TokenRequest {
    /// A label for the token (1 to 128 UTF-8 bytes, trimmed, no control characters).
    pub name: String,
    /// Account IDs the token can use, or `["*"]` for every account.
    pub accounts: Vec<String>,
    /// Scopes the token grants: `read`, `media`, `send`, `read-state`, `login`, `calls`, `admin`,
    /// or the opt-in unsafe scopes `unsafe-rpc`, `unsafe-read` and `unsafe-save`. Only the owner
    /// token may mint tokens (including unsafe scopes), so refusing the owner token on `/unsafe/*`
    /// is an accident guard rather than a security boundary against a holder of the owner token.
    #[ts(type = "Array<TokenScope>")]
    pub scopes: Vec<String>,
    /// Unix time in seconds when the token stops working. Omit it for no expiry.
    #[ts(optional, type = "number")]
    pub expires_at: Option<i64>,
}

/// Metadata for one issued API token, without its secret value or digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAccessToken {
    /// Stable token identifier (UUID).
    pub id: String,
    /// Human-readable label for the token.
    pub name: String,
    /// Non-secret leading characters of the token for identification, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub token_prefix: Option<String>,
    /// Account IDs the token may access, or `["*"]` for every account.
    pub accounts: Vec<String>,
    /// Permission scopes granted to this token.
    pub scopes: Vec<TokenScope>,
    /// Unix time in seconds when the token was created, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub created_at: Option<i64>,
    /// Unix time in seconds when the token expires, or null if it does not expire.
    #[ts(type = "number | null")]
    pub expires_at: Option<i64>,
    /// Unix time in seconds when the token was last accepted by the hub, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub last_used_at: Option<i64>,
    /// True once the token has been revoked.
    pub revoked: bool,
    /// Unix time in seconds when the token was revoked, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub revoked_at: Option<i64>,
}

/// All issued API tokens on this hub, without their secret values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAccessTokenList {
    /// Issued API tokens, active newest first.
    pub items: Vec<NativeAccessToken>,
}

/// Response from issuing a new scoped API token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeIssuedAccessToken {
    /// Secret bearer token value. Returned only in this response and never stored in plaintext.
    pub token: String,
    /// Metadata for the newly created token.
    pub grant: NativeAccessToken,
}

/// Result of revoking an issued API token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeRevokedAccessToken {
    /// True when a token with this ID existed and is now revoked; false when no token matched.
    pub revoked: bool,
}

impl From<AccessToken> for NativeAccessToken {
    fn from(value: AccessToken) -> Self {
        Self {
            id: value.id,
            name: value.name,
            token_prefix: value.token_prefix,
            accounts: value.accounts,
            scopes: value
                .scopes
                .iter()
                .filter_map(|scope| TokenScope::parse(scope))
                .collect(),
            created_at: value.created_at,
            expires_at: value.expires_at,
            last_used_at: value.last_used_at,
            revoked: value.revoked,
            revoked_at: value.revoked_at,
        }
    }
}

pub(super) fn auth_context(claims: &Claims) -> NativeAuthContext {
    match &claims.grant {
        None => NativeAuthContext {
            kind: NativeTokenKind::Owner,
            can_manage_tokens: true,
            token_id: None,
            token_name: None,
            accounts: vec!["*".into()],
            scopes: TokenScope::STANDARD.to_vec(),
            expires_at: None,
        },
        Some(grant) => NativeAuthContext {
            kind: NativeTokenKind::Scoped,
            can_manage_tokens: false,
            token_id: Some(grant.id.clone()),
            token_name: Some(grant.name.clone()),
            accounts: grant.accounts.clone(),
            scopes: grant
                .scopes
                .iter()
                .filter_map(|scope| TokenScope::parse(scope))
                .collect(),
            expires_at: grant.expires_at,
        },
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/tokens", get(list_tokens).post(issue_token))
        .api_route("/v1/tokens/{id}", axum::routing::delete(revoke_token))
}

fn no_store_json<T: Serialize>(body: T) -> Response {
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(body),
    )
        .into_response()
}

fn require_owner(claims: &Claims) -> ApiResult<()> {
    if claims.grant.is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            codes::OWNER_TOKEN_REQUIRED.as_str(),
        ));
    }
    Ok(())
}

async fn list_tokens(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Response> {
    require_owner(&c)?;
    let store = app.core.store.clone();
    let items: Vec<NativeAccessToken> = work(move || {
        Ok(store
            .access_tokens()?
            .into_iter()
            .map(NativeAccessToken::from)
            .collect())
    })
    .await?;
    Ok(no_store_json(NativeAccessTokenList { items }))
}

async fn issue_token(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Json(input): Json<TokenRequest>,
) -> ApiResult<Response> {
    require_owner(&c)?;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut token = String::with_capacity(SCOPED_TOKEN_TAG.len() + 64);
    token.push_str(SCOPED_TOKEN_TAG);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(token, "{byte:02x}");
    }
    let prefix = token[..DISPLAY_PREFIX_LEN].to_owned();
    let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
    let store = app.core.store.clone();
    let grant = work(move || {
        store.issue_token_with_prefix(
            &input.name,
            &hash,
            Some(&prefix),
            &input.accounts,
            &input.scopes,
            input.expires_at,
        )
    })
    .await?;
    Ok(no_store_json(NativeIssuedAccessToken {
        token,
        grant: NativeAccessToken::from(grant),
    }))
}

async fn revoke_token(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    require_owner(&c)?;
    let store = app.core.store.clone();
    let token_id = id.clone();
    let revoked = work(move || store.revoke_token(&token_id)).await?;
    if revoked {
        if let Ok(mut map) = app.token_last_used.lock() {
            map.remove(&id);
        }
    }
    Ok(no_store_json(NativeRevokedAccessToken { revoked }))
}

/// Update `last_used_at` at most once per [`LAST_USED_THROTTLE_SECS`] per scoped token.
pub(super) async fn record_last_used_if_due(app: &App, grant: &AccessToken) {
    let now = wechat_store::unix_seconds();
    let should_write = match app.token_last_used.lock() {
        Ok(mut cache) => {
            let last = cache.get(&grant.id).copied().or(grant.last_used_at);
            if last.is_none_or(|ts| now.saturating_sub(ts) >= LAST_USED_THROTTLE_SECS) {
                if cache.len() >= 256 {
                    cache.retain(|_, ts| now.saturating_sub(*ts) < LAST_USED_THROTTLE_SECS);
                }
                cache.insert(grant.id.clone(), now);
                true
            } else {
                false
            }
        }
        Err(_) => false,
    };
    if should_write {
        let store = app.core.store.clone();
        let id = grant.id.clone();
        let _ = tokio::task::spawn_blocking(move || store.touch_token_last_used(&id, now)).await;
    }
}

pub fn read_token(path: &std::path::Path) -> Result<String> {
    use std::io::Read;
    let file = wechat_platform::OpenOptions::new()
        .read(true)
        .custom_flags(wechat_platform::NOFOLLOW)
        .open(path)
        .context("cannot open API token file")?;
    let meta = file.metadata().context("cannot read API token metadata")?;
    if !meta.is_file() || !wechat_platform::private_file(&file)? || meta.len() > 1024 {
        bail!("API token must be an owner-only regular file of at most 1024 bytes");
    }
    let mut token = String::new();
    file.take(1025)
        .read_to_string(&mut token)
        .context("cannot read API token file")?;
    if token.len() > 1024 {
        bail!("API token file is too large");
    }
    let token = token.trim();
    if token.len() < 32 || !token.bytes().all(|b| b.is_ascii_graphic()) {
        bail!("invalid API token file");
    }
    Ok(token.into())
}

/// A new random owner token: 32 bytes from the OS, as 64 hex characters.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn provision_token(path: &std::path::Path, allow_create: bool) -> Result<String> {
    use std::io::Write;
    if std::fs::symlink_metadata(path).is_ok() {
        return read_token(path);
    }
    if !allow_create {
        bail!("explicit API token file is missing");
    }
    let parent = path.parent().context("token file needs a parent")?;
    wechat_store::private_dir(parent)?;
    let token = generate_token();
    match wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(mut file) => {
            writeln!(file, "{token}")?;
            file.sync_all()?;
            wechat_platform::sync_dir(parent)?;
            Ok(token)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_token(path),
        Err(e) => Err(e).context("cannot provision API token"),
    }
}

#[cfg(test)]
#[path = "tokens_tests.rs"]
mod tests;
