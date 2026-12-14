use super::{CryptoBackendError, Curve};
use aes::cipher::{
    block_padding::Pkcs7, BlockDecrypt, BlockDecryptMut, BlockEncrypt, BlockEncryptMut, KeyInit,
    KeyIvInit,
};
use aes_gcm::{
    aead::{consts::U12, AeadInPlace},
    Aes128Gcm, Aes256Gcm, AesGcm, Nonce, Tag,
};
use anyhow::{ensure, Result};
use chacha20::cipher::{StreamCipher, StreamCipherSeek};
use digest::Digest;
use hmac::{Hmac, Mac};
use md5::Md5;
use pkcs8::{DecodePublicKey, EncodePublicKey, LineEnding};
use poly1305::Poly1305;
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

type Aes192Gcm = AesGcm<aes::Aes192, U12>;
type HmacSha256 = Hmac<Sha256>;
type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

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
        self.try_fill_bytes(dest)
            .expect("OS random source unavailable");
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> std::result::Result<(), rand_core::Error> {
        getrandom::fill(dest).map_err(|_| {
            // Non-zero custom error code reserved for OS RNG failures.
            rand_core::Error::from(
                std::num::NonZeroU32::new(rand_core::Error::CUSTOM_START).unwrap(),
            )
        })
    }
}

impl rand_core::CryptoRng for OsGetRandom {}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| CryptoBackendError)?;
    Ok(b)
}

pub(crate) fn sha256_array(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

pub(crate) fn md5_array(b: &[u8]) -> [u8; 16] {
    Md5::digest(b).into()
}

pub(crate) fn hmac_sha256(key: &[u8], input: &[u8]) -> Result<Vec<u8>> {
    ensure!(!key.is_empty(), CryptoBackendError);
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    mac.update(input);
    Ok(mac.finalize().into_bytes().to_vec())
}

pub(crate) fn hmac_sha256_slices(key: &[u8], parts: &[&[u8]]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(!key.is_empty(), CryptoBackendError);
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    for part in parts {
        mac.update(part);
    }
    Ok(Zeroizing::new(mac.finalize().into_bytes().to_vec()))
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub(crate) fn gcm_seal(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    plain: &[u8],
) -> Result<(Vec<u8>, [u8; 16])> {
    ensure!(matches!(key.len(), 16 | 24 | 32), "Invalid GCM key");
    ensure!(iv.len() == 12, "Invalid GCM nonce");
    let nonce = Nonce::from_slice(iv);
    let mut out = plain.to_vec();
    let result = match key.len() {
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.encrypt_in_place_detached(nonce, aad, &mut out)
        }
        24 => {
            let cipher = Aes192Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.encrypt_in_place_detached(nonce, aad, &mut out)
        }
        32 => {
            let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.encrypt_in_place_detached(nonce, aad, &mut out)
        }
        _ => unreachable!(),
    };
    let tag = match result {
        Ok(tag) => tag,
        Err(_) => {
            out.zeroize();
            return Err(CryptoBackendError.into());
        }
    };
    Ok((out, tag.into()))
}

pub(crate) fn gcm_open(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    encrypted: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>> {
    ensure!(matches!(key.len(), 16 | 24 | 32), "Invalid GCM key");
    ensure!(iv.len() == 12 && tag.len() == 16, "Invalid GCM envelope");
    let nonce = Nonce::from_slice(iv);
    let tag = Tag::from_slice(tag);
    let mut out = encrypted.to_vec();
    let result = match key.len() {
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.decrypt_in_place_detached(nonce, aad, &mut out, tag)
        }
        24 => {
            let cipher = Aes192Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.decrypt_in_place_detached(nonce, aad, &mut out, tag)
        }
        32 => {
            let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoBackendError)?;
            cipher.decrypt_in_place_detached(nonce, aad, &mut out, tag)
        }
        _ => unreachable!(),
    };
    if result.is_err() {
        out.zeroize();
        return Err(CryptoBackendError.into());
    }
    Ok(out)
}

pub(crate) fn aes_128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Result<Vec<u8>> {
    let enc = Aes128CbcEnc::new_from_slices(key, iv).map_err(|_| CryptoBackendError)?;
    Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(plain))
}

pub(crate) fn aes_128_cbc_decrypt(
    key: &[u8; 16],
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !ciphertext.is_empty() && ciphertext.len().is_multiple_of(16),
        CryptoBackendError
    );
    let mut dec = Aes128CbcDec::new_from_slices(key, iv).map_err(|_| CryptoBackendError)?;
    let mut buf = ciphertext.to_vec();
    for chunk in buf.chunks_exact_mut(16) {
        dec.decrypt_block_mut(chunk.into());
    }
    let last_offset = buf.len() - 16;
    let keep = match unpad_pkcs7_block((&buf[last_offset..]).try_into()?) {
        Ok(n) => n,
        Err(e) => {
            buf.zeroize();
            return Err(e);
        }
    };
    buf.truncate(last_offset + keep);
    Ok(buf)
}

