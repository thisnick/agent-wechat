//! Narrow self-contact writer for projecting `getprofile` and NewSync (`1`, `35`,
//! `44`) own-profile updates into the official `contact/contact.db` and
//! `head_image/head_image.db` databases while preserving unrelated columns and
//! `extra_buffer` fields verbatim.
use crate::known_tables::check_known_table;
use crate::projection::{
    apply_row, checked_identity, identity, map_id, nullable_fields, ownership, proto_chunks,
    var_out,
};
use crate::writer::{find_database, find_database_if_present, open_write};
use crate::{KeyFile, ProfileError, ProfileLocation, RawFields, Result, SqlValue, WriteOptions};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, OptionalExtension};
use sha2::Digest;
use std::collections::BTreeMap;

/// Maximum `extra_buffer` size written to `contact.db`.
const MAX_EXTRA_BYTES: usize = 1024 * 1024;

/// Settled self-profile fields owned by the official `contact.db` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnProfileProjection {
    /// Account's own WeChat username (`wxid_...`).
    pub username: String,
    /// Display nickname (`nick_name` column).
    pub nickname: String,
    /// Custom WeChat ID (`alias` column), empty when unset.
    pub alias: String,
    /// Gender integer (`extra_buffer` field 2): `0` unspecified, `1` male, `2` female.
    pub sex: u32,
    /// Country code or label (`extra_buffer` field 5).
    pub country: String,
    /// Province or state (`extra_buffer` field 6).
    pub province: String,
    /// City (`extra_buffer` field 7).
    pub city: String,
    /// Personal signature / "What's Up" (`extra_buffer` field 4).
    pub signature: String,
    /// Full-size avatar URL (`big_head_url` column).
    pub big_head_url: String,
    /// Small avatar URL (`small_head_url` column).
    pub small_head_url: String,
}

/// Partial update applied to the account's own row in `contact.db`.
///
/// Fields set to `None` leave the existing column or `extra_buffer` field untouched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnProfilePatch {
    /// Account's own WeChat username (`wxid_...`).
    pub username: String,
    /// Display nickname (`nick_name` column) when updated.
    pub nickname: Option<String>,
    /// Custom WeChat ID (`alias` column) when updated.
    pub alias: Option<String>,
    /// Gender integer (`extra_buffer` field 2) when updated.
    pub sex: Option<u32>,
    /// Country code or label (`extra_buffer` field 5) when updated (`Some("")` clears).
    pub country: Option<String>,
    /// Province or state (`extra_buffer` field 6) when updated (`Some("")` clears).
    pub province: Option<String>,
    /// City (`extra_buffer` field 7) when updated (`Some("")` clears).
    pub city: Option<String>,
    /// Personal signature / "What's Up" (`extra_buffer` field 4) when updated (`Some("")` clears).
    pub signature: Option<String>,
    /// Full-size avatar URL (`big_head_url` column) when updated (empty values are ignored).
    pub big_head_url: Option<String>,
    /// Small avatar URL (`small_head_url` column) when updated (empty values are ignored).
    pub small_head_url: Option<String>,
    /// Avatar hash (`head_img_md5` column), persisted when an avatar URL changes
    /// or when creating a new self-contact row.
    pub head_img_md5: Option<String>,
}

/// Outcome of applying an [`OwnProfilePatch`] to `contact.db`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnProfilePatchOutcome {
    /// Whether any column or `extra_buffer` field in `contact.db` changed.
    pub changed: bool,
    /// Whether `big_head_url` or `small_head_url` changed from its stored value.
    pub avatar_url_changed: bool,
}

fn encode_varint_field(number: u32, value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    var_out(u64::from(number) << 3, &mut out);
    var_out(value, &mut out);
    out
}

fn encode_bytes_field(number: u32, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    var_out((u64::from(number) << 3) | 2, &mut out);
    var_out(value.len() as u64, &mut out);
    out.extend_from_slice(value);
    out
}

