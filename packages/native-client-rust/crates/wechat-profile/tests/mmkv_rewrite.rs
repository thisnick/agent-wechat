//! Rewrites of the position stores: what they keep, what they refuse, and what
//! a stop at any step leaves for this version, the previous one and official
//! readers.
use std::path::{Path, PathBuf};
use wechat_profile::*;

const USER: &str = "synthetic_self";
const LOGIN: &[u8] = include_bytes!("fixtures/mmkv-v2.4.0/login_configv2");
const LOGIN_CRC: &[u8] = include_bytes!("fixtures/mmkv-v2.4.0/login_configv2.crc");
const RS: &[u8] = include_bytes!("fixtures/mmkv-v2.4.0/rs_config");
const RS_CRC: &[u8] = include_bytes!("fixtures/mmkv-v2.4.0/rs_config.crc");

type Pair = (Vec<u8>, Vec<u8>);

/// The value the fixtures' formula gives save `save`.
fn pattern(save: usize, length: usize) -> Vec<u8> {
    (0..length).map(|x| (7 * save + 13 * x) as u8).collect()
}

fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn decode(pair: &Pair) -> Result<MmkvRecords> {
    decode_mmkv_records(&pair.0, &pair.1, &account_mmkv_key(USER).unwrap())
}

fn position(pair: &Pair, position: AccountPosition) -> Result<Vec<u8>> {
    read_account_position(&pair.0, &pair.1, USER, position).map(|value| value.to_vec())
}

fn rewrite(pair: &Pair, position: AccountPosition, value: &[u8]) -> Result<StagedMmkv> {
    stage_account_position_rewrite(&pair.0, &pair.1, USER, position, value)
}

fn files(staged: &StagedMmkv) -> Pair {
    (staged.data().to_vec(), staged.metadata().to_vec())
}

/// Save as the daemon does: rewrite when the store asks for it.
fn save(pair: &Pair, position: AccountPosition, value: &[u8]) -> (Pair, bool) {
    let rewrite = account_position_needs_rewrite(&pair.0, &pair.1, USER, position, value).unwrap();
    let stage = if rewrite {
        stage_account_position_rewrite
    } else {
        stage_account_position
    };
    let staged = stage(&pair.0, &pair.1, USER, position, value).unwrap();
    assert_eq!(staged.is_rewrite(), rewrite);
    (files(&staged), rewrite)
}

/// Encrypt records into a store, as versions that only appended left them.
fn appended(records: &[(&str, Vec<u8>)], capacity: usize, tail: &[u8]) -> Pair {
    fn length(mut value: usize, out: &mut Vec<u8>) {
        while value >= 128 {
            out.push(value as u8 | 128);
            value >>= 7;
        }
        out.push(value as u8);
    }
    let mut plain = vec![0];
    for (name, value) in records {
        length(name.len(), &mut plain);
        plain.extend(name.as_bytes());
        length(value.len(), &mut plain);
        plain.extend(value);
    }
    plain.extend(tail);
    let cipher = openssl::symm::encrypt(
        openssl::symm::Cipher::aes_128_cfb128(),
        &account_mmkv_key(USER).unwrap(),
        Some(&[5; 16]),
        &plain,
    )
    .unwrap();
    let mut data = vec![0; capacity];
    data[4..4 + cipher.len()].copy_from_slice(&cipher);
    let mut metadata = vec![0; 4096];
    metadata[..4].copy_from_slice(&crc32fast::hash(&cipher).to_le_bytes());
    metadata[4] = 4;
    metadata[12..28].copy_from_slice(&[5; 16]);
    metadata[28..32].copy_from_slice(&(cipher.len() as u32).to_le_bytes());
    (data, metadata)
}

fn encoded(value: &[u8]) -> Vec<u8> {
    mmkv_string_value(value).unwrap().to_vec()
}

