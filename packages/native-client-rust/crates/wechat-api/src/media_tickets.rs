//! Short-lived, multi-use media stream tickets for `GET`/`HEAD` media content
//! endpoints, plus shared attachment download header helpers.
//!
//! Tickets allow `<video>` / `<audio>` / `<img>` elements and browser downloads
//! (which cannot attach `Authorization: Bearer` headers) to stream a single
//! account-bound media asset or Moments media item without placing persistent
//! bearer tokens in URLs. Every request using a ticket re-verifies that the
//! issuing grant is still valid and unrevoked.
use super::{ApiError, ApiResult, ApiRoute, App, Claims};
use axum::{
    extract::{Extension, Path, State},
    http::{header, Method, StatusCode, Uri},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Lifetime of a media stream ticket (30 minutes).
const MEDIA_TICKET_TTL_SECONDS: u64 = 30 * 60;
const MEDIA_TICKET_TTL: Duration = Duration::from_secs(MEDIA_TICKET_TTL_SECONDS);
/// Maximum active media stream tickets retained per account; oldest are pruned.
const MAX_TICKETS_PER_ACCOUNT: usize = 256;
/// Route path for issuing a media stream ticket.
pub(crate) const MEDIA_TICKETS_PATH: &str = "/v1/accounts/{a}/media-tickets";

/// Request to issue a short-lived, multi-use media stream ticket bound to one
/// media asset or Moments media item on this account.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[ts(tag = "kind", rename_all = "snake_case")]
pub enum NativeMediaTicketRequest {
    /// Authorize `GET`/`HEAD /v1/accounts/{a}/media/{assetId}/content`.
    Asset {
        /// Media asset identifier from `/media` or `/media/lookup`.
        #[serde(rename = "assetId")]
        asset_id: String,
        /// Which representation to serve (`original` or `preview`). Defaults to `original`.
        #[serde(default)]
        #[ts(optional)]
        representation: Option<crate::media::ContentRepresentation>,
    },
    /// Authorize `GET`/`HEAD /v1/accounts/{a}/moments/{postId}/media/{index}/content`.
    Moment {
        /// Decimal Moments post identifier.
        #[serde(rename = "postId")]
        post_id: String,
        /// Zero-based media item index (`0..64`).
        index: usize,
        /// Which variant to serve (`full` or `thumb`). Defaults to `full`.
        #[serde(default)]
        #[ts(optional)]
        variant: Option<crate::moments::MomentMediaVariant>,
    },
    /// Authorize `GET`/`HEAD /v1/accounts/{a}/favorites/{favoriteId}/channels/content`.
    FavoriteChannels {
        /// Positive favorite identifier from `/favorites`.
        #[serde(rename = "favoriteId")]
        favorite_id: u32,
        /// Which variant to serve (`full` or `thumb`). Defaults to `full`.
        #[serde(default)]
        #[ts(optional)]
        variant: Option<crate::moments::MomentMediaVariant>,
    },
}

/// Short-lived, multi-use stream ticket bound to one media asset or Moments item.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMediaTicket {
    /// 64-character lowercase hexadecimal ticket passed in `?ticket=`.
    pub ticket: String,
    /// Relative content URL path including `?ticket=<ticket>` and variant or representation.
    pub url: String,
    /// RFC 3339 UTC timestamp when this ticket expires.
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MediaTicketTarget {
    Asset {
        asset_id: String,
        representation: crate::media::ContentRepresentation,
    },
    Moment {
        post_id: String,
        index: usize,
        variant: crate::moments::MomentMediaVariant,
    },
    FavoriteChannels {
        favorite_id: u32,
        variant: crate::moments::MomentMediaVariant,
    },
}

struct IssuedMediaTicket {
    account: String,
    claims: Claims,
    target: MediaTicketTarget,
    issued_at: Instant,
    expires_at: Instant,
}

/// In-memory store of hashed, account- and target-bound media stream tickets.
#[derive(Clone, Default)]
pub(crate) struct MediaStreamTickets {
    entries: Arc<Mutex<BTreeMap<[u8; 32], IssuedMediaTicket>>>,
}

impl MediaStreamTickets {
    fn issue(
        &self,
        account: &str,
        claims: Claims,
        request: NativeMediaTicketRequest,
    ) -> ApiResult<NativeMediaTicket> {
        let (target, base_url) = validate_ticket_request(account, request)?;
        let now = Instant::now();
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "operation_failed"))?;
        entries.retain(|_, item| item.expires_at > now);
        // Cap per-account active tickets by pruning the oldest issued entries.
        loop {
            let mut count = 0usize;
            let mut oldest: Option<([u8; 32], Instant)> = None;
            for (digest, item) in entries.iter() {
                if item.account == account {
                    count += 1;
                    if oldest.is_none_or(|(_, ts)| item.issued_at < ts) {
                        oldest = Some((*digest, item.issued_at));
                    }
                }
            }
            if count < MAX_TICKETS_PER_ACCOUNT {
                break;
            }
            let Some((digest, _)) = oldest else {
                break;
            };
            entries.remove(&digest);
        }
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        let mut ticket = String::with_capacity(64);
        for byte in raw {
            use std::fmt::Write as _;
            let _ = write!(&mut ticket, "{byte:02x}");
        }
        let digest: [u8; 32] = Sha256::digest(ticket.as_bytes()).into();
        let expires_unix = wechat_store::unix_seconds() + MEDIA_TICKET_TTL_SECONDS as i64;
        entries.insert(
            digest,
            IssuedMediaTicket {
                account: account.to_owned(),
                claims,
                target,
                issued_at: now,
                expires_at: now + MEDIA_TICKET_TTL,
            },
        );
        let sep = if base_url.contains('?') { '&' } else { '?' };
        let url = format!("{base_url}{sep}ticket={ticket}");
        Ok(NativeMediaTicket {
            ticket,
            url,
            expires_at: format_unix_rfc3339(expires_unix),
        })
    }

    /// Verify a multi-use media ticket for `(account, target)` without consuming it.
    pub(crate) fn verify(
        &self,
        ticket: &str,
        account: &str,
        target: &MediaTicketTarget,
    ) -> Option<Claims> {
        if !is_hex_ticket(ticket) {
            return None;
        }
        let now = Instant::now();
        let digest: [u8; 32] = Sha256::digest(ticket.as_bytes()).into();
        let mut entries = self.entries.lock().ok()?;
        entries.retain(|_, item| item.expires_at > now);
        let entry = entries.get(&digest)?;
        if entry.expires_at <= now || entry.account != account || &entry.target != target {
            return None;
        }
        Some(entry.claims.clone())
    }

    /// Drop every active media ticket issued for `account` (on disconnect, logout, or removal).
    pub(crate) fn clear_account(&self, account: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, item| item.account != account);
        }
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(MEDIA_TICKETS_PATH, post(create_ticket))
}