fn patch_touches_extra(patch: &OwnProfilePatch) -> bool {
    patch.sex.is_some()
        || patch.signature.is_some()
        || patch.country.is_some()
        || patch.province.is_some()
        || patch.city.is_some()
}

fn merge_extra_buffer_patch(saved: &[u8], patch: &OwnProfilePatch) -> Result<Vec<u8>> {
    let mut fields: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    if let Ok(chunks) = proto_chunks(saved) {
        for chunk in chunks {
            if let Ok(number) = u32::try_from(chunk.field) {
                fields
                    .entry(number)
                    .or_default()
                    .extend_from_slice(chunk.raw);
            }
        }
    }
    if let Some(sex) = patch.sex {
        fields.insert(2, encode_varint_field(2, u64::from(sex)));
    }
    for (number, value) in [
        (4u32, patch.signature.as_deref()),
        (5, patch.country.as_deref()),
        (6, patch.province.as_deref()),
        (7, patch.city.as_deref()),
    ] {
        if let Some(text) = value {
            if text.is_empty() {
                fields.remove(&number);
            } else {
                fields.insert(number, encode_bytes_field(number, text.as_bytes()));
            }
        }
    }
    fields
        .entry(10)
        .or_insert_with(|| encode_varint_field(10, u64::from(u32::MAX)));
    let extra: Vec<u8> = fields.into_values().flatten().collect();
    if extra.len() > MAX_EXTRA_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(extra)
}

/// Apply a partial self-profile update to the account's own row in `contact.db`,
/// keeping every omitted column and `extra_buffer` field intact.
///
/// Touches only `contact.db` inside a single SQLite transaction. Callers must
/// hold exclusive ownership (`options.exclusive_ownership_confirmed`) and a
/// durable recovery intent before calling; replaying the same patch is
/// idempotent and reports `changed: false`.
pub fn apply_own_profile_patch(
    location: &ProfileLocation,
    keys: &KeyFile,
    patch: &OwnProfilePatch,
    options: &WriteOptions,
) -> Result<OwnProfilePatchOutcome> {
    ownership(location, keys, options)?;
    identity(&patch.username)?;
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    check_known_table(&connection, "name2id")?;
    check_known_table(&connection, "contact")?;
    let tx = connection.transaction()?;
    let id = map_id(&tx, "name2id", "username", &patch.username)?;
    let exists = checked_identity(&tx, "contact", id, &patch.username)?;
    let (old_big, old_small, saved_extra) = if exists {
        tx.query_row(
            "SELECT COALESCE(big_head_url, ''), \
             COALESCE(small_head_url, ''), extra_buffer FROM contact WHERE id=?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?.unwrap_or_default(),
                ))
            },
        )
        .optional()?
        .unwrap_or_default()
    } else {
        (String::new(), String::new(), Vec::new())
    };

    let next_big = patch.big_head_url.as_deref().filter(|u| !u.is_empty());
    let next_small = patch.small_head_url.as_deref().filter(|u| !u.is_empty());
    let big_changed = next_big.is_some_and(|u| u != old_big);
    let small_changed = next_small.is_some_and(|u| u != old_small);
    let avatar_url_changed = big_changed || small_changed;

    let mut updates = RawFields::new();
    if let Some(nickname) = &patch.nickname {
        updates.insert("nick_name".into(), SqlValue::Text(nickname.clone()));
    }
    if let Some(alias) = &patch.alias {
        updates.insert("alias".into(), SqlValue::Text(alias.clone()));
    }
    if let Some(url) = next_big {
        updates.insert("big_head_url".into(), SqlValue::Text(url.to_owned()));
    }
    if let Some(url) = next_small {
        updates.insert("small_head_url".into(), SqlValue::Text(url.to_owned()));
    }
    if patch_touches_extra(patch) {
        let extra = merge_extra_buffer_patch(&saved_extra, patch)?;
        updates.insert(
            "extra_buffer".into(),
            SqlValue::Blob(STANDARD.encode(extra)),
        );
    }
    if let Some(md5) = patch.head_img_md5.as_deref().filter(|m| !m.is_empty()) {
        if avatar_url_changed || (!exists && !updates.is_empty()) {
            updates.insert("head_img_md5".into(), SqlValue::Text(md5.to_owned()));
        }
    }

    if updates.is_empty() {
        return Ok(OwnProfilePatchOutcome::default());
    }

    let mut fields = if exists {
        RawFields::new()
    } else {
        let mut init = nullable_fields(&tx, &database, "contact", &["id", "username"])?;
        init.insert("local_type".into(), SqlValue::Integer("1".into()));
        init.insert("flag".into(), SqlValue::Integer("1".into()));
        init.insert("delete_flag".into(), SqlValue::Integer("0".into()));
        init
    };
    fields.insert("username".into(), SqlValue::Text(patch.username.clone()));
    fields.extend(updates);
    let changed = apply_row(
        &tx,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &fields,
        true,
    )?;
    tx.commit()?;
    Ok(OwnProfilePatchOutcome {
        changed,
        avatar_url_changed,
    })
}