fn unpad_pkcs7_block(block: &[u8; 16]) -> Result<usize> {
    let pad = block[15];
    let in_range = (1u8..=16u8).fold(subtle::Choice::from(0u8), |acc, v| acc | pad.ct_eq(&v));
    let start = 16u16.wrapping_sub(u16::from(pad));
    let mut valid = in_range;
    for (i, &b) in block.iter().enumerate() {
        let lt = subtle::Choice::from(((i as u16).wrapping_sub(start) >> 15) as u8);
        let is_pad_byte = !lt;
        valid &= (!is_pad_byte) | b.ct_eq(&pad);
    }
    if bool::from(valid) {
        Ok(16 - usize::from(pad))
    } else {
        Err(CryptoBackendError.into())
    }
}

pub(crate) fn aes_128_ecb_encrypt(key: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let cipher = aes::Aes128::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    let pad = 16 - (plain.len() % 16);
    let mut out = Vec::with_capacity(plain.len() + pad);
    out.extend_from_slice(plain);
    out.resize(plain.len() + pad, pad as u8);
    for chunk in out.chunks_exact_mut(16) {
        cipher.encrypt_block(chunk.into());
    }
    Ok(out)
}

pub(crate) fn aes_128_ecb_decrypt(key: &[u8], encrypted: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !encrypted.is_empty() && encrypted.len().is_multiple_of(16),
        CryptoBackendError
    );
    let cipher = aes::Aes128::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    let mut out = encrypted.to_vec();
    for chunk in out.chunks_exact_mut(16) {
        cipher.decrypt_block(chunk.into());
    }
    let last_offset = out.len() - 16;
    let keep = match unpad_pkcs7_block((&out[last_offset..]).try_into()?) {
        Ok(n) => n,
        Err(e) => {
            out.zeroize();
            return Err(e);
        }
    };
    out.truncate(last_offset + keep);
    Ok(out)
}

pub(crate) fn aes_128_ecb_encrypt_no_pad(key: &[u8], blocks: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(blocks.len().is_multiple_of(16), CryptoBackendError);
    let cipher = aes::Aes128::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    let mut out = Zeroizing::new(blocks.to_vec());
    for chunk in out.chunks_exact_mut(16) {
        cipher.encrypt_block(chunk.into());
    }
    Ok(out)
}

pub(crate) fn aes_128_ecb_decrypt_no_pad(key: &[u8], blocks: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(blocks.len().is_multiple_of(16), CryptoBackendError);
    let cipher = aes::Aes128::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    let mut out = Zeroizing::new(blocks.to_vec());
    for chunk in out.chunks_exact_mut(16) {
        cipher.decrypt_block(chunk.into());
    }
    Ok(out)
}

pub(crate) fn tdes_ede2_ecb_encrypt_no_pad(key: &[u8; 16], blocks: &[u8]) -> Result<Vec<u8>> {
    ensure!(blocks.len().is_multiple_of(8), CryptoBackendError);
    let cipher = des::TdesEde2::new_from_slice(key).map_err(|_| CryptoBackendError)?;
    let mut out = blocks.to_vec();
    for chunk in out.chunks_exact_mut(8) {
        cipher.encrypt_block(chunk.into());
    }
    Ok(out)
}

pub(crate) struct Aes128EcbDecryptor {
    cipher: aes::Aes128,
    pending: [u8; 16],
    pending_len: usize,
    held: Option<[u8; 16]>,
    finalized: bool,
}

impl Drop for Aes128EcbDecryptor {
    fn drop(&mut self) {
        self.pending.zeroize();
        if let Some(ref mut block) = self.held {
            block.zeroize();
        }
    }
}

impl Aes128EcbDecryptor {
    pub(crate) fn new(key: &[u8]) -> Result<Self> {
        let cipher = aes::Aes128::new_from_slice(key).map_err(|_| CryptoBackendError)?;
        Ok(Self {
            cipher,
            pending: [0u8; 16],
            pending_len: 0,
            held: None,
            finalized: false,
        })
    }

