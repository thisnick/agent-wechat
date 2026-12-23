//! Pure-Rust RFC 3174 SHA-1, RFC 2104 HMAC-SHA1, RFC 2898 PBKDF2-HMAC-SHA1,
//! and legacy `V1MMWX` `.wxapkg` decryption (AES-256-CBC + trailing byte XOR).

use super::wxapkg::MAX_PACKAGE_BYTES;
use aes::cipher::{block_padding::NoPadding, block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use anyhow::{anyhow, ensure, Result};

type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

/// 6-byte magic header prefixing encrypted PC/macOS `.wxapkg` packages.
pub const V1MMWX_MAGIC: &[u8; 6] = b"V1MMWX";
const PBKDF2_SALT: &[u8] = b"saltiest";
const PBKDF2_ITERATIONS: u32 = 1000;
const AES_IV: &[u8; 16] = b"the iv: 16 bytes";
const ENCRYPTED_HEAD_LEN: usize = 1024;
const DEFAULT_XOR_BYTE: u8 = 0x66;

/// Compute an RFC 3174 SHA-1 digest (used only for legacy `.wxapkg` key derivation).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word =
                u32::from_be_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Compute an RFC 2104 HMAC-SHA1 tag (used only for legacy `.wxapkg` key derivation).
pub fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha1(key);
        key_block[..20].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + message.len());
    for &b in &key_block {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(message);
    let inner_hash = sha1(&inner);

    let mut outer = [0u8; 64 + 20];
    for (dst, &b) in outer[..64].iter_mut().zip(key_block.iter()) {
        *dst = b ^ 0x5c;
    }
    outer[64..].copy_from_slice(&inner_hash);
    sha1(&outer)
}

/// Derive a key using pure-Rust RFC 2898 PBKDF2-HMAC-SHA1 (no external `ring` dependency).
pub fn pbkdf2_hmac_sha1(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    out: &mut [u8],
) -> Result<()> {
    ensure!(iterations > 0, "PBKDF2 iteration count must be positive");
    let mut block_index: u32 = 1;
    for chunk in out.chunks_mut(20) {
        let mut salt_block = Vec::with_capacity(salt.len() + 4);
        salt_block.extend_from_slice(salt);
        salt_block.extend_from_slice(&block_index.to_be_bytes());
        let mut u = hmac_sha1(password, &salt_block);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac_sha1(password, &u);
            for (ti, &ui) in t.iter_mut().zip(u.iter()) {
                *ti ^= ui;
            }
        }
        chunk.copy_from_slice(&t[..chunk.len()]);
        block_index = block_index
            .checked_add(1)
            .ok_or_else(|| anyhow!("PBKDF2 block counter overflow"))?;
    }
    Ok(())
}

/// Decrypt a `.wxapkg` buffer if it carries the `V1MMWX` envelope, or return plaintext
/// bytes unchanged when they already begin with `0xBE`.
pub fn decrypt_wxapkg_if_needed(raw: &[u8], app_id: &str) -> Result<Vec<u8>> {
    if raw.first() == Some(&0xBE) {
        ensure!(raw.len() <= MAX_PACKAGE_BYTES, ".wxapkg exceeds size limit");
        return Ok(raw.to_vec());
    }
    ensure!(
        raw.len() <= MAX_PACKAGE_BYTES + V1MMWX_MAGIC.len() + 16,
        ".wxapkg exceeds size limit"
    );
    ensure!(
        !raw.starts_with(b"\x28\xB5\x2F\xFD"),
        "Zstd-compressed .wxapkg payload requires uncompressed fallback URL"
    );
    ensure!(
        raw.starts_with(V1MMWX_MAGIC),
        "Unrecognized .wxapkg header (expected 0xBE or V1MMWX)"
    );
    ensure!(
        !app_id.is_empty(),
        "AppID is required to decrypt V1MMWX .wxapkg"
    );
    let payload = &raw[V1MMWX_MAGIC.len()..];
    ensure!(
        payload.len() >= ENCRYPTED_HEAD_LEN,
        "Truncated V1MMWX .wxapkg payload"
    );

    let mut key = [0u8; 32];
    pbkdf2_hmac_sha1(app_id.as_bytes(), PBKDF2_SALT, PBKDF2_ITERATIONS, &mut key)?;

    let mut head_buf = payload[..ENCRYPTED_HEAD_LEN].to_vec();
    let mut head_nopad = head_buf.clone();
    let dec = Aes256CbcDec::new_from_slices(&key, AES_IV)
        .map_err(|e| anyhow!("AES-256-CBC init failed: {e}"))?;
    let head_plain: &[u8] = if let Ok(unpadded) = dec.decrypt_padded_mut::<Pkcs7>(&mut head_buf) {
        unpadded
    } else {
        let dec2 = Aes256CbcDec::new_from_slices(&key, AES_IV)
            .map_err(|e| anyhow!("AES-256-CBC init failed: {e}"))?;
        dec2.decrypt_padded_mut::<NoPadding>(&mut head_nopad)
            .map_err(|_| anyhow!("V1MMWX AES-256-CBC decryption failed"))?
    };

    let xor_key = if app_id.len() >= 2 {
        app_id.as_bytes()[app_id.len() - 2]
    } else {
        DEFAULT_XOR_BYTE
    };

    let mut out = Vec::with_capacity(head_plain.len() + payload.len() - ENCRYPTED_HEAD_LEN);
    out.extend_from_slice(head_plain);
    out.extend(payload[ENCRYPTED_HEAD_LEN..].iter().map(|b| b ^ xor_key));
    ensure!(
        out.first() == Some(&0xBE),
        "Decrypted .wxapkg does not start with 0xBE magic"
    );
    Ok(out)
}
