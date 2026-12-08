//! Integrity of one encrypted, account-declared Favorite storage stream.
use super::crypto;
use crate::media::MAX_CDN_TRANSFER_BYTES;
use anyhow::{ensure, Result};

/// Incrementally verify one legacy Favorite original. Intermediate output is
/// unverified and may only be written to unpublished, discardable staging.
pub struct FavoriteStreamIntegrity {
    decrypt: crypto::Aes128EcbDecryptor,
    hash: crypto::Md5Hasher,
    md5: [u8; 16],
    expected: usize,
    expected_encrypted: usize,
    received: usize,
    written: usize,
}

impl FavoriteStreamIntegrity {
    /// Bind the stream to the plaintext size and digest in the authenticated
    /// Favorite declaration. Key bytes are used only by the decryptor.
    pub fn new(key: &[u8; 16], size: usize, md5: [u8; 16]) -> Result<Self> {
        ensure!(
            (1..=MAX_CDN_TRANSFER_BYTES).contains(&size),
            "Unsupported Favorite stream size"
        );
        Ok(Self {
            decrypt: crypto::Aes128EcbDecryptor::new(key)?,
            hash: crypto::Md5Hasher::new()?,
            md5,
            expected: size,
            expected_encrypted: (size / 16 + 1) * 16,
            received: 0,
            written: 0,
        })
    }

    /// Exact padded ciphertext size implied by the declared plaintext size.
    pub fn ciphertext_len(&self) -> usize {
        self.expected_encrypted
    }

    /// Decrypt the next consecutive chunk into at least `input.len() + 16`
    /// bytes of scratch memory. The output is not a verified file receipt.
    pub fn push(&mut self, input: &[u8], output: &mut [u8]) -> Result<usize> {
        ensure!(
            !input.is_empty()
                && input.len() <= self.expected_encrypted - self.received
                && output.len() >= input.len() + 16,
            "Favorite ciphertext chunk exceeds bounds"
        );
        let n = self.decrypt.update(input, output)?;
        self.received += input.len();
        self.record(&output[..n])?;
        Ok(n)
    }

    /// Verify padding, length and the complete digest. Only after this
    /// succeeds may a caller publish the matching staged file.
    pub fn finish(mut self, output: &mut [u8]) -> Result<usize> {
        ensure!(
            self.received == self.expected_encrypted && output.len() >= 16,
            "Incomplete Favorite ciphertext"
        );
        let n = self.decrypt.finalize(output)?;
        self.record(&output[..n])?;
        ensure!(
            self.written == self.expected && self.hash.finish()? == self.md5,
            "Favorite original differs from its declaration"
        );
        Ok(n)
    }

    fn record(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.len() <= self.expected - self.written,
            "Favorite plaintext exceeds declaration"
        );
        self.written += bytes.len();
        self.hash.update(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_stream_integrity_requires_complete_bound_plaintext_with_split_reads() {
        let plain = b"original structured bytes across more than one encryption block.";
        let key = [7; 16];
        let bytes = crypto::aes_128_ecb_encrypt(&key, plain).unwrap();
        for md5 in [crypto::md5_array(plain), [0; 16]] {
            let mut verifier = FavoriteStreamIntegrity::new(&key, plain.len(), md5).unwrap();
            let mut output = [0; 64];
            let mut reconstructed = vec![];
            for chunk in bytes.chunks(13) {
                let n = verifier.push(chunk, &mut output).unwrap();
                reconstructed.extend_from_slice(&output[..n]);
            }
            match verifier.finish(&mut output) {
                Ok(n) => {
                    assert_eq!(md5, crypto::md5_array(plain));
                    reconstructed.extend_from_slice(&output[..n]);
                    assert_eq!(reconstructed, plain);
                }
                Err(_) => assert_eq!(md5, [0; 16]),
            }
        }
        let mut verifier =
            FavoriteStreamIntegrity::new(&key, plain.len(), crypto::md5_array(plain)).unwrap();
        assert!(verifier.push(&bytes[..16], &mut [0; 16]).is_err());
        assert!(verifier.finish(&mut [0; 32]).is_err());
    }
}
