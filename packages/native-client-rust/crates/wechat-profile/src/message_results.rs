//! What the official client saves with a message in `packed_info_data`: the
//! transcript of a voice note (field 5) and a translation (field 6).
//!
//! The column holds other fields too, such as the endpoints and the group a
//! photo belongs to. A change here replaces only the values it names and keeps
//! every other byte, including fields this build doesn't know.
use crate::{
    projection::{ownership, proto_chunks, var_out, MAX_PROTO_BYTES},
    reader::shard,
    schema::{message_table, quote_identifier},
    writer::open_write,
    KeyFile, Message, ProfileError, ProfileLocation, Result, SourceMessageId, WriteOptions,
};
use rusqlite::{types::Value, OptionalExtension, TransactionBehavior};

/// The field of `packed_info_data` that holds a transcript.
const TRANSCRIPT: u64 = 5;
const TRANSCRIPT_STATUS: u64 = 1;
const TRANSCRIPT_TEXT: u64 = 2;
const STATUS_DONE: u64 = 2;
const STATUS_FAILED: u64 = 3;

/// The field of `packed_info_data` that holds a translation.
const TRANSLATION: u64 = 6;
const TRANSLATION_FLAGS: u64 = 1;
const TRANSLATION_TEXT: u64 = 3;
const TRANSLATION_LANGUAGE: u64 = 5;
/// The flag that says a translation was asked for.
const FLAG_ATTEMPTED: u64 = 1;

const RECALLED: i64 = 10_000;

/// The transcript saved with a voice message.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SavedTranscript {
    /// The text of the note.
    Done(String),
    /// The last attempt gave no text: it failed, or there was no speech.
    Failed,
}

/// The translation saved with a message.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedTranslation {
    /// The translated text.
    pub text: String,
    /// Language of the text, as WeChat names it. Empty when the row doesn't say.
    pub language: String,
}

/// A change of what is saved with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageResult<'a> {
    /// Save the text of a voice note.
    Transcript(&'a str),
    /// Save that a voice note gave no text. Text saved earlier stays.
    TranscriptFailed,
    /// Save a translation in place of the one the message has.
    Translation {
        /// The translated text.
        text: &'a str,
        /// Language of the text, as WeChat names it.
        language: &'a str,
    },
    /// Save that a translation was asked for and gave none. One saved earlier stays.
    TranslationFailed,
    /// Empty the saved translation. Its language and the mark that one was
    /// asked for stay, as when it is cancelled in the official client.
    TranslationCleared,
}

/// The value of an embedded message field. Its parts are joined when it is
/// written more than once, which is how protobuf merges them.
pub(crate) fn embedded(data: &[u8], field: u64) -> Result<Vec<u8>> {
    let mut value = Vec::new();
    for chunk in proto_chunks(data)? {
        if chunk.field == field {
            if chunk.wire != 2 {
                return Err(ProfileError::InvalidMetadata);
            }
            value.extend_from_slice(chunk.value);
        }
    }
    Ok(value)
}

fn number(data: &[u8], field: u64) -> Result<u64> {
    let mut number = 0;
    for chunk in proto_chunks(data)? {
        if chunk.field == field {
            if chunk.wire != 0 {
                return Err(ProfileError::InvalidMetadata);
            }
            number = crate::projection::proto_var(chunk.value, &mut 0)?;
        }
    }
    Ok(number)
}

fn text(data: &[u8], field: u64) -> Result<String> {
    let mut text = String::new();
    for chunk in proto_chunks(data)? {
        if chunk.field == field {
            let value = (chunk.wire == 2).then(|| std::str::from_utf8(chunk.value).ok());
            text = value.flatten().ok_or(ProfileError::InvalidMetadata)?.into();
        }
    }
    Ok(text)
}

pub(crate) fn number_field(field: u64, value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    var_out(field << 3, &mut out);
    var_out(value, &mut out);
    out
}

pub(crate) fn bytes_field(field: u64, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    var_out(field << 3 | 2, &mut out);
    var_out(value.len() as u64, &mut out);
    out.extend_from_slice(value);
    out
}

/// Put the encoded `replacement` of `field` where the field was, or in field
/// order when it is new. Every other byte is copied.
pub(crate) fn replace(data: &[u8], field: u64, replacement: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() + replacement.len());
    let chunks = proto_chunks(data)?;
    let known = chunks.iter().any(|chunk| chunk.field == field);
    let mut placed = false;
    for chunk in chunks {
        let here = if known {
            chunk.field == field
        } else {
            chunk.field > field
        };
        if here && !placed {
            out.extend_from_slice(replacement);
            placed = true;
        }
        if chunk.field != field {
            out.extend_from_slice(chunk.raw);
        }
    }
    if !placed {
        out.extend_from_slice(replacement);
    }
    Ok(out)
}