/// A store as large, and with as many records, as the append-only versions
/// left one in use: 10,997 records of one key, 307 bytes free of 4 MiB.
fn full_store() -> Pair {
    const RECORDS: usize = 10_997;
    const USED: usize = 4_193_993;
    // One byte of holder; each record adds 18 bytes for its key, 2 for the
    // value's length and 2 for the string's length inside the value.
    let values = USED - 1 - RECORDS * 22;
    let longer = values % RECORDS;
    let records: Vec<_> = (0..RECORDS)
        .map(|save| {
            let length = values / RECORDS + usize::from(save < longer);
            ("mmkv_key_sync_key", encoded(&pattern(save, length)))
        })
        .collect();
    let pair = appended(&records, 4 * 1024 * 1024, &[]);
    assert_eq!(number(&pair.1, 28) as usize, USED);
    assert_eq!(pair.0.len() - 4 - USED, 307);
    pair
}

#[test]
fn a_rewrite_keeps_every_live_record_of_a_store_the_mmkv_library_wrote() {
    let pair = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    assert_eq!(
        position(&pair, AccountPosition::Messages).unwrap(),
        pattern(8, 360)
    );
    let before = decode(&pair).unwrap();
    assert_eq!(
        before.raw_value("unknown-extension"),
        Some(&[3, 0, 255, 16][..])
    );
    assert_eq!(before.raw_value("second-extension"), Some(&[0][..]));
    assert!(!before.contains("removed-extension"));
    let value = pattern(9, 361);
    let staged = rewrite(&pair, AccountPosition::Messages, &value).unwrap();
    let after = files(&staged);
    let records = decode(&after).unwrap();
    assert_eq!(records.len(), 3);
    for name in ["unknown-extension", "second-extension"] {
        assert_eq!(records.raw_value(name), before.raw_value(name));
    }
    assert!(!records.contains("removed-extension"));
    assert_eq!(
        records.raw_value("mmkv_key_sync_key"),
        Some(&encoded(&value)[..])
    );
    assert_eq!(staged.changed_keys, ["mmkv_key_sync_key"]);
    // Same IV, version and flags; the next sequence; both sizes current.
    assert_eq!(after.1[4..8], pair.1[4..8]);
    assert_eq!(after.1[12..28], pair.1[12..28]);
    assert_eq!(after.1[40..], pair.1[40..]);
    assert_eq!(number(&after.1, 8), number(&pair.1, 8) + 1);
    assert_eq!(after.1[28..32], after.1[32..36]);
    assert_eq!(after.1[..4], after.1[36..40]);
    assert!(number(&after.1, 28) < number(&pair.1, 28));
    assert_eq!(
        files(&rewrite(&pair, AccountPosition::Messages, &value).unwrap()),
        after
    );
}

#[test]
fn both_streams_of_the_shared_store_survive_a_rewrite_for_either() {
    let pair = (RS.to_vec(), RS_CRC.to_vec());
    let (contacts, wecom) = (AccountPosition::Contacts, AccountPosition::WeCom);
    assert_eq!(position(&pair, contacts).unwrap(), pattern(39, 40));
    assert_eq!(position(&pair, wecom).unwrap(), pattern(9, 40));
    let next = files(&rewrite(&pair, contacts, b"contacts").unwrap());
    assert_eq!(position(&next, contacts).unwrap(), b"contacts");
    assert_eq!(position(&next, wecom).unwrap(), pattern(9, 40));
    let next = files(&rewrite(&next, wecom, b"wecom").unwrap());
    assert_eq!(position(&next, contacts).unwrap(), b"contacts");
    assert_eq!(position(&next, wecom).unwrap(), b"wecom");
}

#[test]
fn a_store_left_full_by_appends_recovers_with_one_save() {
    let pair = full_store();
    let value = pattern(10_997, 364);
    let messages = AccountPosition::Messages;
    assert!(matches!(
        stage_account_position(&pair.0, &pair.1, USER, messages, &value),
        Err(ProfileError::ResourceLimit)
    ));
    let (next, rewritten) = save(&pair, messages, &value);
    assert!(rewritten);
    assert_eq!(next.0.len(), 4096);
    assert_eq!(position(&next, messages).unwrap(), value);
    assert_eq!(decode(&next).unwrap().len(), 1);
}

