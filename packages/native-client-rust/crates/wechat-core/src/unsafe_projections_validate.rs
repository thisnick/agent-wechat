//! Input validation, content normalization, payload hashing, and official-profile
//! row field construction for opt-in unsafe local message projections.

use super::*;
use crate::unsafe_projections_types::{
    is_group_chat_id, sha256_hex, validate_identity_field, validate_server_id,
    validate_source_push_id, UnsafeMessageProjectionRequest,
    ALLOWED_UNSAFE_PROJECTION_MESSAGE_TYPES, MAX_UNSAFE_PROJECTION_CONTENT_BYTES,
    MAX_UNSAFE_PROJECTION_SOURCE_BYTES, MAX_UNSAFE_PROJECTION_SUMMARY_BYTES,
};
use anyhow::ensure;
use sha2::{Digest, Sha256};
use wechat_error::codes;
use wechat_profile::{RawFields, SqlValue};

pub(super) struct ValidatedProjection {
    pub(super) thread_id: String,
    pub(super) direction: crate::MessageDirection,
    pub(super) sender: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) message_type: u32,
    pub(super) local_type: u64,
    pub(super) server_id: String,
    pub(super) create_time: i64,
    pub(super) stored_content: String,
    pub(super) summary: String,
    pub(super) source: String,
    pub(super) source_push_id: Option<String>,
    pub(super) content_sha256: String,
    pub(super) source_sha256: String,
    pub(super) payload_hash: String,
}

fn projection_payload_hash(v: &ValidatedProjection) -> String {
    let mut h = Sha256::new();
    for part in [
        v.thread_id.as_bytes(),
        match v.direction {
            crate::MessageDirection::Incoming => b"incoming".as_slice(),
            crate::MessageDirection::Outgoing => b"outgoing".as_slice(),
        },
        v.sender.as_bytes(),
        &v.local_type.to_le_bytes(),
        v.server_id.as_bytes(),
        &v.create_time.to_le_bytes(),
        v.stored_content.as_bytes(),
        v.summary.as_bytes(),
        v.source.as_bytes(),
    ] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    format!("{:x}", h.finalize())
}

pub(super) fn validate_projection_input(
    input: &UnsafeMessageProjectionRequest,
    own_username: &str,
) -> Result<ValidatedProjection> {
    validate_identity_field(&input.thread_id)?;
    validate_identity_field(own_username)?;
    validate_server_id(&input.server_id)?;
    ensure!(
        input.create_time > 0
            && ALLOWED_UNSAFE_PROJECTION_MESSAGE_TYPES.contains(&input.message_type)
            && !input.content.is_empty()
            && input.content.len() <= MAX_UNSAFE_PROJECTION_CONTENT_BYTES
            && !input.content.contains('\0')
            && input.summary.len() <= MAX_UNSAFE_PROJECTION_SUMMARY_BYTES
            && !input.summary.contains('\0'),
        codes::INVALID_UNSAFE_PROJECTION
    );
    let source = input.source.as_deref().unwrap_or_default();
    ensure!(
        source.len() <= MAX_UNSAFE_PROJECTION_SOURCE_BYTES && !source.contains('\0'),
        codes::INVALID_UNSAFE_PROJECTION
    );
    if let Some(push_id) = input.source_push_id.as_deref() {
        validate_source_push_id(push_id)?;
    }

    let outgoing = input.direction == crate::MessageDirection::Outgoing;
    let group = is_group_chat_id(&input.thread_id);
    let (subtype, xml_title) = resolve_app_metadata(input, group, outgoing)?;
    let local_type = (u64::from(subtype) << 32) | u64::from(input.message_type);
    let is_pat = local_type == wechat_profile::PAT_LOCAL_TYPE;

    let (sender, from, to, stored_content, body) =
        resolve_identities_and_content(input, own_username, group, outgoing, is_pat)?;

    if unsafe_pushes::is_call_signaling_xml(&input.content)
        || unsafe_pushes::is_call_signaling_xml(&body)
        || unsafe_pushes::is_call_signaling_xml(source)
    {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }

    let location = if input.message_type == 48 {
        Some(crate::locations::parse(&body).context(codes::INVALID_UNSAFE_PROJECTION)?)
    } else {
        None
    };
    let summary = if !input.summary.is_empty() {
        input.summary.clone()
    } else {
        default_summary(
            input.message_type,
            &body,
            xml_title,
            location.as_ref(),
            own_username,
        )
    };
    let content_sha256 = sha256_hex(stored_content.as_bytes());
    let source_sha256 = sha256_hex(source.as_bytes());
    let mut validated = ValidatedProjection {
        thread_id: input.thread_id.clone(),
        direction: input.direction,
        sender,
        from,
        to,
        message_type: input.message_type,
        local_type,
        server_id: input.server_id.clone(),
        create_time: input.create_time,
        stored_content,
        summary,
        source: source.to_owned(),
        source_push_id: input.source_push_id.clone(),
        content_sha256,
        source_sha256,
        payload_hash: String::new(),
    };
    validated.payload_hash = projection_payload_hash(&validated);
    Ok(validated)
}

