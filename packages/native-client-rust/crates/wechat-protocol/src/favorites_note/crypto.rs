//! Local pure-Rust crypto helpers for Favorites (avoiding private
//! `wechat-protocol` internals).

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use anyhow::{bail, ensure, Result};
use md5::{Digest, Md5};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub(super) fn md5_array(input: &[u8]) -> [u8; 16] {
    Md5::digest(input).into()
}

#[allow(dead_code)]
pub(super) fn md5(input: &[u8]) -> Vec<u8> {
    Md5::digest(input).to_vec()
}

pub(super) fn sha256_array(input: &[u8]) -> [u8; 32] {
    Sha256::digest(input).into()
}

pub(super) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| anyhow::anyhow!("rng_failed"))?;
    Ok(out)
}

pub(super) fn aes_128_ecb_encrypt(key: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let cipher =
        aes::Aes128::new_from_slice(key).map_err(|_| anyhow::anyhow!("invalid_aes_ecb_key"))?;
    let pad = 16 - (plain.len() % 16);
    let mut out = Vec::with_capacity(plain.len() + pad);
    out.extend_from_slice(plain);
    out.resize(plain.len() + pad, pad as u8);
    for chunk in out.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(aes::Block::from_mut_slice(chunk));
    }
    Ok(out)
}

pub(super) fn aes_128_ecb_encrypt_no_pad(key: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    ensure!(plain.len().is_multiple_of(16), "invalid_aes_ecb_block");
    let cipher =
        aes::Aes128::new_from_slice(key).map_err(|_| anyhow::anyhow!("invalid_aes_ecb_key"))?;
    let mut out = plain.to_vec();
    for chunk in out.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(aes::Block::from_mut_slice(chunk));
    }
    Ok(out)
}

pub struct Md5Hasher(Md5);

impl Md5Hasher {
    pub(super) fn new() -> Result<Self> {
        Ok(Self(Md5::new()))
    }

    pub(super) fn update(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.update(bytes);
        Ok(())
    }

    pub(super) fn finish(&mut self) -> Result<[u8; 16]> {
        Ok(self.0.clone().finalize().into())
    }
}

pub struct Aes128EcbDecryptor {
    cipher: aes::Aes128,
    pending: Vec<u8>,
    last_plain: Option<[u8; 16]>,
}

impl Aes128EcbDecryptor {
    pub(super) fn new(key: &[u8; 16]) -> Result<Self> {
        let cipher =
            aes::Aes128::new_from_slice(key).map_err(|_| anyhow::anyhow!("invalid_aes_ecb_key"))?;
        Ok(Self {
            cipher,
            pending: Vec::with_capacity(32),
            last_plain: None,
        })
    }

    pub(super) fn update(&mut self, input: &[u8], output: &mut [u8]) -> Result<usize> {
        self.pending.extend_from_slice(input);
        let mut written = 0usize;
        while self.pending.len() >= 16 {
            if let Some(prev) = self.last_plain.take() {
                ensure!(output.len() >= written + 16, "decrypt_output_too_small");
                output[written..written + 16].copy_from_slice(&prev);
                written += 16;
            }
            let mut block = [0u8; 16];
            block.copy_from_slice(&self.pending[..16]);
            self.pending.drain(..16);
            self.cipher
                .decrypt_block(aes::Block::from_mut_slice(&mut block));
            self.last_plain = Some(block);
        }
        Ok(written)
    }

    pub(super) fn finalize(&mut self, output: &mut [u8]) -> Result<usize> {
        ensure!(self.pending.is_empty(), "incomplete_ecb_block");
        let Some(last) = self.last_plain.take() else {
            bail!("empty_ecb_stream");
        };
        let pad = last[15] as usize;
        ensure!((1..=16).contains(&pad), "invalid_pkcs7_padding");
        ensure!(
            last[16 - pad..].iter().all(|&b| b as usize == pad),
            "invalid_pkcs7_padding"
        );
        let len = 16 - pad;
        ensure!(output.len() >= len, "decrypt_output_too_small");
        output[..len].copy_from_slice(&last[..len]);
        Ok(len)
    }
}

use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};
use zeroize::Zeroize;