async fn create_ticket(
    State(app): State<App>,
    Extension(claims): Extension<Claims>,
    Path(account): Path<String>,
    Json(body): Json<NativeMediaTicketRequest>,
) -> ApiResult<impl IntoResponse> {
    claims.require(Some(&account), "media")?;
    let store = app.core.store.clone();
    let check_claims = claims.clone();
    let check_account = account.clone();
    let current = super::work(move || {
        if !check_claims.valid(&store) {
            return Ok(false);
        }
        store.account(&check_account)?;
        Ok(true)
    })
    .await?;
    if !current {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let ticket = app.media_tickets.issue(&account, claims, body)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(ticket)))
}

fn is_safe_segment(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

fn is_valid_post_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|id| id != 0)
}

fn is_hex_ticket(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_ticket_request(
    account: &str,
    request: NativeMediaTicketRequest,
) -> ApiResult<(MediaTicketTarget, String)> {
    match request {
        NativeMediaTicketRequest::Asset {
            asset_id,
            representation,
        } => {
            if !is_safe_segment(&asset_id, 256) {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
            }
            let repr = representation.unwrap_or(crate::media::ContentRepresentation::Original);
            let url = match repr {
                crate::media::ContentRepresentation::Original => {
                    format!("/v1/accounts/{account}/media/{asset_id}/content")
                }
                crate::media::ContentRepresentation::Preview => {
                    format!(
                        "/v1/accounts/{account}/media/{asset_id}/content?representation=preview"
                    )
                }
            };
            Ok((
                MediaTicketTarget::Asset {
                    asset_id,
                    representation: repr,
                },
                url,
            ))
        }
        NativeMediaTicketRequest::Moment {
            post_id,
            index,
            variant,
        } => {
            if !is_valid_post_id(&post_id) || index >= 64 {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
            }
            let var = variant.unwrap_or(crate::moments::MomentMediaVariant::Full);
            let url = match var {
                crate::moments::MomentMediaVariant::Full => {
                    format!("/v1/accounts/{account}/moments/{post_id}/media/{index}/content")
                }
                crate::moments::MomentMediaVariant::Thumb => {
                    format!(
                        "/v1/accounts/{account}/moments/{post_id}/media/{index}/content?variant=thumb"
                    )
                }
            };
            Ok((
                MediaTicketTarget::Moment {
                    post_id,
                    index,
                    variant: var,
                },
                url,
            ))
        }
        NativeMediaTicketRequest::FavoriteChannels {
            favorite_id,
            variant,
        } => {
            if favorite_id == 0 {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
            }
            let var = variant.unwrap_or(crate::moments::MomentMediaVariant::Full);
            let url = match var {
                crate::moments::MomentMediaVariant::Full => {
                    format!("/v1/accounts/{account}/favorites/{favorite_id}/channels/content")
                }
                crate::moments::MomentMediaVariant::Thumb => format!(
                    "/v1/accounts/{account}/favorites/{favorite_id}/channels/content?variant=thumb"
                ),
            };
            Ok((
                MediaTicketTarget::FavoriteChannels {
                    favorite_id,
                    variant: var,
                },
                url,
            ))
        }
    }
}

fn parse_variant_ticket_query(query: &str) -> Option<(String, crate::moments::MomentMediaVariant)> {
    let mut ticket: Option<String> = None;
    let mut variant: Option<crate::moments::MomentMediaVariant> = None;
    let mut seen_download = false;
    let mut seen_filename = false;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        match k {
            "ticket" => {
                if ticket.is_some() || !is_hex_ticket(v) {
                    return None;
                }
                ticket = Some(v.to_owned());
            }
            "variant" => {
                if variant.is_some() {
                    return None;
                }
                variant = Some(match v {
                    "full" => crate::moments::MomentMediaVariant::Full,
                    "thumb" => crate::moments::MomentMediaVariant::Thumb,
                    _ => return None,
                });
            }
            "download" => {
                if seen_download {
                    return None;
                }
                seen_download = true;
            }
            "filename" => {
                if seen_filename {
                    return None;
                }
                seen_filename = true;
            }
            _ => return None,
        }
    }
    Some((
        ticket?,
        variant.unwrap_or(crate::moments::MomentMediaVariant::Full),
    ))
}

