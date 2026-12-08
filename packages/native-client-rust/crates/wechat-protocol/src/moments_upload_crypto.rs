//! Local pure-Rust crypto & ISAAC64 helpers for Moments (avoiding private
//! `wechat-protocol` internals).

use aes::cipher::{block_padding::Pkcs7, BlockEncrypt, BlockEncryptMut, KeyInit, KeyIvInit};
use anyhow::{ensure, Result};
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

pub(super) fn aes_128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Result<Vec<u8>> {
    let enc = Aes128CbcEnc::new_from_slices(key, iv)
        .map_err(|_| anyhow::anyhow!("invalid_aes_cbc_key"))?;
    Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(plain))
}

pub(super) fn aes_128_ecb_encrypt(key: &[u8; 16], plain: &[u8]) -> Result<Vec<u8>> {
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

#[cfg(test)]
pub(super) fn generate_rsa_1024_public_pem() -> Result<Vec<u8>> {
    use rsa::pkcs8::EncodePublicKey;
    let mut rng = OsGetRandom;
    let priv_key = rsa::RsaPrivateKey::new(&mut rng, 1024)
        .map_err(|_| anyhow::anyhow!("rsa_keygen_failed"))?;
    let pem = priv_key
        .to_public_key()
        .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
        .map_err(|_| anyhow::anyhow!("rsa_pem_encode_failed"))?;
    Ok(pem.into_bytes())
}

pub(super) fn aes_128_ecb_encrypt_no_pad(key: &[u8; 16], plain: &[u8]) -> Result<Vec<u8>> {
    ensure!(plain.len().is_multiple_of(16), "invalid_aes_ecb_block");
    let cipher =
        aes::Aes128::new_from_slice(key).map_err(|_| anyhow::anyhow!("invalid_aes_ecb_key"))?;
    let mut out = plain.to_vec();
    for chunk in out.as_chunks_mut::<16>().0 {
        cipher.encrypt_block(aes::Block::from_mut_slice(chunk));
    }
    Ok(out)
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

pub(super) fn rsa_pkcs1_v15_encrypt(
    modulus_be: &[u8],
    exponent_be: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    use rsa::traits::PublicKeyParts;
    let n = BigUint::from_bytes_be(modulus_be);
    let e = BigUint::from_bytes_be(exponent_be);
    let key = RsaPublicKey::new(n, e).map_err(|_| anyhow::anyhow!("invalid_rsa_key"))?;
    ensure!(key.size() == modulus_be.len(), "invalid_rsa_modulus");
    let mut rng = OsGetRandom;
    let out = key
        .encrypt(&mut rng, Pkcs1v15Encrypt, plaintext)
        .map_err(|_| anyhow::anyhow!("rsa_encrypt_failed"))?;
    ensure!(out.len() == modulus_be.len(), "rsa_output_length_mismatch");
    Ok(out)
}