/// Public RSA key used to wrap per-upload CDN AES keys (`rsaver = "1"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnsCdnRsaPublicKey {
    /// Key version identifier sent as `rsaver`.
    pub version: String,
    /// Big-endian RSA modulus bytes.
    pub modulus_be: Vec<u8>,
    /// Big-endian RSA public exponent bytes.
    pub exponent_be: Vec<u8>,
}

impl SnsCdnRsaPublicKey {
    /// Load the bundled `rsaver = "1"` SNS CDN RSA public key profile.
    pub fn default_sns_v1() -> Result<Self> {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../fixtures/sns-cdn-public-keys.json"))?;
        let profile = doc["profiles"]
            .as_array()
            .and_then(|arr| arr.iter().find(|p| p["version"].as_str() == Some("1")))
            .ok_or_else(|| anyhow::anyhow!("Missing default SNS CDN RSA v1 profile"))?;
        let modulus_hex = profile["modulusHex"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing SNS CDN RSA modulus"))?;
        let exponent_hex = profile["exponentHex"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Missing SNS CDN RSA exponent"))?;
        let key = Self {
            version: "1".to_string(),
            modulus_be: hex::decode(modulus_hex)?,
            exponent_be: hex::decode(exponent_hex)?,
        };
        ensure!(
            !key.version.is_empty() && key.modulus_be.len() >= 128 && !key.exponent_be.is_empty(),
            "Invalid SNS CDN RSA key"
        );
        Ok(key)
    }
}

/// Per-upload 16-byte AES-128 key + RSA-wrapped `rsavalue`.
pub struct SnsCdnUploadKey {
    /// Random 16-byte AES-128 key (zeroized on drop).
    pub key: [u8; 16],
    /// Key version (`rsaver`).
    pub rsa_version: String,
    /// RSA PKCS#1 v1.5 wrapped key bytes (`rsavalue`).
    pub rsa_wrapped: Vec<u8>,
}

impl Drop for SnsCdnUploadKey {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

struct OsGetRandom;
impl rand_core::RngCore for OsGetRandom {
    fn next_u32(&mut self) -> u32 {
        let mut buf = [0u8; 4];
        self.fill_bytes(&mut buf);
        u32::from_le_bytes(buf)
    }
    fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        self.fill_bytes(&mut buf);
        u64::from_le_bytes(buf)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        getrandom::fill(dest).expect("OS RNG unavailable");
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> std::result::Result<(), rand_core::Error> {
        getrandom::fill(dest).map_err(|e| {
            let code = std::num::NonZeroU32::new(e.raw_os_error().unwrap_or(1) as u32)
                .unwrap_or_else(|| std::num::NonZeroU32::new(1).unwrap());
            rand_core::Error::from(code)
        })
    }
}
impl rand_core::CryptoRng for OsGetRandom {}

impl SnsCdnUploadKey {
    /// Generate a fresh 16-byte AES-128 key and wrap it under `rsa`.
    pub fn generate(rsa: &SnsCdnRsaPublicKey) -> Result<Self> {
        use rsa::traits::PublicKeyParts;
        let mut key = [0u8; 16];
        getrandom::fill(&mut key).map_err(|_| anyhow::anyhow!("OS RNG unavailable"))?;
        let n = BigUint::from_bytes_be(&rsa.modulus_be);
        let e = BigUint::from_bytes_be(&rsa.exponent_be);
        let pub_key = RsaPublicKey::new(n, e).map_err(|_| anyhow::anyhow!("invalid_rsa_key"))?;
        ensure!(
            pub_key.size() == rsa.modulus_be.len(),
            "invalid_rsa_modulus"
        );
        let mut rng = OsGetRandom;
        let rsa_wrapped = pub_key
            .encrypt(&mut rng, Pkcs1v15Encrypt, &key)
            .map_err(|_| anyhow::anyhow!("rsa_encrypt_failed"))?;
        Ok(Self {
            key,
            rsa_version: rsa.version.clone(),
            rsa_wrapped,
        })
    }
}

impl SnsCdnUploadKey {
    /// Raw 16-byte AES key.
    pub fn key_bytes(&self) -> &[u8; 16] {
        &self.key
    }
    /// RSA PKCS#1 v1.5 wrapped key bytes (`rsavalue`).
    pub fn rsa_value(&self) -> &[u8] {
        &self.rsa_wrapped
    }
}