/// Match `GET`/`HEAD` requests to media, Moments, or Favorites Channels content
/// routes carrying `?ticket=`.
pub(crate) fn parse_media_ticket_route(
    method: &Method,
    uri: &Uri,
) -> Option<(String, MediaTicketTarget, String)> {
    if method != Method::GET && method != Method::HEAD {
        return None;
    }
    let rest = uri.path().strip_prefix("/v1/accounts/")?;
    let segments: Vec<&str> = rest.split('/').collect();
    let account = *segments.first()?;
    if account.is_empty() {
        return None;
    }
    let query = uri.query()?;

    if segments.len() == 4 && segments[1] == "media" && segments[3] == "content" {
        let asset_id = segments[2];
        if !is_safe_segment(asset_id, 256) {
            return None;
        }
        let mut ticket: Option<String> = None;
        let mut seen_download = false;
        let mut seen_filename = false;
        let mut representation: Option<crate::media::ContentRepresentation> = None;
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=')?;
            match k {
                "ticket" => {
                    if ticket.is_some() || !is_hex_ticket(v) {
                        return None;
                    }
                    ticket = Some(v.to_owned());
                }
                "representation" => {
                    if representation.is_some() {
                        return None;
                    }
                    representation = Some(match v {
                        "original" => crate::media::ContentRepresentation::Original,
                        "preview" => crate::media::ContentRepresentation::Preview,
                        _ => return None,
                    });
                }
                "download" => {
                    if seen_download {
                        return None;
                    }
                    seen_download = true;
                }
                "filename" => {
                    if seen_filename {
                        return None;
                    }
                    seen_filename = true;
                }
                _ => return None,
            }
        }
        let ticket = ticket?;
        return Some((
            account.to_owned(),
            MediaTicketTarget::Asset {
                asset_id: asset_id.to_owned(),
                representation: representation
                    .unwrap_or(crate::media::ContentRepresentation::Original),
            },
            ticket,
        ));
    }

    if segments.len() == 6
        && segments[1] == "moments"
        && segments[3] == "media"
        && segments[5] == "content"
    {
        let post_id = segments[2];
        let index: usize = segments[4].parse().ok().filter(|i| *i < 64)?;
        if !is_valid_post_id(post_id) {
            return None;
        }
        let (ticket, variant) = parse_variant_ticket_query(query)?;
        return Some((
            account.to_owned(),
            MediaTicketTarget::Moment {
                post_id: post_id.to_owned(),
                index,
                variant,
            },
            ticket,
        ));
    }

    if segments.len() == 5
        && segments[1] == "favorites"
        && segments[3] == "channels"
        && segments[4] == "content"
    {
        let raw_id = segments[2];
        let favorite_id: u32 = raw_id
            .parse::<u32>()
            .ok()
            .filter(|id| *id != 0 && id.to_string() == raw_id)?;
        let (ticket, variant) = parse_variant_ticket_query(query)?;
        return Some((
            account.to_owned(),
            MediaTicketTarget::FavoriteChannels {
                favorite_id,
                variant,
            },
            ticket,
        ));
    }

    None
}

