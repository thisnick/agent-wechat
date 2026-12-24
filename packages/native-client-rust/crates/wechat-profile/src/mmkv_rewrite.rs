//! Rewriting an account's position stores (`config/login_configv2` and
//! `config/rs_config`) with their live records only.
//!
//! Every saved position appends a record, so a store must drop superseded
//! records at some point. The official client overwrites a store that has one
//! live key in place on every save, and writes any other store back with its
//! live records once the file is full. Here, both stores take appends until the
//! records no longer fit a file of the size the official growth rule gives a
//! fresh store, and are then rewritten.
use super::*;

const PAGE: usize = 4096;
/// The reserved header at the start of the data file.
const HEADER: usize = 4;
const MAX_FILE: usize = 4 * 1024 * 1024;
/// Offsets in the metadata: the ciphertext's CRC32, the format version, the
/// full-rewrite sequence, the ciphertext's size, and the size and CRC32 last confirmed. Official
/// readers use the last confirmed pair when the first pair doesn't match the
/// data file.
const CRC: usize = 0;
const VERSION: usize = 4;
const SEQUENCE: usize = 8;
const SIZE: usize = 28;
const CONFIRMED_SIZE: usize = 32;
const CONFIRMED_CRC: usize = 36;

/// A position that an account keeps in one of its two position stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccountPosition {
    /// The message sync key in `config/login_configv2`.
    Messages,
    /// The contact sync key (`sync_11`) in `config/rs_config`.
    Contacts,
    /// The WeCom sync buffer (`sync_12`) in `config/rs_config`.
    WeCom,
}

impl AccountPosition {
    /// The store key the position is kept under.
    pub fn key(self) -> &'static str {
        match self {
            Self::Messages => "mmkv_key_sync_key",
            Self::Contacts => "sync_11",
            Self::WeCom => "sync_12",
        }
    }

    /// The path of the store that holds the position, in the account's folder.
    pub fn store(self) -> &'static str {
        match self {
            Self::Messages => "config/login_configv2",
            Self::Contacts | Self::WeCom => "config/rs_config",
        }
    }

    fn update(self, value: &[u8]) -> Result<(String, Vec<u8>)> {
        let max = match self {
            Self::Messages => 1024 * 1024,
            Self::Contacts | Self::WeCom => 65536,
        };
        if value.len() > max {
            return Err(ProfileError::ResourceLimit);
        }
        if value.is_empty() && self == Self::Messages {
            return Err(ProfileError::InvalidMetadata);
        }
        Ok((self.key().into(), mmkv_string_value(value)?.to_vec()))
    }
}

fn number(metadata: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        metadata[offset..offset + 4]
            .try_into()
            .expect("bounded metadata"),
    )
}