#[test]
fn stores_stay_one_page_however_often_a_position_is_saved() {
    let mut login = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    let mut rs = (RS.to_vec(), RS_CRC.to_vec());
    let mut rewrites = 0;
    for number in 0..500 {
        let value = pattern(number, 364);
        let (next, rewritten) = save(&login, AccountPosition::Messages, &value);
        rewrites += usize::from(rewritten);
        assert_eq!(position(&next, AccountPosition::Messages).unwrap(), value);
        login = next;
        for stream in [AccountPosition::Contacts, AccountPosition::WeCom] {
            let value = pattern(number + 1, 50);
            rs = save(&rs, stream, &value).0;
            assert_eq!(position(&rs, stream).unwrap(), value);
        }
        assert_eq!((login.0.len(), rs.0.len()), (4096, 4096), "save {number}");
    }
    // Most saves are appends.
    assert!((45..=60).contains(&rewrites), "{rewrites} rewrites");
}

#[test]
fn saving_the_same_position_again_never_rewrites() {
    let pair = full_store();
    let value = position(&pair, AccountPosition::Messages).unwrap();
    let (next, rewritten) = save(&pair, AccountPosition::Messages, &value);
    assert!(!rewritten);
    assert_eq!(next, pair);
}

#[test]
fn a_store_that_is_not_fully_readable_is_refused() {
    let messages = AccountPosition::Messages;
    let good = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    let refused = |pair: &Pair, why: &str| {
        assert!(rewrite(pair, messages, b"next").is_err(), "{why}");
        assert!(
            account_position_needs_rewrite(&pair.0, &pair.1, USER, messages, b"next").is_err(),
            "{why}"
        );
    };
    for (file, at, why) in [
        (0, 40, "changed ciphertext"),
        (1, 0, "changed checksum"),
        (1, 4, "unknown version"),
        (1, 104, "unknown flag"),
    ] {
        let mut pair = good.clone();
        let file = if file == 0 { &mut pair.0 } else { &mut pair.1 };
        file[at] ^= 1;
        refused(&pair, why);
    }
    // A checksum that matches doesn't make a cut-off record readable.
    let records = [("mmkv_key_sync_key", encoded(b"now"))];
    refused(&appended(&records, 4096, &[17, b'm']), "cut-off record");
    // Nor is the last confirmed checksum enough to rewrite from.
    let staged = rewrite(&good, messages, b"next").unwrap();
    let half = (staged.data().to_vec(), prepared(&good, &staged));
    assert_eq!(position(&half, messages).unwrap(), b"next");
    refused(&half, "unfinished rewrite");
}

/// The metadata a rewrite publishes first: the old one, with the new size and
/// checksum as last confirmed.
fn prepared(old: &Pair, staged: &StagedMmkv) -> Vec<u8> {
    let mut metadata = old.1.clone();
    metadata[32..40].copy_from_slice(&staged.metadata()[32..40]);
    metadata
}

fn write(directory: &Path, pair: &Pair) -> PathBuf {
    let path = directory.canonicalize().unwrap().join("login_configv2");
    std::fs::write(&path, &pair.0).unwrap();
    std::fs::write(path.with_extension("crc"), &pair.1).unwrap();
    path
}

fn read(path: &Path) -> Pair {
    (
        std::fs::read(path).unwrap(),
        std::fs::read(path.with_extension("crc")).unwrap(),
    )
}

/// The size and checksum rules an official reader applies to a store, written
/// out from its load routine: the current pair, else the last confirmed one.
/// Returns the number of ciphertext bytes it loads; none means it would
/// recover nothing and start an empty store.
fn official_reader_loads(pair: &Pair) -> Option<usize> {
    [(28, 0), (32, 36)].into_iter().find_map(|(size, crc)| {
        let size = number(&pair.1, size) as usize;
        let cipher = pair.0.get(4..4 + size)?;
        (size > 0 && crc32fast::hash(cipher) == number(&pair.1, crc)).then_some(size)
    })
}

