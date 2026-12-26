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

    if unsafe_pushes::is_call_signaling_xml(&input.content)
        || unsafe_pushes::is_call_signaling_xml(&body)
        || unsafe_pushes::is_call_signaling_xml(source)
    {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }

    if input.message_type == 48 && crate::locations::parse(&body).is_none() {
        bail!(codes::INVALID_UNSAFE_PROJECTION);
    }
    let (subtype, xml_title) = if input.message_type == 49 {
        sync_projection::app_fields(body.as_bytes())
            .map_err(|_| anyhow::anyhow!(codes::INVALID_UNSAFE_PROJECTION))?
    } else {
        (0, None)
    };
    let local_type = (u64::from(subtype) << 32) | u64::from(input.message_type);
    let summary = if !input.summary.is_empty() {
        input.summary.clone()
    } else {
        default_summary(input.message_type, &body, xml_title)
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

fn default_summary(message_type: u32, body: &str, xml_title: Option<String>) -> String {
    match message_type {
        1 | 10000 => body.to_owned(),
        42 | 66 | 67 => {
            crate::contact_cards::session_summary_for_card(i64::from(message_type), body)
        }
        49 => xml_title.unwrap_or_default(),
        _ => String::new(),
    }
}

pub(super) fn build_stored_fields(
    validated: &ValidatedProjection,
    sort_seq: i64,
) -> Result<RawFields> {
    let outgoing = validated.direction == crate::MessageDirection::Outgoing;
    let status = if validated.message_type == 10000 {
        4
    } else if outgoing {
        2
    } else {
        3
    };
    let origin_source = if outgoing { 1 } else { 2 };
    let plain_content = validated.message_type == 1 || validated.message_type >= 10000;
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", validated.local_type as i64),
        ("sort_seq", sort_seq),
        ("create_time", validated.create_time),
        ("status", status),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 0),
        ("origin_source", origin_source),
        ("WCDB_CT_message_content", if plain_content { 0 } else { 4 }),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert(
        "message_content".into(),
        if plain_content {
            SqlValue::Text(validated.stored_content.clone())
        } else {
            wechat_profile::compressed_profile_field(validated.stored_content.as_bytes())?
        },
    );
    fields.insert(
        "source".into(),
        wechat_profile::compressed_profile_field(validated.source.as_bytes())?,
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    Ok(fields)
}