fn set(metadata: &mut [u8], offset: usize, value: u32) {
    metadata[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Whether the data file holds a ciphertext of the size and CRC32 at these two
/// offsets of the metadata. No store has an empty ciphertext.
fn matches(data: &[u8], metadata: &[u8], size: usize, crc: usize) -> bool {
    let size = number(metadata, size) as usize;
    size > 0
        && data
            .get(HEADER..)
            .and_then(|rest| rest.get(..size))
            .is_some_and(|cipher| crc32fast::hash(cipher) == number(metadata, crc))
}

/// Whether a store is between a rewrite's new data file and its final metadata:
/// the data file matches only the size and checksum last confirmed, and holds
/// nothing after them. Official readers use those then; earlier versions of
/// this crate refuse the store.
///
/// A damaged store can match its last confirmed pair too, but has the records
/// appended since after it. That one isn't an unfinished rewrite.
pub fn mmkv_rewrite_unfinished(data: &[u8], metadata: &[u8]) -> bool {
    (HEADER..=HEADER + MAX_FILE).contains(&data.len())
        && (112..=PAGE).contains(&metadata.len())
        && number(metadata, VERSION) == 4
        && metadata[104..112].iter().all(|byte| *byte == 0)
        && !matches(data, metadata, SIZE, CRC)
        && matches(data, metadata, CONFIRMED_SIZE, CONFIRMED_CRC)
        && data[HEADER + number(metadata, CONFIRMED_SIZE) as usize..]
            .iter()
            .all(|byte| *byte == 0)
}

/// Read a position from a store's two files, or an empty value if the store
/// has none. An unfinished rewrite is read through the last confirmed size and
/// checksum, as official readers do. See [`mmkv_rewrite_unfinished`].
pub fn read_account_position(
    data: &[u8],
    metadata: &[u8],
    username: &str,
    position: AccountPosition,
) -> Result<Zeroizing<Vec<u8>>> {
    let key = account_mmkv_key(username)?;
    let mut confirmed = Vec::new();
    if mmkv_rewrite_unfinished(data, metadata) {
        confirmed.extend_from_slice(metadata);
        set(&mut confirmed, SIZE, number(metadata, CONFIRMED_SIZE));
        set(&mut confirmed, CRC, number(metadata, CONFIRMED_CRC));
    }
    let metadata = if confirmed.is_empty() {
        metadata
    } else {
        &confirmed
    };
    Ok(decode_mmkv_records(data, metadata, &key)?
        .string_value(position.key())?
        .unwrap_or_default())
}

fn record_size(name: &str, value: &[u8]) -> usize {
    let mut length = Vec::new();
    append_var(name.len() as u64, &mut length);
    append_var(value.len() as u64, &mut length);
    length.len() + name.len() + value.len()
}

/// The file size the official growth rule gives a fresh store: room for the
/// live records and the next one, and for at least eight more of average size,
/// doubling from one page. `live` is the size of `count` live records, which
/// have to fit the largest file themselves.
fn fresh_file_size(live: usize, count: usize, incoming: usize) -> Result<usize> {
    if HEADER + HOLDER + live > MAX_FILE {
        return Err(ProfileError::ResourceLimit);
    }
    let needed = HEADER + HOLDER + live + incoming;
    let average = needed.div_ceil(count + 1);
    let room = needed + average * count.div_ceil(2).max(8);
    let mut size = PAGE;
    while size <= room && size < MAX_FILE {
        size *= 2;
    }
    Ok(size)
}

/// The data file size a rewrite leaves. The official client keeps the old
/// file's size. A store that grew only because records were never dropped goes
/// back to `fresh`, since every save replaces the whole file. To keep the
/// official size instead, return `old.max(fresh)`.
fn rewritten_file_size(_old: usize, fresh: usize) -> usize {
    fresh
}

/// Bytes of the varint that starts a rewritten store's records.
const HOLDER: usize = 4;

/// The varint at the start of the records, whose value readers ignore. The
/// official client draws a random one of four bytes; this one follows from the
/// old files, so that repeating a rewrite gives the same bytes.
fn holder(data: &[u8], metadata: &[u8]) -> Vec<u8> {
    let hash = mmkv_hash(&[mmkv_hash(data), mmkv_hash(metadata)].concat());
    let random = u32::from_le_bytes(hash[..4].try_into().expect("bounded hash"));
    let mut out = Vec::new();
    append_var(
        ((1 << 21) + random % ((1 << 28) - (1 << 21))).into(),
        &mut out,
    );
    out
}

/// The store's live records with `update` applied, their total size, and
/// whether `update` changes anything.
struct Live {
    entries: BTreeMap<String, Zeroizing<Vec<u8>>>,
    size: usize,
    used: usize,
    incoming: usize,
    changed: bool,
}

fn live(data: &[u8], metadata: &[u8], key: &[u8], update: (String, Vec<u8>)) -> Result<Live> {
    let records = decode_mmkv_records(data, metadata, key)?;
    let used = records.plain.len();
    let mut entries = records.entries;
    let (name, value) = update;
    let incoming = record_size(&name, &value);
    let value = Zeroizing::new(value);
    let changed = entries.get(&name) != Some(&value);
    entries.insert(name, value);
    let size = entries
        .iter()
        .map(|(name, value)| record_size(name, value))
        .sum();
    Ok(Live {
        entries,
        size,
        used,
        incoming,
        changed,
    })
}

/// Whether saving `value` should rewrite the store rather than append to it:
/// one more record would no longer fit the size the official growth rule gives
/// a fresh store with the same live records.
pub fn account_position_needs_rewrite(
    data: &[u8],
    metadata: &[u8],
    username: &str,
    position: AccountPosition,
    value: &[u8],
) -> Result<bool> {
    let key = account_mmkv_key(username)?;
    let live = live(data, metadata, &key, position.update(value)?)?;
    if !live.changed {
        return Ok(false);
    }
    let appended = HEADER + live.used + live.incoming;
    match fresh_file_size(live.size, live.entries.len(), live.incoming) {
        Ok(fresh) => Ok(appended > fresh),
        // A rewritten store starts with a longer varint than a new one, so a
        // few bytes below the limit only the append fits.
        Err(ProfileError::ResourceLimit) if appended <= MAX_FILE => Ok(false),
        Err(error) => Err(error),
    }
}

/// Stage an append of `value` to the position's store. See
/// [`stage_mmkv_values`].
pub fn stage_account_position(
    data: &[u8],
    metadata: &[u8],
    username: &str,
    position: AccountPosition,
    value: &[u8],
) -> Result<StagedMmkv> {
    let key = account_mmkv_key(username)?;
    let (name, value) = position.update(value)?;
    stage_mmkv_values(data, metadata, &key, &[(name, Some(value))])
}

/// Stage a rewrite of the position's store: its live records, byte for byte,
/// with `value` saved. Superseded records and deleted keys are left out. A
/// store that doesn't decode completely, or whose checksum doesn't match, is
/// refused. The same input always gives the same files.
///
/// The files keep the store's IV, as the official client's overwrite in place
/// does. That makes every step of [`publish_mmkv_append`] readable: the new
/// size and checksum are first recorded as last confirmed, next to the old
/// ones, so whichever data file is present matches one of the two.
pub fn stage_account_position_rewrite(
    data: &[u8],
    metadata: &[u8],
    username: &str,
    position: AccountPosition,
    value: &[u8],
) -> Result<StagedMmkv> {
    let key = account_mmkv_key(username)?;
    let live = live(data, metadata, &key, position.update(value)?)?;
    let fresh = fresh_file_size(live.size, live.entries.len(), live.incoming)?;
    let mut plain = Zeroizing::new(holder(data, metadata));
    for (name, value) in &live.entries {
        append_span(name.as_bytes(), &mut plain);
        append_span(value, &mut plain);
    }
    let cipher = Zeroizing::new(
        openssl::symm::encrypt(
            openssl::symm::Cipher::aes_128_cfb128(),
            &key,
            Some(&metadata[12..28]),
            &plain,
        )
        .map_err(|_| ProfileError::InvalidMetadata)?,
    );
    let mut output = Zeroizing::new(vec![0; rewritten_file_size(data.len(), fresh)]);
    output[..HEADER].copy_from_slice(&data[..HEADER]);
    output
        .get_mut(HEADER..HEADER + cipher.len())
        .ok_or(ProfileError::ResourceLimit)?
        .copy_from_slice(&cipher);
    let (size, crc) = (cipher.len() as u32, crc32fast::hash(&cipher));
    let mut prepared = metadata.to_vec();
    set(&mut prepared, CONFIRMED_SIZE, size);
    set(&mut prepared, CONFIRMED_CRC, crc);
    let mut finished = prepared.clone();
    set(&mut finished, SIZE, size);
    set(&mut finished, CRC, crc);
    let sequence = number(metadata, SEQUENCE).wrapping_add(1);
    set(&mut finished, SEQUENCE, sequence);
    if decode_mmkv_records(&output, &finished, &key)?.entries != live.entries {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(StagedMmkv {
        data: output,
        metadata: finished,
        prepared_metadata: Some(prepared),
        changed_keys: live
            .changed
            .then(|| position.key().to_owned())
            .into_iter()
            .collect(),
        expected_data_sha256: Some(mmkv_hash(data)),
        expected_meta_sha256: Some(mmkv_hash(metadata)),
    })
}