fn resolve_app_metadata(
    input: &UnsafeMessageProjectionRequest,
    group: bool,
    outgoing: bool,
) -> Result<(u32, Option<String>)> {
    if input.message_type != 49 {
        return Ok((0, None));
    }
    let candidate = if group && !outgoing {
        if let Some(given) = input.sender_id.as_deref().filter(|s| !s.is_empty()) {
            let prefix = format!("{given}:\n");
            input
                .content
                .strip_prefix(&prefix)
                .unwrap_or(input.content.as_str())
        } else {
            input.content.as_str()
        }
    } else {
        input.content.as_str()
    };
    sync_projection::app_fields(candidate.trim().as_bytes())
        .map_err(|_| anyhow::anyhow!(codes::INVALID_UNSAFE_PROJECTION))
}

fn resolve_identities_and_content(
    input: &UnsafeMessageProjectionRequest,
    own_username: &str,
    group: bool,
    outgoing: bool,
    is_pat: bool,
) -> Result<(String, String, String, String, String)> {
    if is_pat {
        return resolve_pat_identities_and_content(input, own_username, group, outgoing);
    }
    if input.message_type == crate::system_notices::STORED_TYPE as u32 {
        if let Some(given) = input.sender_id.as_deref().filter(|s| !s.is_empty()) {
            validate_identity_field(given)?;
        }
        let (from, to) = if outgoing {
            (own_username.to_owned(), input.thread_id.clone())
        } else {
            (input.thread_id.clone(), own_username.to_owned())
        };
        return Ok((
            String::new(),
            from,
            to,
            input.content.clone(),
            input.content.clone(),
        ));
    }
    let sender = if outgoing {
        if let Some(given) = input.sender_id.as_deref() {
            validate_identity_field(given)?;
            ensure!(given == own_username, codes::INVALID_UNSAFE_PROJECTION);
        }
        own_username.to_owned()
    } else if group && input.message_type != 10000 {
        let given = input
            .sender_id
            .as_deref()
            .context(codes::INVALID_UNSAFE_PROJECTION)?;
        validate_identity_field(given)?;
        ensure!(
            !is_group_chat_id(given) && given != own_username,
            codes::INVALID_UNSAFE_PROJECTION
        );
        given.to_owned()
    } else {
        let given = input
            .sender_id
            .as_deref()
            .unwrap_or(input.thread_id.as_str());
        validate_identity_field(given)?;
        if input.message_type != 10000 && input.thread_id != own_username {
            ensure!(given != own_username, codes::INVALID_UNSAFE_PROJECTION);
        }
        given.to_owned()
    };

    let (from, to) = if outgoing {
        (own_username.to_owned(), input.thread_id.clone())
    } else {
        (input.thread_id.clone(), own_username.to_owned())
    };

    let (stored_content, body) = if group && !outgoing && input.message_type != 10000 {
        let prefix = format!("{sender}:\n");
        if let Some(stripped) = input.content.strip_prefix(&prefix) {
            ensure!(!stripped.is_empty(), codes::INVALID_UNSAFE_PROJECTION);
            (input.content.clone(), stripped.to_owned())
        } else {
            let wrapped = format!("{prefix}{}", input.content);
            ensure!(
                wrapped.len() <= MAX_UNSAFE_PROJECTION_CONTENT_BYTES,
                codes::INVALID_UNSAFE_PROJECTION
            );
            (wrapped, input.content.clone())
        }
    } else {
        (input.content.clone(), input.content.clone())
    };
    Ok((sender, from, to, stored_content, body))
}

