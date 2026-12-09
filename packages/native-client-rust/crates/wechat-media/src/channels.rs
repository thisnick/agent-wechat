//! Prefix codec for WeChat Channels videos.
//!
//! A Channels video is an ordinary MP4 whose first [`CHANNELS_PREFIX_BYTES`]
//! bytes are XORed with an ISAAC64 keystream. The keystream is seeded from the
//! decimal `decode_key` the authenticated detail reply returns. Bytes after the
//! prefix are stored unchanged.
//!
//! Generate the stream once per key with [`channels_prefix_keystream`], then
//! apply it with [`apply_channels_prefix`] at each chunk's absolute file offset.
//! Never restart the generator per chunk.

/// Number of leading video bytes covered by the keystream.
pub const CHANNELS_PREFIX_BYTES: usize = 128 * 1024;

/// The complete prefix keystream for one decode key.
pub struct ChannelsPrefixStream(Box<[u8; CHANNELS_PREFIX_BYTES]>);

impl ChannelsPrefixStream {
    /// The raw keystream bytes.
    pub fn as_bytes(&self) -> &[u8; CHANNELS_PREFIX_BYTES] {
        &self.0
    }
}

impl Drop for ChannelsPrefixStream {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

impl std::fmt::Debug for ChannelsPrefixStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChannelsPrefixStream(<redacted>)")
    }
}

/// Derive the full prefix keystream for a Channels `decode_key`.
///
/// This is the first [`CHANNELS_PREFIX_BYTES`] bytes of the
/// [`Isaac64Keystream`](crate::isaac64::Isaac64Keystream) for that key.
pub fn channels_prefix_keystream(seed: u64) -> ChannelsPrefixStream {
    let mut output = Box::new([0u8; CHANNELS_PREFIX_BYTES]);
    crate::isaac64::Isaac64Keystream::new(seed).fill(&mut output[..]);
    ChannelsPrefixStream(output)
}

/// XOR the part of `data` that overlaps the encrypted prefix.
///
/// `offset` is the absolute file offset of `data[0]`. Bytes at or beyond
/// [`CHANNELS_PREFIX_BYTES`] are left unchanged, so the same call decrypts and
/// encrypts, and chunks may be any size.
pub fn apply_channels_prefix(data: &mut [u8], offset: u64, stream: &ChannelsPrefixStream) {
    let Ok(start) = usize::try_from(offset) else {
        return;
    };
    if start >= CHANNELS_PREFIX_BYTES {
        return;
    }
    let count = data.len().min(CHANNELS_PREFIX_BYTES - start);
    for (byte, key) in data[..count]
        .iter_mut()
        .zip(&stream.0[start..start + count])
    {
        *byte ^= key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn synthetic_vectors_match_the_reference_keystream() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/channels-prefix-vectors.json"
        ))
        .unwrap();
        assert_eq!(fixture["prefixBytes"], CHANNELS_PREFIX_BYTES as u64);
        let vectors = fixture["vectors"].as_array().unwrap();
        assert_eq!(vectors.len(), 5);
        for vector in vectors {
            let seed: u64 = vector["seed"].as_str().unwrap().parse().unwrap();
            let stream = channels_prefix_keystream(seed);
            let bytes = stream.as_bytes();
            assert_eq!(hex(&bytes[..64]), vector["first64Hex"], "seed {seed}");
            assert_eq!(
                hex(&bytes[2040..2064]),
                vector["bytes2040To2063Hex"],
                "seed {seed} batch boundary"
            );
            assert_eq!(
                hex(&Sha256::digest(&bytes[..])),
                vector["prefixSha256"],
                "seed {seed} full stream"
            );
        }
    }

    #[test]
    fn offsets_past_the_prefix_are_noops() {
        let stream = channels_prefix_keystream(1);
        let mut data = vec![7u8; 16];
        apply_channels_prefix(&mut data, CHANNELS_PREFIX_BYTES as u64, &stream);
        apply_channels_prefix(&mut data, u64::MAX, &stream);
        assert_eq!(data, vec![7u8; 16]);
        let mut edge = vec![0u8; 16];
        apply_channels_prefix(&mut edge, (CHANNELS_PREFIX_BYTES - 4) as u64, &stream);
        assert_eq!(&edge[..4], &stream.as_bytes()[CHANNELS_PREFIX_BYTES - 4..]);
        assert_eq!(&edge[4..], &[0u8; 12]);
        assert_eq!(format!("{stream:?}"), "ChannelsPrefixStream(<redacted>)");
    }
}