    pub(crate) fn update(&mut self, input: &[u8], out: &mut [u8]) -> Result<usize> {
        ensure!(!self.finalized, CryptoBackendError);
        if input.is_empty() {
            return Ok(0);
        }
        let total = self
            .pending_len
            .checked_add(input.len())
            .ok_or(CryptoBackendError)?;
        let completed = total / 16;
        let rem_len = total % 16;
        // Hold back only the final complete block when no subsequent bytes have
        // arrived yet; any trailing byte proves every completed block precedes EOF.
        let mut emitted_blocks = usize::from(self.held.is_some());
        if completed > 0 {
            emitted_blocks += if rem_len > 0 {
                completed
            } else {
                completed - 1
            };
        }
        ensure!(out.len() >= emitted_blocks * 16, CryptoBackendError);

        let mut written = 0usize;
        if let Some(mut prev) = self.held.take() {
            self.cipher.decrypt_block((&mut prev).into());
            out[written..written + 16].copy_from_slice(&prev);
            prev.zeroize();
            written += 16;
        }
        if completed == 0 {
            self.pending[self.pending_len..self.pending_len + input.len()].copy_from_slice(input);
            self.pending_len += input.len();
            return Ok(written);
        }

        let mut cursor = input;
        if self.pending_len > 0 {
            let need = 16 - self.pending_len;
            self.pending[self.pending_len..16].copy_from_slice(&cursor[..need]);
            cursor = &cursor[need..];
            self.pending_len = 0;
            let block = self.pending;
            self.pending.zeroize();
            self.held = Some(block);
        }
        let mut chunks = cursor.chunks_exact(16);
        for chunk in &mut chunks {
            let block: [u8; 16] = chunk.try_into()?;
            if let Some(mut prev) = self.held.replace(block) {
                self.cipher.decrypt_block((&mut prev).into());
                out[written..written + 16].copy_from_slice(&prev);
                prev.zeroize();
                written += 16;
            }
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            if let Some(mut prev) = self.held.take() {
                self.cipher.decrypt_block((&mut prev).into());
                out[written..written + 16].copy_from_slice(&prev);
                prev.zeroize();
                written += 16;
            }
            self.pending[..rem.len()].copy_from_slice(rem);
            self.pending_len = rem.len();
        }
        Ok(written)
    }

    pub(crate) fn finalize(&mut self, out: &mut [u8]) -> Result<usize> {
        ensure!(!self.finalized, CryptoBackendError);
        self.finalized = true;
        ensure!(self.pending_len == 0, CryptoBackendError);
        let Some(mut last) = self.held.take() else {
            return Err(CryptoBackendError.into());
        };
        self.cipher.decrypt_block((&mut last).into());
        let plain_len = match unpad_pkcs7_block(&last) {
            Ok(n) => n,
            Err(e) => {
                last.zeroize();
                return Err(e);
            }
        };
        if out.len() < plain_len {
            last.zeroize();
            return Err(CryptoBackendError.into());
        }
        out[..plain_len].copy_from_slice(&last[..plain_len]);
        last.zeroize();
        Ok(plain_len)
    }
}

pub(crate) struct Md5Hasher(Md5);

impl Md5Hasher {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self(Md5::new()))
    }

    pub(crate) fn update(&mut self, data: &[u8]) -> Result<()> {
        self.0.update(data);
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<[u8; 16]> {
        Ok(self.0.finalize_reset().into())
    }
}

pub(crate) struct Sha256Hasher(Sha256);

impl Sha256Hasher {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self(Sha256::new()))
    }

    pub(crate) fn update(&mut self, data: &[u8]) -> Result<()> {
        self.0.update(data);
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<[u8; 32]> {
        Ok(self.0.finalize_reset().into())
    }
}

pub(crate) fn chacha20_xor(
    key: &[u8; 32],
    nonce: [u8; 8],
    counter: u64,
    input: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let mut iv = Zeroizing::new([0u8; 16]);
    iv[..8].copy_from_slice(&counter.to_le_bytes());
    iv[8..].copy_from_slice(&nonce);
    // OpenSSL EVP_chacha20 interprets the 16-byte IV as a 32-bit LE block
    // counter followed by a 96-bit nonce (RFC 8439).
    let block_counter = u32::from_le_bytes(iv[..4].try_into()?);
    let mut cipher = chacha20::ChaCha20::new(key.into(), (&iv[4..16]).into());
    cipher.seek(u64::from(block_counter) * 64);
    let mut out = Zeroizing::new(input.to_vec());
    cipher
        .try_apply_keystream(&mut out)
        .map_err(|_| CryptoBackendError)?;
    Ok(out)
}

pub(crate) fn poly1305_mac(key: &[u8; 32], parts: &[&[u8]]) -> Result<[u8; 16]> {
    let total: usize = parts.iter().map(|p| p.len()).sum();
    let mut message = Zeroizing::new(Vec::with_capacity(total));
    for part in parts {
        message.extend_from_slice(part);
    }
    let tag = Poly1305::new(key.into()).compute_unpadded(&message);
    Ok(tag.into())
}

pub(crate) fn generate_rsa_1024_public_pem() -> Result<Vec<u8>> {
    let mut rng = OsGetRandom;
    let private = rsa::RsaPrivateKey::new(&mut rng, 1024).map_err(|_| CryptoBackendError)?;
    let public = rsa::RsaPublicKey::from(&private);
    let pem = public
        .to_public_key_pem(LineEnding::LF)
        .map_err(|_| CryptoBackendError)?;
    Ok(pem.into_bytes())
}

pub(crate) fn rsa_pkcs1v15_encrypt(modulus: &[u8], exponent: u32, plain: &[u8]) -> Result<Vec<u8>> {
    let key = rsa::RsaPublicKey::new(
        rsa::BigUint::from_bytes_be(modulus),
        rsa::BigUint::from(exponent),
    )
    .map_err(|_| CryptoBackendError)?;
    let mut rng = OsGetRandom;
    let encrypted = key
        .encrypt(&mut rng, rsa::Pkcs1v15Encrypt, plain)
        .map_err(|_| CryptoBackendError)?;
    Ok(encrypted)
}