#[test]
fn a_stop_after_any_step_of_a_rewrite_loses_nothing() {
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        durable_intent_id: "synthetic".into(),
        allow_plaintext: false,
    };
    let messages = AccountPosition::Messages;
    for (name, old) in [
        ("library", (LOGIN.to_vec(), LOGIN_CRC.to_vec())),
        ("full", full_store()),
    ] {
        let before = position(&old, messages).unwrap();
        let value = pattern(77, 364);
        let staged = rewrite(&old, messages, &value).unwrap();
        for steps in 0..=3 {
            let context = format!("{name} store, stopped after {steps} of 3 steps");
            let directory = tempfile::tempdir().unwrap();
            let path = write(directory.path(), &old);
            let mut left = steps;
            let result = publish_mmkv_append_guarded(&path, &staged, &options, || {
                left -= 1;
                left >= 0
            });
            assert_eq!(result.is_ok(), steps == 3, "{context}");
            let pair = read(&path);
            // The data file is replaced in the second step.
            let expected = if steps < 2 { &before } else { &value };
            assert_eq!(&position(&pair, messages).unwrap(), expected, "{context}");
            // Between the two files only the last confirmed pair matches, which
            // earlier versions don't read.
            assert_eq!(
                mmkv_rewrite_unfinished(&pair.0, &pair.1),
                steps == 2,
                "{context}"
            );
            assert_eq!(decode(&pair).is_ok(), steps != 2, "{context}");
            let loads = official_reader_loads(&pair).unwrap_or_else(|| panic!("{context}"));
            let size = if steps < 2 { &old.1 } else { staged.metadata() };
            assert_eq!(loads, number(size, 28) as usize, "{context}");
            // Repeating the save finishes it.
            let again = rewrite(&old, messages, &value).unwrap();
            publish_mmkv_append(&path, &again, &options).unwrap();
            assert_eq!(read(&path), files(&staged), "{context}");
        }
    }
}

#[test]
fn a_rewrite_leaves_files_that_changed_meanwhile() {
    let old = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    let staged = rewrite(&old, AccountPosition::Messages, b"next").unwrap();
    let (other, _) = save(&old, AccountPosition::Messages, b"someone else's");
    let directory = tempfile::tempdir().unwrap();
    let path = write(directory.path(), &other);
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        durable_intent_id: "synthetic".into(),
        allow_plaintext: false,
    };
    assert!(matches!(
        publish_mmkv_append(&path, &staged, &options),
        Err(ProfileError::SourceChanged)
    ));
    assert_eq!(read(&path), other);
}

#[test]
fn a_change_after_the_first_step_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let old = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    let path = write(directory.path(), &old);
    let staged = rewrite(&old, AccountPosition::Messages, b"new").unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        durable_intent_id: "synthetic".into(),
        allow_plaintext: false,
    };
    // Another writer replaces the data file while the first step runs.
    let result = publish_mmkv_append_guarded(&path, &staged, &options, || {
        std::fs::write(&path, b"another writer").unwrap();
        true
    });
    assert!(matches!(result, Err(ProfileError::SourceChanged)));
    assert_eq!(read(&path).0, b"another writer");
}

#[test]
fn a_position_fits_until_the_live_records_fill_the_largest_file() {
    let key = account_mmkv_key(USER).unwrap();
    let mut pair = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    // 3 MiB of records this version doesn't know.
    for name in ["large-a", "large-b", "large-c"] {
        let update = [(name.to_owned(), Some(vec![7; 1024 * 1024]))];
        let staged = stage_mmkv_values(&pair.0, &pair.1, &key, &update).unwrap();
        pair = files(&staged);
    }
    let value = vec![9; 900 * 1024];
    let messages = AccountPosition::Messages;
    assert!(!account_position_needs_rewrite(&pair.0, &pair.1, USER, messages, &value).unwrap());
    let staged = stage_account_position(&pair.0, &pair.1, USER, messages, &value).unwrap();
    let pair = files(&staged);
    assert!(!account_position_needs_rewrite(&pair.0, &pair.1, USER, messages, &value).unwrap());
    let next = vec![10; 900 * 1024];
    assert!(account_position_needs_rewrite(&pair.0, &pair.1, USER, messages, &next).unwrap());
    let pair = files(&rewrite(&pair, messages, &next).unwrap());
    assert_eq!(position(&pair, messages).unwrap(), next);
}