/// Deserialize an optional boolean query parameter accepting `true`, `false`, `1`, or `0`.
pub(crate) fn deserialize_optional_query_bool<'de, D>(
    deserializer: D,
) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = Option<bool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a boolean or one of \"true\", \"false\", \"1\", \"0\"")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }

        fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
            Ok(Some(v))
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            match v {
                "true" | "1" => Ok(Some(true)),
                "false" | "0" => Ok(Some(false)),
                _ => Err(E::custom("expected true, false, 1, or 0")),
            }
        }
    }
    deserializer.deserialize_option(Visitor)
}

/// Validate an optional caller-supplied attachment basename (no path separators,
/// traversal, or control characters).
pub(crate) fn validate_download_filename(raw: &str) -> ApiResult<&str> {
    if raw.is_empty()
        || raw.len() > 255
        || raw == "."
        || raw == ".."
        || raw.contains("..")
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '\0'))
    {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    Ok(raw)
}

/// Build a safe default attachment filename from `prefix` and canonical `content_type`.
pub(crate) fn default_download_filename(prefix: &str, content_type: &str) -> String {
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let ext = match media_type.as_str() {
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/heic" => "heic",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "application/pdf" => "pdf",
        _ => "bin",
    };
    format!("{prefix}.{ext}")
}

/// Resolve the `Content-Disposition` header value when `download=true`.
pub(crate) fn download_disposition(
    download: Option<bool>,
    filename: Option<&str>,
    fallback_prefix: &str,
    content_type: &str,
) -> ApiResult<Option<String>> {
    let custom = filename.map(validate_download_filename).transpose()?;
    if download != Some(true) {
        return Ok(None);
    }
    let owned;
    let chosen = match custom {
        Some(name) => name,
        None => {
            owned = default_download_filename(fallback_prefix, content_type);
            &owned
        }
    };
    Ok(Some(crate::downloads::content_disposition_header(chosen)))
}

/// Format a Unix timestamp in whole seconds as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
fn format_unix_rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    // Howard Hinnant's civil-from-days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
#[path = "media_tickets_tests.rs"]
mod tests;