fn resolve_pat_identities_and_content(
    input: &UnsafeMessageProjectionRequest,
    own_username: &str,
    group: bool,
    outgoing: bool,
) -> Result<(String, String, String, String, String)> {
    if outgoing {
        if let Some(given) = input.sender_id.as_deref() {
            validate_identity_field(given)?;
            ensure!(given == own_username, codes::INVALID_UNSAFE_PROJECTION);
        }
        return Ok((
            own_username.to_owned(),
            own_username.to_owned(),
            input.thread_id.clone(),
            input.content.clone(),
            input.content.clone(),
        ));
    }
    if group {
        // Group pat rows carry no `sender:\n` prefix, store empty `real_sender_id`,
        // and use the room as both packed endpoints.
        let content = if let Some(given) = input.sender_id.as_deref().filter(|s| !s.is_empty()) {
            validate_identity_field(given)?;
            ensure!(!is_group_chat_id(given), codes::INVALID_UNSAFE_PROJECTION);
            let prefix = format!("{given}:\n");
            let stripped = input
                .content
                .strip_prefix(&prefix)
                .unwrap_or(input.content.as_str());
            ensure!(!stripped.is_empty(), codes::INVALID_UNSAFE_PROJECTION);
            stripped.to_owned()
        } else {
            input.content.clone()
        };
        return Ok((
            String::new(),
            input.thread_id.clone(),
            input.thread_id.clone(),
            content.clone(),
            content,
        ));
    }
    let given = input
        .sender_id
        .as_deref()
        .unwrap_or(input.thread_id.as_str());
    validate_identity_field(given)?;
    if input.thread_id != own_username {
        ensure!(given != own_username, codes::INVALID_UNSAFE_PROJECTION);
    }
    Ok((
        given.to_owned(),
        input.thread_id.clone(),
        own_username.to_owned(),
        input.content.clone(),
        input.content.clone(),
    ))
}

fn default_summary(
    message_type: u32,
    body: &str,
    xml_title: Option<String>,
    location: Option<&crate::LocationCard>,
    own_username: &str,
) -> String {
    match message_type {
        1 => body.to_owned(),
        10000 => crate::system_notices::stored_notice(body, Some(own_username))
            .unwrap_or_else(|| body.to_owned()),
        42 | 66 | 67 => {
            crate::contact_cards::session_summary_for_card(i64::from(message_type), body)
        }
        48 => location
            .map(crate::forwards::location_session_summary)
            .unwrap_or_default(),
        49 => xml_title.unwrap_or_default(),
        _ => String::new(),
    }
}

/// Official `origin_source` stored for a projected message row.
pub(super) fn expected_origin_source(
    direction: crate::MessageDirection,
    message_type: u32,
    local_type: u64,
) -> i64 {
    if local_type == wechat_profile::PAT_LOCAL_TYPE {
        0
    } else if message_type == 10000 {
        2
    } else if direction == crate::MessageDirection::Outgoing {
        1
    } else {
        2
    }
}

fn base64_decoded_len(encoded: &str) -> usize {
    let pad = encoded.bytes().rev().take_while(|&b| b == b'=').count();
    (encoded.len() / 4).saturating_mul(3).saturating_sub(pad)
}

/// Encode a compressible text column matching WCDB's write policy: empty text
/// and frames not strictly smaller than the original stay uncompressed (`0`).
fn encode_wcdb_text_column(text: &str, try_compress: bool) -> Result<(SqlValue, i64)> {
    if !try_compress || text.is_empty() {
        return Ok((SqlValue::Text(text.to_owned()), 0));
    }
    let blob = wechat_profile::compressed_profile_field(text.as_bytes())?;
    let smaller =
        matches!(&blob, SqlValue::Blob(encoded) if base64_decoded_len(encoded) < text.len());
    if smaller {
        Ok((blob, 4))
    } else {
        Ok((SqlValue::Text(text.to_owned()), 0))
    }
}

pub(super) fn build_stored_fields(
    validated: &ValidatedProjection,
    sort_seq: i64,
) -> Result<RawFields> {
    let outgoing = validated.direction == crate::MessageDirection::Outgoing;
    let is_pat = validated.local_type == wechat_profile::PAT_LOCAL_TYPE;
    let status = if validated.message_type == 10000 || (is_pat && outgoing) {
        4
    } else if outgoing {
        2
    } else {
        3
    };
    let upload_status = if outgoing && validated.message_type == 43 {
        3
    } else {
        0
    };
    let origin_source = expected_origin_source(
        validated.direction,
        validated.message_type,
        validated.local_type,
    );
    let plain_content = validated.message_type == 1 || validated.message_type >= 10000;
    let (content_value, content_ct) =
        encode_wcdb_text_column(&validated.stored_content, !plain_content)?;
    let (source_value, source_ct) = encode_wcdb_text_column(&validated.source, true)?;
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", validated.local_type as i64),
        ("sort_seq", sort_seq),
        ("create_time", validated.create_time),
        ("status", status),
        ("upload_status", upload_status),
        ("download_status", 0),
        ("server_seq", 0),
        ("origin_source", origin_source),
        ("WCDB_CT_message_content", content_ct),
        ("WCDB_CT_source", source_ct),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert("message_content".into(), content_value);
    fields.insert("source".into(), source_value);
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    Ok(fields)
}

#[cfg(test)]
#[path = "unsafe_projections_fields_tests.rs"]
mod fields_tests;
