//! Narrow self-contact writer for projecting refreshed `getprofile` fields into
//! the official `contact/contact.db` row while preserving every unrelated column
//! and `extra_buffer` field verbatim.
use crate::known_tables::check_known_table;
use crate::projection::{
    apply_row, checked_identity, identity, map_id, nullable_fields, ownership, proto_chunks,
    var_out,
};
use crate::writer::{find_database, open_write};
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

fn merge_extra_buffer(saved: &[u8], input: &OwnProfileProjection) -> Result<Vec<u8>> {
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
    fields.insert(2, encode_varint_field(2, u64::from(input.sex)));
    for (number, value) in [
        (4u32, input.signature.as_str()),
        (5, input.country.as_str()),
        (6, input.province.as_str()),
        (7, input.city.as_str()),
    ] {
        if value.is_empty() {
            fields.remove(&number);
        } else {
            fields.insert(number, encode_bytes_field(number, value.as_bytes()));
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

/// Apply refreshed `getprofile` fields to the account's own row in `contact.db`,
/// keeping every unrelated column and `extra_buffer` field intact. Returns
/// `true` when the stored row changed.
pub fn apply_own_profile_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &OwnProfileProjection,
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    identity(&input.username)?;
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    check_known_table(&connection, "name2id")?;
    check_known_table(&connection, "contact")?;
    let tx = connection.transaction()?;
    let id = map_id(&tx, "name2id", "username", &input.username)?;
    let exists = checked_identity(&tx, "contact", id, &input.username)?;
    let saved_extra: Vec<u8> = if exists {
        tx.query_row(
            "SELECT extra_buffer FROM contact WHERE id=?1",
            params![id],
            |row| Ok(row.get::<_, Option<Vec<u8>>>(0)?.unwrap_or_default()),
        )
        .optional()?
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut fields = if exists {
        RawFields::new()
    } else {
        let mut init = nullable_fields(&tx, &database, "contact", &["id", "username"])?;
        init.insert("local_type".into(), SqlValue::Integer("1".into()));
        init.insert("flag".into(), SqlValue::Integer("1".into()));
        init.insert("delete_flag".into(), SqlValue::Integer("0".into()));
        init
    };
    fields.insert("username".into(), SqlValue::Text(input.username.clone()));
    fields.insert("nick_name".into(), SqlValue::Text(input.nickname.clone()));
    fields.insert("alias".into(), SqlValue::Text(input.alias.clone()));
    if !input.big_head_url.is_empty() {
        fields.insert(
            "big_head_url".into(),
            SqlValue::Text(input.big_head_url.clone()),
        );
    }
    if !input.small_head_url.is_empty() {
        fields.insert(
            "small_head_url".into(),
            SqlValue::Text(input.small_head_url.clone()),
        );
    }
    let extra = merge_extra_buffer(&saved_extra, input)?;
    fields.insert(
        "extra_buffer".into(),
        SqlValue::Blob(STANDARD.encode(extra)),
    );
    let changed = apply_row(
        &tx,
        "contact",
        "id",
        SqlValue::Integer(id.to_string()),
        &fields,
        true,
    )?;
    tx.commit()?;
    Ok(changed)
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

    #[test]
    fn merge_extra_buffer_updates_profile_fields_and_keeps_unknown_fields() {
        // Hand-built extra_buffer carrying unknown field 99 = varint 7 and old signature field 4 = "old".
        let saved = [encode_bytes_field(4, b"old"), encode_varint_field(99, 7)].concat();
        let proj = OwnProfileProjection {
            username: "wxid_self".into(),
            nickname: "New Name".into(),
            alias: "new_alias".into(),
            sex: 2,
            country: "US".into(),
            province: "California".into(),
            city: "San Francisco".into(),
            signature: "Fresh bio".into(),
            big_head_url: "https://wx.qlogo.cn/big".into(),
            small_head_url: "https://wx.qlogo.cn/small".into(),
        };
        let merged = merge_extra_buffer(&saved, &proj).unwrap();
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
        // Applying the identical projection again is a no-op.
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

        // Verify avatar_with_md5 reads back the exact source-URL MD5 and cached bytes.
        let png = [
            0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0x90, 0x77, 0x53, 0xde, 0, 0, 0, 12, b'I', b'D',
            b'A', b'T', 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0, 0, 0x03, 0x01, 0x01, 0x00, 0x18,
            0xdd, 0x8d, 0xb0, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
        ];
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
}