/// Apply refreshed `getprofile` fields to the account's own row in `contact.db`,
/// keeping every unrelated column and `extra_buffer` field intact. Returns
/// `true` when the stored row changed.
pub fn apply_own_profile_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &OwnProfileProjection,
    options: &WriteOptions,
) -> Result<bool> {
    let outcome = apply_own_profile_patch(
        location,
        keys,
        &OwnProfilePatch {
            username: input.username.clone(),
            nickname: Some(input.nickname.clone()),
            alias: Some(input.alias.clone()),
            sex: Some(input.sex),
            country: Some(input.country.clone()),
            province: Some(input.province.clone()),
            city: Some(input.city.clone()),
            signature: Some(input.signature.clone()),
            big_head_url: (!input.big_head_url.is_empty()).then(|| input.big_head_url.clone()),
            small_head_url: (!input.small_head_url.is_empty())
                .then(|| input.small_head_url.clone()),
            head_img_md5: None,
        },
        options,
    )?;
    Ok(outcome.changed)
}

/// Remove a stale cached avatar row for `username` from `head_image.db` unless
/// its stored source-URL MD5 already matches one of `expected_md5s`
/// (ASCII case-insensitive). Returns `Ok(false)` when `head_image.db` or the
/// row is absent, or when the cached MD5 already matches.
///
/// Touches only `head_image.db` inside a single SQLite transaction. Callers
/// must hold exclusive ownership and a durable recovery intent before calling;
/// replaying after removal is idempotent and returns `Ok(false)`.
pub fn apply_clear_stale_avatar_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    username: &str,
    expected_md5s: &[&str],
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    identity(username)?;
    let Some(db) = find_database_if_present(location, "head_image.db")? else {
        return Ok(false);
    };
    let mut connection = open_write(location, &db, keys, options.allow_plaintext)?;
    check_known_table(&connection, "head_image")?;
    let tx = connection.transaction()?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT COALESCE(md5, '') FROM head_image WHERE username=?1",
            [username],
            |row| row.get(0),
        )
        .optional()?;
    let Some(existing_md5) = existing else {
        return Ok(false);
    };
    if !existing_md5.is_empty()
        && expected_md5s
            .iter()
            .any(|expected| !expected.is_empty() && expected.eq_ignore_ascii_case(&existing_md5))
    {
        return Ok(false);
    }
    let removed = tx.execute("DELETE FROM head_image WHERE username=?1", [username])?;
    tx.commit()?;
    Ok(removed > 0)
}