fn transcript(packed: &[u8]) -> Result<Option<SavedTranscript>> {
    let saved = embedded(packed, TRANSCRIPT)?;
    let text = text(&saved, TRANSCRIPT_TEXT)?;
    // Like the official client, show a text whatever the status says.
    if !text.is_empty() {
        return Ok(Some(SavedTranscript::Done(text)));
    }
    let failed = number(&saved, TRANSCRIPT_STATUS)? == STATUS_FAILED;
    Ok(failed.then_some(SavedTranscript::Failed))
}

fn translation(packed: &[u8]) -> Result<Option<SavedTranslation>> {
    let saved = embedded(packed, TRANSLATION)?;
    let text_value = text(&saved, TRANSLATION_TEXT)?;
    let language = text(&saved, TRANSLATION_LANGUAGE)?;
    Ok((!text_value.is_empty()).then_some(SavedTranslation {
        text: text_value,
        language,
    }))
}

/// The column with `result` saved in it.
fn updated(packed: &[u8], result: MessageResult<'_>) -> Result<Vec<u8>> {
    let field = match result {
        MessageResult::Transcript(_) | MessageResult::TranscriptFailed => TRANSCRIPT,
        _ => TRANSLATION,
    };
    let mut saved = embedded(packed, field)?;
    let set = |saved: &mut Vec<u8>, field: u64, encoded: Vec<u8>| -> Result<()> {
        *saved = replace(saved, field, &encoded)?;
        Ok(())
    };
    let set_status = |saved: &mut Vec<u8>, status: u64, text: &str| -> Result<()> {
        let status = number_field(TRANSCRIPT_STATUS, status);
        set(saved, TRANSCRIPT_STATUS, status)?;
        set(
            saved,
            TRANSCRIPT_TEXT,
            bytes_field(TRANSCRIPT_TEXT, text.as_bytes()),
        )
    };
    let set_translated = |saved: &mut Vec<u8>, text: &str| {
        set(
            saved,
            TRANSLATION_TEXT,
            bytes_field(TRANSLATION_TEXT, text.as_bytes()),
        )
    };
    let attempted = |saved: &mut Vec<u8>| -> Result<()> {
        let flags = number(saved, TRANSLATION_FLAGS)? | FLAG_ATTEMPTED;
        set(
            saved,
            TRANSLATION_FLAGS,
            number_field(TRANSLATION_FLAGS, flags),
        )
    };
    match result {
        MessageResult::Transcript("") | MessageResult::Translation { text: "", .. } => {
            return Err(ProfileError::InvalidMetadata);
        }
        MessageResult::Transcript(text) => set_status(&mut saved, STATUS_DONE, text)?,
        MessageResult::TranscriptFailed => {
            if !text(&saved, TRANSCRIPT_TEXT)?.is_empty() {
                return Ok(packed.to_vec());
            }
            set_status(&mut saved, STATUS_FAILED, "")?;
        }
        MessageResult::Translation { text, language } => {
            attempted(&mut saved)?;
            set_translated(&mut saved, text)?;
            set(
                &mut saved,
                TRANSLATION_LANGUAGE,
                bytes_field(TRANSLATION_LANGUAGE, language.as_bytes()),
            )?;
        }
        MessageResult::TranslationFailed => attempted(&mut saved)?,
        MessageResult::TranslationCleared => {
            if text(&saved, TRANSLATION_TEXT)?.is_empty() {
                return Ok(packed.to_vec());
            }
            set_translated(&mut saved, "")?;
        }
    }
    let changed = replace(packed, field, &bytes_field(field, &saved))?;
    // A longer column couldn't be read again.
    if changed.len() > MAX_PROTO_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(changed)
}

/// The column's bytes. SQLite can hold them as text too.
pub(crate) fn packed_bytes(column: Value) -> Option<Vec<u8>> {
    match column {
        Value::Null => Some(Vec::new()),
        Value::Blob(bytes) => Some(bytes),
        Value::Text(text) => Some(text.into_bytes()),
        _ => None,
    }
}

/// The column without a transcript, translation or safety check, for a
/// recalled message.
pub(crate) fn without_results(packed: &[u8]) -> Result<Vec<u8>> {
    let without_transcript = replace(packed, TRANSCRIPT, &[])?;
    let without_translation = replace(&without_transcript, TRANSLATION, &[])?;
    replace(&without_translation, crate::message_security::SECURITY, &[])
}

