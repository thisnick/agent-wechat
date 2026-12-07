//! Pure-Rust RSA PKCS#1 v1.5 key wrapping for ordinary favorite storage packets.

use crate::crypto;
use anyhow::{ensure, Result};
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};
use zeroize::Zeroize;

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

pub(super) struct SnsCdnRsaPublicKey {
    version: String,
    modulus_be: Vec<u8>,
    exponent_be: Vec<u8>,
}

impl SnsCdnRsaPublicKey {
    pub(super) fn default_sns_v1() -> Result<Self> {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/sns-cdn-public-keys.json"))?;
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
        key.validate()?;
        Ok(key)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.version.is_empty()
                && self.version.len() <= 32
                && self
                    .version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-'),
            "Invalid SNS CDN RSA version"
        );
        ensure!(
            (128..=512).contains(&self.modulus_be.len()) && self.modulus_be[0] != 0,
            "Invalid SNS CDN RSA modulus"
        );
        ensure!(
            !self.exponent_be.is_empty() && self.exponent_be.len() <= 8 && self.exponent_be[0] != 0,
            "Invalid SNS CDN RSA exponent"
        );
        Ok(())
    }
}

pub(super) struct SnsCdnUploadKey {
    key: [u8; 16],
    rsa_value: Vec<u8>,
}

impl Drop for SnsCdnUploadKey {
    fn drop(&mut self) {
        self.key.zeroize();
        self.rsa_value.zeroize();
    }
}

impl SnsCdnUploadKey {
    pub(super) fn generate(rsa: &SnsCdnRsaPublicKey) -> Result<Self> {
        use rsa::traits::PublicKeyParts;

        rsa.validate()?;
        let key = crypto::random::<16>()?;
        let modulus_bytes = rsa.modulus_be.len();
        let chunk_size = modulus_bytes - 12;
        let n = BigUint::from_bytes_be(&rsa.modulus_be);
        let e = BigUint::from_bytes_be(&rsa.exponent_be);
        let pub_key = RsaPublicKey::new(n, e).map_err(|_| anyhow::anyhow!("invalid_rsa_key"))?;
        ensure!(pub_key.size() == modulus_bytes, "invalid_rsa_modulus");

        let mut rng = OsGetRandom;
        let mut rsa_value = Vec::with_capacity(key.len().div_ceil(chunk_size) * modulus_bytes);
        for chunk in key.chunks(chunk_size) {
            let encrypted = pub_key
                .encrypt(&mut rng, Pkcs1v15Encrypt, chunk)
                .map_err(|_| anyhow::anyhow!("rsa_encrypt_failed"))?;
            ensure!(
                encrypted.len() == modulus_bytes,
                "SNS RSA ciphertext width mismatch"
            );
            rsa_value.extend_from_slice(&encrypted);
        }
        Ok(Self { key, rsa_value })
    }

    pub(super) const fn key_bytes(&self) -> &[u8; 16] {
        &self.key
    }

    pub(super) fn rsa_value(&self) -> &[u8] {
        &self.rsa_value
    }
}