pub(crate) enum Ecdh {
    P224(p224::SecretKey),
    P256(p256::SecretKey),
}

impl Ecdh {
    pub(crate) fn generate(curve: Curve) -> Result<Self> {
        let mut rng = OsGetRandom;
        Ok(match curve {
            Curve::P224 => Self::P224(p224::SecretKey::random(&mut rng)),
            Curve::P256 => Self::P256(p256::SecretKey::random(&mut rng)),
        })
    }

    pub(crate) fn from_private(curve: Curve, private: &[u8]) -> Result<Self> {
        ensure!(!private.is_empty(), CryptoBackendError);
        match curve {
            Curve::P224 => {
                ensure!(private.len() <= 28, CryptoBackendError);
                let mut padded = Zeroizing::new([0u8; 28]);
                padded[28 - private.len()..].copy_from_slice(private);
                let key = p224::SecretKey::from_slice(&*padded).map_err(|_| CryptoBackendError)?;
                Ok(Self::P224(key))
            }
            Curve::P256 => {
                ensure!(private.len() <= 32, CryptoBackendError);
                let mut padded = Zeroizing::new([0u8; 32]);
                padded[32 - private.len()..].copy_from_slice(private);
                let key = p256::SecretKey::from_slice(&*padded).map_err(|_| CryptoBackendError)?;
                Ok(Self::P256(key))
            }
        }
    }

    pub(crate) fn public(&self) -> Result<Vec<u8>> {
        use p256::elliptic_curve::sec1::ToEncodedPoint;
        Ok(match self {
            Self::P224(key) => key.public_key().to_encoded_point(false).as_bytes().to_vec(),
            Self::P256(key) => key.public_key().to_encoded_point(false).as_bytes().to_vec(),
        })
    }

    pub(crate) fn derive(&self, point: &[u8]) -> Result<Vec<u8>> {
        match self {
            Self::P224(key) => {
                let peer =
                    p224::PublicKey::from_sec1_bytes(point).map_err(|_| CryptoBackendError)?;
                let shared = p224::ecdh::diffie_hellman(key.to_nonzero_scalar(), peer.as_affine());
                Ok(shared.raw_secret_bytes().to_vec())
            }
            Self::P256(key) => {
                let peer =
                    p256::PublicKey::from_sec1_bytes(point).map_err(|_| CryptoBackendError)?;
                let shared = p256::ecdh::diffie_hellman(key.to_nonzero_scalar(), peer.as_affine());
                Ok(shared.raw_secret_bytes().to_vec())
            }
        }
    }
}

pub(crate) fn verify_signature(pem: &str, data: &[u8], signature: &[u8]) -> Result<()> {
    use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
    let key = VerifyingKey::from_public_key_pem(pem)
        .map_err(|_| anyhow::anyhow!("Unsupported signature pin curve"))?;
    let sig = Signature::from_der(signature).map_err(|_| CryptoBackendError)?;
    // Accept both low-S and high-S DER ECDSA signatures, matching OpenSSL's
    // ECDSA_verify behavior against pinned server certificates.
    let normalized = sig.normalize_s().unwrap_or(sig);
    key.verify(data, &normalized)
        .map_err(|_| anyhow::anyhow!("Pinned server signature verification failed"))?;
    Ok(())
}

#[cfg(test)]
pub(crate) struct TestP256Signer {
    key: p256::ecdsa::SigningKey,
}

#[cfg(test)]
impl TestP256Signer {
    pub(crate) fn generate() -> Result<Self> {
        let mut rng = OsGetRandom;
        Ok(Self {
            key: p256::ecdsa::SigningKey::random(&mut rng),
        })
    }

    pub(crate) fn public_pem(&self) -> Result<String> {
        self.key
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .map_err(|_| CryptoBackendError.into())
    }

    pub(crate) fn sign_sha256(&self, data: &[u8]) -> Result<Vec<u8>> {
        use p256::ecdsa::{signature::Signer, DerSignature};
        let sig: DerSignature = self.key.sign(data);
        Ok(sig.as_bytes().to_vec())
    }
}