impl Message {
    /// The transcript saved with this message, by the official client or by
    /// [`apply_message_result`]. `None` when there is none or it can't be read.
    pub fn saved_transcript(&self) -> Option<SavedTranscript> {
        let packed = crate::media_groups::packed_info(&self.raw_fields)?;
        transcript(&packed).ok().flatten()
    }

    /// The translation saved with this message, by the official client or by
    /// [`apply_message_result`]. `None` when there is none, it was cancelled
    /// or it can't be read.
    pub fn saved_translation(&self) -> Option<SavedTranslation> {
        let packed = crate::media_groups::packed_info(&self.raw_fields)?;
        translation(&packed).ok().flatten()
    }
}

/// Save a transcript or translation with the message `source`, as the official
/// client does.
///
/// Changes only `packed_info_data` of that row, in one transaction that reads
/// the column again first, so what another writer saved in it meanwhile is
/// kept. Applying the same result again changes nothing. Returns `false`, and
/// writes nothing, when the row is gone or holds a system or recall notice.
pub fn apply_message_result(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    result: MessageResult<'_>,
    options: &WriteOptions,
) -> Result<bool> {
    let outcome = change_packed_info_with(
        location,
        keys,
        source,
        options,
        |packed| updated(packed, result),
        |_| Ok(()),
    )?;
    Ok(outcome.is_some())
}

/// What [`change_packed_info_with`] observed and wrote for an eligible message row.
pub(crate) struct PackedInfoUpdate {
    pub(crate) local_id: i64,
    pub(crate) create_time: Option<i64>,
    pub(crate) server_id: Option<i64>,
    pub(crate) wrote: bool,
    pub(crate) packed: Vec<u8>,
}

/// Replace `packed_info_data` of the message `source` with what `change` makes
/// of it, running `before_commit` while the message transaction is still open
/// so secondary-database validation can abort before anything commits. Returns
/// `None`, and writes nothing, when the row is gone or holds a system or recall
/// notice.
pub(crate) fn change_packed_info_with<T>(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    options: &WriteOptions,
    change: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
    before_commit: impl FnOnce(&PackedInfoUpdate) -> Result<T>,
) -> Result<Option<(PackedInfoUpdate, T)>> {
    ownership(location, keys, options)?;
    let local = source.local_id.parse::<i64>().ok();
    let Some(local) = local.filter(|id| *id > 0 && id.to_string() == source.local_id) else {
        return Err(ProfileError::InvalidQuery);
    };
    if !message_table(&source.table) || !shard(&source.database) {
        return Err(ProfileError::InvalidQuery);
    }
    let mut messages = open_write(location, &source.database, keys, options.allow_plaintext)?;
    crate::writer::exact_columns(
        &messages,
        &source.database,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let table = quote_identifier(&source.table);
    let tx = messages.transaction_with_behavior(TransactionBehavior::Immediate)?;
    struct PackedRow {
        local_type: Option<i64>,
        create_time: Option<i64>,
        server_id: Option<i64>,
        packed: Value,
    }
    let row = tx
        .query_row(
            &format!(
                "SELECT local_type,create_time,server_id,packed_info_data \
                 FROM {table} WHERE local_id=?1"
            ),
            [local],
            |row| {
                Ok(PackedRow {
                    local_type: row.get(0)?,
                    create_time: row.get(1)?,
                    server_id: row.get(2)?,
                    packed: row.get(3)?,
                })
            },
        )
        .optional()?;
    let Some(PackedRow {
        local_type,
        create_time,
        server_id,
        packed,
    }) = row
    else {
        return Ok(None);
    };
    if matches!(local_type, Some(kind) if (kind & 0xffff_ffff) >= RECALLED) {
        return Ok(None);
    }
    let packed = packed_bytes(packed).ok_or(ProfileError::InvalidMetadata)?;
    let changed = change(&packed)?;
    let wrote = changed != packed;
    let outcome = PackedInfoUpdate {
        local_id: local,
        create_time,
        server_id,
        wrote,
        packed: changed,
    };
    let prepared = before_commit(&outcome)?;
    if outcome.wrote {
        tx.execute(
            &format!("UPDATE {table} SET packed_info_data=?2 WHERE local_id=?1"),
            rusqlite::params![local, outcome.packed],
        )?;
        tx.commit()?;
    }
    Ok(Some((outcome, prepared)))
}

#[cfg(test)]
#[path = "message_results_tests.rs"]
mod tests;
