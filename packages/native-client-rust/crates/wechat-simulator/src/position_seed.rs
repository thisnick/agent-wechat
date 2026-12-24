//! Fills an account's message sync position store, `config/login_configv2`, the
//! way years of saves that only append would.
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use wechat_profile::{
    account_mmkv_key, decode_mmkv_records, publish_mmkv_append, stage_mmkv_values, WriteOptions,
};

const FULL: usize = 4 * 1024 * 1024;
/// The saves that a full store has room for. A few, so that a hub which only
/// appends is seen writing the whole file, and then failing.
const SAVES_LEFT: usize = 4;
const POSITION: &str = "mmkv_key_sync_key";

/// Append old positions until the store has room for only `SAVES_LEFT` more
/// saves, then the current position again.
pub(crate) fn fill(hub: &Path, account: &str, username: &str) -> Result<()> {
    let path = &position_store(&hub.join("accounts").join(account))?;
    let key = account_mmkv_key(username)?;
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "simulator-fill".into(),
    };
    let metadata = path.with_extension("crc");
    let read = || -> Result<_> { Ok((std::fs::read(path)?, std::fs::read(&metadata)?)) };
    let append = |value: Vec<u8>| -> Result<()> {
        let (data, metadata) = read()?;
        let update = [(POSITION.to_owned(), Some(value))];
        let staged = stage_mmkv_values(&data, &metadata, &key, &update)?;
        publish_mmkv_append(path, &staged, &options)?;
        Ok(())
    };
    let used = || -> Result<usize> {
        let (_, metadata) = read()?;
        let size = metadata.get(28..32).context("short metadata")?;
        Ok(4 + u32::from_le_bytes(size.try_into()?) as usize)
    };
    let (data, crc) = read()?;
    let current = decode_mmkv_records(&data, &crc, &key)?
        .raw_value(POSITION)
        .context("the position was never saved")?
        .to_vec();
    // A record is its name and value, each after a length of 1 to 3 bytes.
    let record = POSITION.len() + 1 + current.len() + if current.len() < 128 { 1 } else { 2 };
    let reserved = record * (1 + SAVES_LEFT);
    let mut fill = 0u8;
    loop {
        let free = FULL.saturating_sub(reserved + used()?);
        let overhead = POSITION.len() + 1 + 3;
        // A length of 3 bytes needs a value of at least 16,384 bytes.
        if free < overhead + 16_384 {
            break;
        }
        let mut length = (free - overhead).min(1024 * 1024);
        if free - overhead - length > 0 && free - overhead - length < overhead + 16_384 {
            length -= overhead + 16_384;
        }
        fill += 1;
        append(vec![fill; length])?;
    }
    append(current)?;
    let free = FULL - used()?;
    anyhow::ensure!(free < reserved + 16, "the store kept {free} bytes free");
    Ok(())
}

/// The message sync position store of the account's only profile.
fn position_store(root: &Path) -> Result<PathBuf> {
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let store = folder.join("config/login_configv2");
        if store.is_file() {
            return Ok(store.canonicalize()?);
        }
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    anyhow::bail!("no profile under {}", root.display())
}