/// Known-answer tests. Every expected value is copied from the public
/// standard cited above it; none is produced by this crate.
#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        hex::decode(text).unwrap()
    }

    #[test]
    fn sha256_matches_rfc_6234_one_shot_and_streaming() {
        // RFC 6234 section 8.5, SHA-256 tests 1 and 2 (the FIPS 180 examples).
        for (message, digest) in [
            (
                &b"abc"[..],
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                &b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"[..],
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ] {
            assert_eq!(hex::encode(sha256_array(message)), digest);
            let mut hasher = Sha256Hasher::new().unwrap();
            for chunk in message.chunks(13) {
                hasher.update(chunk).unwrap();
            }
            assert_eq!(hex::encode(hasher.finish().unwrap()), digest);
        }
    }

    #[test]
    fn md5_matches_the_rfc_1321_test_suite_one_shot_and_streaming() {
        // RFC 1321 appendix A.5.
        for (message, digest) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            assert_eq!(hex::encode(md5_array(message.as_bytes())), digest);
            let mut hasher = Md5Hasher::new().unwrap();
            for chunk in message.as_bytes().chunks(13) {
                hasher.update(chunk).unwrap();
            }
            assert_eq!(hex::encode(hasher.finish().unwrap()), digest);
        }
    }

    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        // RFC 4231 sections 4.2, 4.3 and 4.7 (test cases 1, 2 and 6).
        let long_key = [0xaa; 131];
        for (key, data, mac) in [
            (
                &[0x0b; 20][..],
                &b"Hi There"[..],
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                &b"Jefe"[..],
                &b"what do ya want for nothing?"[..],
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                &long_key[..],
                &b"Test Using Larger Than Block-Size Key - Hash Key First"[..],
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ] {
            assert_eq!(hex::encode(hmac_sha256(key, data).unwrap()), mac);
            let (head, tail) = data.split_at(data.len() / 2);
            let parts: &[&[u8]] = &[head, &[], tail];
            assert_eq!(hex::encode(&*hmac_sha256_slices(key, parts).unwrap()), mac);
        }
        assert!(hmac_sha256(b"", b"x").is_err());
        assert!(hmac_sha256_slices(b"", &[b"x"]).is_err());
    }

    #[test]
    fn aes_128_and_192_gcm_match_the_gcm_specification() {
        // McGrew and Viega, "The Galois/Counter Mode of Operation (GCM)",
        // appendix B, test cases 3 and 4 (AES-128), 9 and 10 (AES-192).
        let plain = unhex(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
             1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
        );
        let aad = unhex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let iv = unhex("cafebabefacedbaddecaf888");
        let key_128 = unhex("feffe9928665731c6d6a8f9467308308");
        let key_192 = unhex("feffe9928665731c6d6a8f9467308308feffe9928665731c");
        let cipher_128 = unhex(
            "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e\
             21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985",
        );
        let cipher_192 = unhex(
            "3980ca0b3c00e841eb06fac4872a2757859e1ceaa6efd984628593b40ca1e19c\
             7d773d00c144c525ac619d18c84a3f4718e2448b2fe324d9ccda2710acade256",
        );
        for (key, aad, length, cipher, tag) in [
            (
                &key_128,
                &[][..],
                64,
                &cipher_128,
                "4d5c2af327cd64a62cf35abd2ba6fab4",
            ),
            (
                &key_128,
                &aad[..],
                60,
                &cipher_128,
                "5bc94fbc3221a5db94fae95ae7121a47",
            ),
            (
                &key_192,
                &[][..],
                64,
                &cipher_192,
                "9924a7c8587336bfb118024db8674a14",
            ),
            (
                &key_192,
                &aad[..],
                60,
                &cipher_192,
                "2519498e80f1478f37ba55bd6d27618c",
            ),
        ] {
            let (sealed, sealed_tag) = gcm_seal(key, &iv, aad, &plain[..length]).unwrap();
            assert_eq!(sealed, cipher[..length]);
            assert_eq!(hex::encode(sealed_tag), tag);
            assert_eq!(
                gcm_open(key, &iv, aad, &sealed, &sealed_tag).unwrap(),
                plain[..length]
            );
            let mut bad_tag = sealed_tag;
            bad_tag[0] ^= 1;
            assert!(gcm_open(key, &iv, aad, &sealed, &bad_tag).is_err());
            assert!(gcm_open(key, &iv, b"other", &sealed, &sealed_tag).is_err());
        }
        // Only 128-, 192-, and 256-bit keys and 96-bit nonces are accepted.
        assert!(gcm_seal(&[0u8; 15], &iv, &aad, b"x").is_err());
        assert!(gcm_seal(&[0u8; 40], &iv, &aad, b"x").is_err());
        assert!(gcm_seal(&key_128, &[0u8; 11], &aad, b"x").is_err());
    }

    /// NIST SP 800-38A appendix F: the key and four plaintext blocks shared
    /// by the AES-128 example vectors.
    const SP800_38A_KEY: &str = "2b7e151628aed2a6abf7158809cf4f3c";
    const SP800_38A_PLAIN: &str =
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51\
         30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710";

    #[test]
    fn aes_128_cbc_matches_sp_800_38a() {
        // NIST SP 800-38A appendix F.2.1 (CBC-AES128.Encrypt). The standard
        // has no padding, so the vector is the prefix before the PKCS#7 block.
        let key: [u8; 16] = unhex(SP800_38A_KEY).try_into().unwrap();
        let iv: [u8; 16] = unhex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap();
        let plain = unhex(SP800_38A_PLAIN);
        let cipher = unhex(
            "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2\
             73bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7",
        );
        let sealed = aes_128_cbc_encrypt(&key, &iv, &plain).unwrap();
        assert_eq!(sealed.len(), 80);
        assert_eq!(sealed[..64], cipher);
        assert_eq!(aes_128_cbc_decrypt(&key, &iv, &sealed).unwrap(), plain);
        // The unpadded vector decrypts to a last block that is not padding.
        assert!(aes_128_cbc_decrypt(&key, &iv, &cipher).is_err());
        assert!(aes_128_cbc_decrypt(&key, &iv, &sealed[..79]).is_err());
        assert!(aes_128_cbc_decrypt(&key, &iv, &[]).is_err());
    }

    #[test]
    fn aes_128_ecb_matches_sp_800_38a_one_shot_and_streaming() {
        // NIST SP 800-38A appendix F.1.1 (ECB-AES128.Encrypt).
        let key = unhex(SP800_38A_KEY);
        let plain = unhex(SP800_38A_PLAIN);
        let cipher = unhex(
            "3ad77bb40d7a3660a89ecaf32466ef97f5d3d58503b9699de785895a96fdbaaf\
             43b1cd7f598ece23881b00e3ed0306887b0c785e27e8ad3f8223207104725dd4",
        );
        assert_eq!(*aes_128_ecb_encrypt_no_pad(&key, &plain).unwrap(), cipher);
        assert!(aes_128_ecb_encrypt_no_pad(&key, &plain[..15]).is_err());
        let sealed = aes_128_ecb_encrypt(&key, &plain).unwrap();
        assert_eq!(sealed.len(), 80);
        assert_eq!(sealed[..64], cipher);
        assert_eq!(aes_128_ecb_decrypt(&key, &sealed).unwrap(), plain);
        // The unpadded vector decrypts to a last block that is not padding.
        assert!(aes_128_ecb_decrypt(&key, &cipher).is_err());
        assert!(aes_128_ecb_decrypt(&key, &sealed[..79]).is_err());

        // Streaming decryption in chunks that do not align with blocks.
        for step in [1usize, 7, 15, 16, 17, 64, sealed.len()] {
            let mut decryptor = Aes128EcbDecryptor::new(&key).unwrap();
            let mut out = Vec::new();
            let mut buffer = vec![0u8; step + 32];
            for chunk in sealed.chunks(step) {
                let written = decryptor.update(chunk, &mut buffer).unwrap();
                out.extend_from_slice(&buffer[..written]);
            }
            let written = decryptor.finalize(&mut buffer).unwrap();
            out.extend_from_slice(&buffer[..written]);
            assert_eq!(out, plain, "step={step}");
        }
        let mut buffer = [0u8; 96];
        let mut unpadded = Aes128EcbDecryptor::new(&key).unwrap();
        unpadded.update(&cipher, &mut buffer).unwrap();
        assert!(unpadded.finalize(&mut buffer).is_err());
        let mut truncated = Aes128EcbDecryptor::new(&key).unwrap();
        assert_eq!(truncated.update(&sealed[..15], &mut buffer).unwrap(), 0);
        assert!(truncated.finalize(&mut buffer).is_err());
    }

    /// One party of a published key agreement: private scalar and the
    /// affine coordinates of its public point.
    struct Party {
        private: &'static str,
        x: &'static str,
        y: &'static str,
    }

    fn uncompressed(party: &Party) -> Vec<u8> {
        [vec![0x04], unhex(party.x), unhex(party.y)].concat()
    }

    fn compressed(party: &Party) -> Vec<u8> {
        let odd = unhex(party.y).last().unwrap() & 1;
        [vec![0x02 | odd], unhex(party.x)].concat()
    }

    #[test]
    fn ecdh_p224_and_p256_match_published_key_agreements() {
        for (curve, a, b, shared) in [
            // RFC 5114 appendix A.5, 224-bit random ECP group.
            (
                Curve::P224,
                Party {
                    private: "b558eb6c288da707bbb4f8fbae2ab9e9cb62e3bc5c7573e22e26d37f",
                    x: "49dfef309f81488c304cff5ab3ee5a2154367dc7833150e0a51f3eeb",
                    y: "4f2b5ee45762c4f654c1a0c67f54cf88b016b51bce3d7c228d57adb4",
                },
                Party {
                    private: "ac3b1add3d9770e6f6a708ee9f3b8e0ab3b480e9f27f85c88b5e6d18",
                    x: "6b3ac96a8d0cde6a5599be8032edf10c162d0a8ad219506dcd42a207",
                    y: "d491be99c213a7d1ca3706debfe305f361afcbb33e2609c8b1618ad5",
                },
                "52272f50f46f4edc9151569092f46df2d96ecc3b6dc1714a4ea949fa",
            ),
            // RFC 5903 section 8.1, 256-bit random ECP group.
            (
                Curve::P256,
                Party {
                    private: "c88f01f510d9ac3f70a292daa2316de544e9aab8afe84049c62a9c57862d1433",
                    x: "dad0b65394221cf9b051e1feca5787d098dfe637fc90b9ef945d0c3772581180",
                    y: "5271a0461cdb8252d61f1c456fa3e59ab1f45b33accf5f58389e0577b8990bb3",
                },
                Party {
                    private: "c6ef9c5d78ae012a011164acb397ce2088685d8f06bf9be0b283ab46476bee53",
                    x: "d12dfb5289c8d4f81208b70270398c342296970a0bccb74c736fc7554494bf63",
                    y: "56fbf3ca366cc23e8157854c13c58d6aac23f046ada30f8353e74f33039872ab",
                },
                "d6840f6b42f6edafd13116e0e12565202fef8e9ece7dce03812464d04b9442de",
            ),
        ] {
            let shared = unhex(shared);
            let key_a = Ecdh::from_private(curve, &unhex(a.private)).unwrap();
            let key_b = Ecdh::from_private(curve, &unhex(b.private)).unwrap();
            assert_eq!(key_a.public().unwrap(), uncompressed(&a));
            assert_eq!(key_b.public().unwrap(), uncompressed(&b));
            assert_eq!(key_a.derive(&uncompressed(&b)).unwrap(), shared);
            assert_eq!(key_b.derive(&uncompressed(&a)).unwrap(), shared);
            // A compressed SEC1 peer point names the same point.
            assert_eq!(key_a.derive(&compressed(&b)).unwrap(), shared);
            assert_eq!(key_b.derive(&compressed(&a)).unwrap(), shared);

            // With the scalar 1 the shared point is the peer's point, so the
            // secret is its x-coordinate at the curve's full width. A short
            // scalar is read as a big-endian integer.
            let width = shared.len();
            let one = Ecdh::from_private(curve, &[1]).unwrap();
            for scalar in [&[1][..], &[1, 123][..], &[0x07; 28][..]] {
                let peer = Ecdh::from_private(curve, scalar).unwrap().public().unwrap();
                assert_eq!(peer.len(), 1 + 2 * width);
                assert_eq!(one.derive(&peer).unwrap(), peer[1..=width]);
            }

            // Empty, zero, not below the group order, and oversized scalars.
            let oversized = [vec![0u8; width], vec![1u8]].concat();
            for scalar in [&[][..], &[0][..], &vec![0xff; width][..], &oversized[..]] {
                assert!(Ecdh::from_private(curve, scalar).is_err());
            }
            // Empty, the point at infinity, truncated, and not on the curve.
            let off_curve = [vec![0x04], vec![0u8; 2 * width]].concat();
            for point in [&[][..], &[0x00][..], &[0x04, 1, 2][..], &off_curve[..]] {
                assert!(key_a.derive(point).is_err());
            }
            let generated = Ecdh::generate(curve).unwrap();
            assert_eq!(
                generated.derive(&uncompressed(&a)).unwrap(),
                key_a.derive(&generated.public().unwrap()).unwrap()
            );
        }
    }

    /// DER `INTEGER` holding the unsigned big-endian `value`.
    fn der_integer(value: &[u8]) -> Vec<u8> {
        let mut body: Vec<u8> = value.iter().copied().skip_while(|b| *b == 0).collect();
        if body.first().is_none_or(|b| b & 0x80 != 0) {
            body.insert(0, 0);
        }
        [vec![0x02, body.len() as u8], body].concat()
    }

    /// DER `ECDSA-Sig-Value` (RFC 3279 section 2.2.3) for `r` and `s`.
    fn der_signature(r: &str, s: &str) -> Vec<u8> {
        let body = [der_integer(&unhex(r)), der_integer(&unhex(s))].concat();
        [vec![0x30, body.len() as u8], body].concat()
    }

    /// PEM `SubjectPublicKeyInfo` (RFC 7468 section 13) around `der`.
    fn public_key_pem(der: &[u8]) -> String {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::STANDARD.encode(der);
        let mut pem = String::from("-----BEGIN PUBLIC KEY-----\n");
        for line in encoded.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).unwrap());
            pem.push('\n');
        }
        pem.push_str("-----END PUBLIC KEY-----\n");
        pem
    }

    const INVALID_SIGNATURE: [u8; 8] = [0x30, 0x06, 0x02, 0x01, 1, 0x02, 0x01, 1];

    #[test]
    fn ecdsa_p256_verification_matches_rfc_6979_for_low_and_high_s() {
        // RFC 6979 appendix A.2.5: the P-256 public key and its SHA-256
        // signatures. The signature of "sample" has s above half the group
        // order (high-S); the signature of "test" has s below it (low-S).
        let point = [
            vec![0x04],
            unhex("60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6"),
            unhex("7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"),
        ]
        .concat();
        let pem = p256::PublicKey::from_sec1_bytes(&point)
            .unwrap()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let sample = der_signature(
            "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716",
            "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8",
        );
        let test = der_signature(
            "f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d38367",
            "019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083",
        );
        verify_signature(&pem, b"sample", &sample).unwrap();
        verify_signature(&pem, b"test", &test).unwrap();

        let failed = "Pinned server signature verification failed";
        for (message, signature) in [(&b"test"[..], &sample), (&b"sample"[..], &test)] {
            let error = verify_signature(&pem, message, signature).unwrap_err();
            assert_eq!(error.to_string(), failed);
        }
        let mut tampered = test.clone();
        *tampered.last_mut().unwrap() ^= 1;
        let error = verify_signature(&pem, b"test", &tampered).unwrap_err();
        assert_eq!(error.to_string(), failed);
        assert!(verify_signature(&pem, b"test", &test[..test.len() - 1]).is_err());

        // A generated key's own signatures verify, and no others.
        let signer = TestP256Signer::generate().unwrap();
        let signer_pem = signer.public_pem().unwrap();
        let signature = signer.sign_sha256(b"synthetic transcript").unwrap();
        verify_signature(&signer_pem, b"synthetic transcript", &signature).unwrap();
        assert!(verify_signature(&signer_pem, b"another transcript", &signature).is_err());
        assert!(verify_signature(&pem, b"synthetic transcript", &signature).is_err());
    }

    #[test]
    fn signature_pins_must_be_p256_keys_and_the_shipped_pins_parse() {
        let unsupported = "Unsupported signature pin curve";
        let rsa_pem = String::from_utf8(generate_rsa_1024_public_pem().unwrap()).unwrap();
        // SubjectPublicKeyInfo for id-ecPublicKey on secp224r1 (RFC 5480
        // section 2.1.1.1), holding the RFC 5114 appendix A.5 point.
        let p224_der = [
            unhex("304e301006072a8648ce3d020106052b81040021033a0004"),
            unhex("49dfef309f81488c304cff5ab3ee5a2154367dc7833150e0a51f3eeb"),
            unhex("4f2b5ee45762c4f654c1a0c67f54cf88b016b51bce3d7c228d57adb4"),
        ]
        .concat();
        for pem in [rsa_pem, public_key_pem(&p224_der)] {
            let error = verify_signature(&pem, b"msg", &INVALID_SIGNATURE).unwrap_err();
            assert_eq!(error.to_string(), unsupported);
        }

        // Every pinned key parses: an invalid signature fails verification,
        // not key decoding.
        for fixture in [
            include_str!("../../fixtures/mmtls-public-keys.json"),
            include_str!("../../fixtures/business-public-keys.json"),
        ] {
            let pins: serde_json::Value = serde_json::from_str(fixture).unwrap();
            let profiles = pins["profiles"].as_array().unwrap();
            assert!(!profiles.is_empty());
            for profile in profiles {
                let pem = profile["ecdsaPEM"].as_str().unwrap();
                let error = verify_signature(pem, b"msg", &INVALID_SIGNATURE).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "Pinned server signature verification failed"
                );
            }
        }
    }

    #[test]
    fn chacha20_matches_rfc_8439() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        // RFC 8439 states a 32-bit block counter followed by a 96-bit nonce.
        // This function takes the same 16 bytes as a 64-bit little-endian
        // counter followed by a 64-bit nonce, so the first four nonce bytes
        // of the RFC are the high half of the counter here.
        let nonce = [0x00, 0x00, 0x00, 0x4a, 0x00, 0x00, 0x00, 0x00];

        // Section 2.4.2: nonce 00:00:00:00:00:00:00:4a:00:00:00:00, counter 1.
        let plain = b"Ladies and Gentlemen of the class of '99: If I could offer you \
            only one tip for the future, sunscreen would be it.";
        let cipher = unhex(
            "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0b\
             f91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d8\
             07ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab7793736\
             5af90bbf74a35be6b40b8eedf2785e42874d",
        );
        assert_eq!(plain.len(), 114);
        assert_eq!(*chacha20_xor(&key, nonce, 1, plain).unwrap(), cipher);
        assert_eq!(*chacha20_xor(&key, nonce, 1, &cipher).unwrap(), plain[..]);

        // Section 2.3.2: nonce 00:00:00:09:00:00:00:4a:00:00:00:00, block
        // count 1; the serialized block is the keystream.
        let block = unhex(
            "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e\
             d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e",
        );
        let counter = (0x0900_0000u64 << 32) | 1;
        assert_eq!(
            *chacha20_xor(&key, nonce, counter, &[0u8; 64]).unwrap(),
            block
        );
        assert!(chacha20_xor(&key, nonce, 0, &[]).unwrap().is_empty());
    }

    #[test]
    fn poly1305_matches_rfc_8439() {
        // RFC 8439 section 2.5.2.
        let key: [u8; 32] =
            unhex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b")
                .try_into()
                .unwrap();
        let message = b"Cryptographic Forum Research Group";
        let tag = "a8061dc1305136c6c22b8baf0c0127a9";
        assert_eq!(hex::encode(poly1305_mac(&key, &[message]).unwrap()), tag);
        // The parts are authenticated as one message, wherever they split.
        for split in [0, 1, 15, 16, 17, 33, 34] {
            let (head, tail) = message.split_at(split);
            let parts: &[&[u8]] = &[head, &[], tail];
            assert_eq!(hex::encode(poly1305_mac(&key, parts).unwrap()), tag);
        }
    }

    #[test]
    fn generated_rsa_public_key_is_a_1024_bit_spki_pem() {
        use rsa::traits::PublicKeyParts;
        let pem = String::from_utf8(generate_rsa_1024_public_pem().unwrap()).unwrap();
        assert!(pem.starts_with("-----BEGIN PUBLIC KEY-----\n"));
        let key = rsa::RsaPublicKey::from_public_key_pem(&pem).unwrap();
        assert_eq!(key.size() * 8, 1024);
    }
}
