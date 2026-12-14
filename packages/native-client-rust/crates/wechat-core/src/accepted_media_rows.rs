//! The new profile row for an accepted outgoing send. A photo or video sent
//! in a group of photos and videos is stored the way the official client
//! stores its own: with the group's time, the sort sequence after the
//! previous member's, and `packed_info_data` field 13.
use super::*;
use crate::downloads::{MSG_TYPE_IMAGE, MSG_TYPE_VIDEO};
use wechat_profile::{KeyFile, MediaGroup, ProfileLocation, SourceMessageId, WriteOptions};

/// An accepted send to store as a new row.
pub(super) struct AcceptedRow<'a> {
    pub(super) destination: &'a str,
    pub(super) server_message_id: &'a str,
    pub(super) message_type: u32,
    pub(super) local_type: u64,
    pub(super) content: &'a str,
    pub(super) time: i64,
    pub(super) outgoing_source: Option<&'a str>,
}

/// Verify an already-projected row matches the accepted outgoing send unless a recall marker
/// already supersedes its content.
pub(super) fn verify_existing_accepted_row(
    existing: &wechat_profile::Message,
    own: &str,
    row: &AcceptedRow<'_>,
    has_recall_marker: bool,
) -> Result<()> {
    if has_recall_marker {
        return Ok(());
    }
    let sender = existing.sender.as_deref().or(Some(own));
    let content_matches = existing.content.text.as_deref() == Some(row.content)
        || existing.content.text.as_deref().is_some_and(|stored| {
            crate::contact_cards::contact_card_echo_matches(
                i64::from(row.message_type),
                row.destination,
                sender,
                stored,
                Some(own),
                row.content,
            ) || (row.message_type == 48
                && crate::runtime::forwards::location_echo_matches(
                    row.destination,
                    sender,
                    stored,
                    Some(own),
                    row.content,
                ))
                || (row.message_type == 49
                    && crate::runtime::forwards::app_msg_echo_matches(
                        row.destination,
                        sender,
                        stored,
                        Some(own),
                        row.content,
                    ))
        });
    if existing.local_type != row.local_type.to_string()
        || existing.sender.as_deref() != Some(own)
        || !content_matches
        || row.outgoing_source.is_some_and(|source| {
            crate::mentions(existing.source.text.as_deref(), Some(own))
                != crate::mentions(Some(source), Some(own))
        })
    {
        bail!(codes::ACCEPTED_MEDIA_IDENTITY_CONFLICT)
    }
    Ok(())
}

/// Store `row` sent by `own`. A photo or video whose XML names a group is
/// placed in the group and marked as a member.
pub(super) fn insert_accepted_row(
    (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
    own: &str,
    row: &AcceptedRow<'_>,
) -> Result<SourceMessageId> {
    let group = [MSG_TYPE_IMAGE, MSG_TYPE_VIDEO]
        .contains(&i64::from(row.message_type))
        .then(|| MediaGroup::parse(row.content))
        .flatten();
    let (time, sort) = if let Some(group) = &group {
        let placement = wechat_profile::apply_media_group_placement(
            location,
            keys,
            row.destination,
            row.server_message_id,
            group,
            row.time,
            chrono::Utc::now().timestamp(),
            options,
        )?;
        (placement.create_time, placement.sort_seq)
    } else {
        let sort = wechat_profile::choose_message_sort_sequence(
            location,
            keys,
            row.destination,
            row.server_message_id,
            row.time,
            options,
        )?;
        (row.time, sort)
    };
    let video = i64::from(row.message_type) == MSG_TYPE_VIDEO;
    let mut fields = RawFields::new();
    for (k, n) in [
        ("local_type", row.local_type as i64),
        ("sort_seq", sort),
        ("create_time", time),
        ("status", 2),
        ("upload_status", if video { 3 } else { 0 }),
        ("download_status", 0),
        ("server_seq", 0),
        ("origin_source", 1),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", if video { 4 } else { 0 }),
    ] {
        fields.insert(k.into(), SqlValue::Integer(n.to_string()));
    }
    let local_source = row
        .outgoing_source
        .unwrap_or("<msgsource><alnode><fr>1</fr></alnode></msgsource>")
        .as_bytes();
    fields.insert(
        "message_content".into(),
        wechat_profile::compressed_profile_field(row.content.as_bytes())?,
    );
    fields.insert(
        "source".into(),
        if video {
            wechat_profile::compressed_profile_field(local_source)?
        } else {
            SqlValue::Text(std::str::from_utf8(local_source)?.into())
        },
    );
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    Ok(wechat_profile::apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: row.destination.into(),
            sender: own.into(),
            from: own.into(),
            to: row.destination.into(),
            server_message_id: row.server_message_id.into(),
            fields,
            packed_other_fields: group
                .map(|_| MediaGroup::packed_field(false).to_vec())
                .unwrap_or_default(),
        },
        options,
    )?
    .source_id)
}