#[test]
fn an_empty_or_corrupt_pair_is_no_unfinished_rewrite() {
    let (data, metadata) = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    assert!(!mmkv_rewrite_unfinished(&data, &metadata));
    let mut empty = metadata.clone();
    empty[28..32].fill(0);
    empty[..4].fill(0);
    empty[32..40].fill(0);
    assert!(!mmkv_rewrite_unfinished(&data, &empty));
    assert!(position(&(data.clone(), empty), AccountPosition::Messages).is_err());
    assert!(!mmkv_rewrite_unfinished(&data, &metadata[..64]));
    // The library's own last confirmed pair covers only the start of the
    // records, so a damaged checksum doesn't make this look like a rewrite.
    let mut damaged = metadata.clone();
    damaged[0] ^= 1;
    assert_eq!(
        official_reader_loads(&(data.clone(), damaged.clone())),
        Some(4)
    );
    assert!(!mmkv_rewrite_unfinished(&data, &damaged));
    assert!(position(&(data, damaged), AccountPosition::Messages).is_err());
}

#[test]
fn an_unfinished_rewrite_has_a_known_format_and_a_bounded_size() {
    let old = (LOGIN.to_vec(), LOGIN_CRC.to_vec());
    let staged = rewrite(&old, AccountPosition::Messages, b"next").unwrap();
    let data = staged.data().to_vec();
    let metadata = prepared(&old, &staged);
    assert!(mmkv_rewrite_unfinished(&data, &metadata));
    for (at, name) in [(4, "version"), (104, "flags")] {
        let mut other = metadata.clone();
        other[at] += 1;
        assert!(!mmkv_rewrite_unfinished(&data, &other), "{name}");
    }
    let mut large = data.clone();
    large.resize(4 * 1024 * 1024 + 4, 0);
    assert!(mmkv_rewrite_unfinished(&large, &metadata));
    large.push(0);
    assert!(!mmkv_rewrite_unfinished(&large, &metadata));
    let mut longer = data;
    *longer.last_mut().unwrap() = 1;
    assert!(!mmkv_rewrite_unfinished(&longer, &metadata));
}

#[test]
fn a_position_that_only_an_append_has_room_for_is_appended() {
    let messages = AccountPosition::Messages;
    let value = pattern(1, 900 * 1024);
    // One byte of holder, 24 bytes around the position and 11 around the rest.
    let used = 1 + 24 + value.len();
    for (total, fits) in [(4 * 1024 * 1024 - 4, true), (4 * 1024 * 1024 - 3, false)] {
        let mut records = Vec::new();
        let mut left = total - used;
        for name in ["large-a", "large-b", "large-c", "large-d"] {
            let length = left.min(1024 * 1024) - 11;
            records.push((name, vec![7; length]));
            left -= length + 11;
        }
        assert_eq!(left, 0);
        let pair = appended(&records, 4 * 1024 * 1024, &[]);
        assert_eq!(number(&pair.1, 28) as usize, total - 24 - value.len());
        let needed = account_position_needs_rewrite(&pair.0, &pair.1, USER, messages, &value);
        let staged = stage_account_position(&pair.0, &pair.1, USER, messages, &value);
        if fits {
            assert!(!needed.unwrap());
            assert_eq!(position(&files(&staged.unwrap()), messages).unwrap(), value);
            assert!(rewrite(&pair, messages, &value).is_err());
        } else {
            assert!(matches!(needed, Err(ProfileError::ResourceLimit)));
            assert!(staged.is_err());
        }
    }
}