impl crate::ProfileReader {
    /// Read the cached avatar's source-URL MD5 and image bytes from `head_image.db`
    /// for `username`, returning `(source_md5, CachedBytes)`.
    pub fn avatar_with_md5(&self, username: &str) -> Result<(String, crate::CachedBytes)> {
        if username.is_empty() || username.len() > 4096 || username.contains('\0') {
            return Err(ProfileError::InvalidQuery);
        }
        let rel = self.role("head_image.db", "avatars")?;
        let c = self.snapshot.open(rel)?;
        let (md5, bytes) = c
            .query_row(
                "SELECT COALESCE(md5, ''), image_buffer FROM head_image WHERE username=?1",
                [username],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?
            .ok_or(ProfileError::NotCached)?;
        let (media_type, _, _) = crate::images::validate_image(&bytes)?;
        Ok((
            md5,
            crate::CachedBytes {
                media_type,
                sha256: hex::encode(sha2::Sha256::digest(&bytes)),
                bytes,
                source_database: rel.into(),
                source_table: "head_image".into(),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_png() -> [u8; 69] {
        [
            0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde, 0, 0, 0, 12, b'I', b'D',
            b'A', b'T', 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0, 0, 0x03, 0x01, 0x01, 0x00, 0x18,
            0xdd, 0x8d, 0xb0, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ]
    }

    #[test]
    fn merge_extra_buffer_updates_profile_fields_and_keeps_unknown_fields() {
        // Hand-built extra_buffer carrying unknown field 99 = varint 7 and old signature field 4 = "old".
        let saved = [encode_bytes_field(4, b"old"), encode_varint_field(99, 7)].concat();
        let patch = OwnProfilePatch {
            username: "wxid_self".into(),
            sex: Some(2),
            country: Some("US".into()),
            province: Some("California".into()),
            city: Some("San Francisco".into()),
            signature: Some("Fresh bio".into()),
            ..Default::default()
        };
        let merged = merge_extra_buffer_patch(&saved, &patch).unwrap();
        let chunks = proto_chunks(&merged).unwrap();
        assert!(chunks.iter().any(|c| c.field == 99));
        assert!(chunks.iter().any(|c| c.field == 10));
        let contact = crate::Contact {
            username: "wxid_self".into(),
            local_id: "1".into(),
            label: "New Name".into(),
            nickname: Some("New Name".into()),
            remark: None,
            alias: Some("new_alias".into()),
            local_type: Some(1),
            is_group: false,
            raw_fields: RawFields::from([(
                "extra_buffer".into(),
                SqlValue::Blob(STANDARD.encode(&merged)),
            )]),
        };
        let parsed = crate::contact_profile(&contact).unwrap();
        assert_eq!(parsed.sex, 2);
        assert_eq!(parsed.signature.as_deref(), Some("Fresh bio"));
        assert_eq!(parsed.country.as_deref(), Some("US"));
        assert_eq!(parsed.province.as_deref(), Some("California"));
        assert_eq!(parsed.city.as_deref(), Some("San Francisco"));
        assert!(parsed.rebuilt);
    }

    #[test]
    fn apply_own_profile_projection_round_trips_through_sqlite_contact_db() {
        let dir = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(dir.path().join("account"), &[42; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "own-profile-test".into(),
        };
        let proj = OwnProfileProjection {
            username: "wxid_self".into(),
            nickname: "Alex Morgan".into(),
            alias: "alex_morgan".into(),
            sex: 1,
            country: "US".into(),
            province: "California".into(),
            city: "San Francisco".into(),
            signature: "Calm tools".into(),
            big_head_url: "https://wx.qlogo.cn/self/0".into(),
            small_head_url: "https://wx.qlogo.cn/self/132".into(),
        };

        assert!(apply_own_profile_projection(&location, &keys, &proj, &options).unwrap());
        assert!(!apply_own_profile_projection(&location, &keys, &proj, &options).unwrap());

        let reader = crate::ProfileReader::open(
            location.clone(),
            keys.clone(),
            crate::ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let contact = reader.contact("wxid_self").unwrap();
        assert_eq!(contact.nickname.as_deref(), Some("Alex Morgan"));
        assert_eq!(contact.alias.as_deref(), Some("alex_morgan"));
        assert_eq!(
            contact.raw_fields.get("big_head_url"),
            Some(&SqlValue::Text("https://wx.qlogo.cn/self/0".into()))
        );
        let parsed = crate::contact_profile(&contact).unwrap();
        assert_eq!(parsed.sex, 1);
        assert_eq!(parsed.country.as_deref(), Some("US"));
        assert_eq!(parsed.province.as_deref(), Some("California"));
        assert_eq!(parsed.city.as_deref(), Some("San Francisco"));
        assert_eq!(parsed.signature.as_deref(), Some("Calm tools"));

        let png = test_png();
        crate::apply_avatar_projection(
            &location,
            &keys,
            &crate::AvatarProjection {
                username: "wxid_self",
                source_url_md5: "00112233445566778899aabbccddeeff",
                bytes: &png,
                update_time: 1000,
            },
            &options,
        )
        .unwrap();
        let reader2 = crate::ProfileReader::open(
            location,
            keys,
            crate::ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let (md5, cached) = reader2.avatar_with_md5("wxid_self").unwrap();
        assert_eq!(md5, "00112233445566778899aabbccddeeff");
        assert_eq!(cached.bytes, png);
    }

    #[test]
    fn partial_patch_preserves_omitted_fields_and_flag() {
        let dir = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(dir.path().join("account"), &[99; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "own-profile-patch".into(),
        };
        apply_own_profile_projection(
            &location,
            &keys,
            &OwnProfileProjection {
                username: "wxid_self".into(),
                nickname: "Original".into(),
                alias: "orig_id".into(),
                sex: 1,
                country: "US".into(),
                province: "CA".into(),
                city: "SF".into(),
                signature: "Initial bio".into(),
                big_head_url: "https://wx.qlogo.cn/old/0".into(),
                small_head_url: "https://wx.qlogo.cn/old/132".into(),
            },
            &options,
        )
        .unwrap();

        // Nickname-only patch leaves alias, sex, region, signature and head URLs intact.
        let nick_out = apply_own_profile_patch(
            &location,
            &keys,
            &OwnProfilePatch {
                username: "wxid_self".into(),
                nickname: Some("Renamed".into()),
                ..Default::default()
            },
            &options,
        )
        .unwrap();
        assert!(nick_out.changed);
        assert!(!nick_out.avatar_url_changed);

        // Avatar URL patch updates URL + md5 and reports avatar_url_changed = true.
        let img_out = apply_own_profile_patch(
            &location,
            &keys,
            &OwnProfilePatch {
                username: "wxid_self".into(),
                big_head_url: Some("https://wx.qlogo.cn/new/0".into()),
                small_head_url: Some("https://wx.qlogo.cn/new/132".into()),
                head_img_md5: Some("deadbeef".into()),
                ..Default::default()
            },
            &options,
        )
        .unwrap();
        assert!(img_out.changed);
        assert!(img_out.avatar_url_changed);

        // Repeating the exact same avatar URLs is a no-op and does not report avatar_url_changed.
        let same_out = apply_own_profile_patch(
            &location,
            &keys,
            &OwnProfilePatch {
                username: "wxid_self".into(),
                big_head_url: Some("https://wx.qlogo.cn/new/0".into()),
                small_head_url: Some("https://wx.qlogo.cn/new/132".into()),
                head_img_md5: Some("ignored_without_url_change".into()),
                ..Default::default()
            },
            &options,
        )
        .unwrap();
        assert!(!same_out.changed);
        assert!(!same_out.avatar_url_changed);

        let reader = crate::ProfileReader::open(
            location.clone(),
            keys.clone(),
            crate::ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let contact = reader.contact("wxid_self").unwrap();
        assert_eq!(contact.nickname.as_deref(), Some("Renamed"));
        assert_eq!(contact.alias.as_deref(), Some("orig_id"));
        assert_eq!(
            contact.raw_fields.get("big_head_url"),
            Some(&SqlValue::Text("https://wx.qlogo.cn/new/0".into()))
        );
        assert_eq!(
            contact.raw_fields.get("head_img_md5"),
            Some(&SqlValue::Text("deadbeef".into()))
        );
        let parsed = crate::contact_profile(&contact).unwrap();
        assert_eq!(parsed.sex, 1);
        assert_eq!(parsed.signature.as_deref(), Some("Initial bio"));
        assert_eq!(parsed.country.as_deref(), Some("US"));

        // Existing self row with flag = 0 keeps flag = 0 when patched.
        let db = find_database(&location, "contact.db").unwrap();
        let conn = open_write(&location, &db, &keys, false).unwrap();
        conn.execute(
            "UPDATE contact SET flag = 0 WHERE username = 'wxid_self'",
            [],
        )
        .unwrap();
        drop(conn);
        let flag_out = apply_own_profile_patch(
            &location,
            &keys,
            &OwnProfilePatch {
                username: "wxid_self".into(),
                nickname: Some("Flag Kept".into()),
                ..Default::default()
            },
            &options,
        )
        .unwrap();
        assert!(flag_out.changed);
        let reader_flag = crate::ProfileReader::open(
            location,
            keys,
            crate::ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        let contact_flag = reader_flag.contact("wxid_self").unwrap();
        assert_eq!(contact_flag.nickname.as_deref(), Some("Flag Kept"));
        assert_eq!(
            contact_flag.raw_fields.get("flag"),
            Some(&SqlValue::Integer("0".into()))
        );
    }

    #[test]
    fn apply_clear_stale_avatar_projection_evicts_mismatched_and_handles_missing_db() {
        let dir = tempfile::tempdir().unwrap();
        let (location, keys, _) =
            crate::initialize_profile(dir.path().join("account"), &[99; 32]).unwrap();
        let options = WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "own-profile-avatar-clear".into(),
        };
        let png = test_png();
        crate::apply_avatar_projection(
            &location,
            &keys,
            &crate::AvatarProjection {
                username: "wxid_self",
                source_url_md5: "11111111111111111111111111111111",
                bytes: &png,
                update_time: 1000,
            },
            &options,
        )
        .unwrap();
        assert!(!apply_clear_stale_avatar_projection(
            &location,
            &keys,
            "wxid_self",
            &["11111111111111111111111111111111"],
            &options,
        )
        .unwrap());
        // Uppercase MD5 still matches case-insensitively.
        assert!(!apply_clear_stale_avatar_projection(
            &location,
            &keys,
            "wxid_self",
            &["11111111111111111111111111111111".to_uppercase().as_str()],
            &options,
        )
        .unwrap());
        assert!(apply_clear_stale_avatar_projection(
            &location,
            &keys,
            "wxid_self",
            &["22222222222222222222222222222222"],
            &options,
        )
        .unwrap());
        assert!(!apply_clear_stale_avatar_projection(
            &location,
            &keys,
            "wxid_self",
            &["22222222222222222222222222222222"],
            &options,
        )
        .unwrap());
        let reader2 = crate::ProfileReader::open(
            location.clone(),
            keys.clone(),
            crate::ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(
            reader2.avatar_with_md5("wxid_self"),
            Err(ProfileError::NotCached)
        ));
        drop(reader2);
        // Removing head_image.db returns Ok(false) rather than stalling sync with UnsupportedSchema.
        let head_db = find_database(&location, "head_image.db").unwrap();
        std::fs::remove_file(location.storage.join(&head_db)).unwrap();
        assert!(!apply_clear_stale_avatar_projection(
            &location,
            &keys,
            "wxid_self",
            &["22222222222222222222222222222222"],
            &options,
        )
        .unwrap());
    }
}
