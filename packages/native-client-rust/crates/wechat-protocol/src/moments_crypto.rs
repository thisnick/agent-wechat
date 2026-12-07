//! Local pure-Rust RSA PKCS#1 v1.5 and ISAAC64 (`sns_xor`) helpers for Moments.

use anyhow::{ensure, Result};
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPublicKey};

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

const MASK_GOLDEN: u64 = 0x9e37_79b9_7f4a_7c13;
const WORDS: usize = 256;

fn mix(v: &mut [u64; 8]) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *v;
    a = a.wrapping_sub(e);
    f ^= h >> 9;
    h = h.wrapping_add(a);
    b = b.wrapping_sub(f);
    g ^= a << 9;
    a = a.wrapping_add(b);
    c = c.wrapping_sub(g);
    h ^= b >> 23;
    b = b.wrapping_add(c);
    d = d.wrapping_sub(h);
    a ^= c << 15;
    c = c.wrapping_add(d);
    e = e.wrapping_sub(a);
    b ^= d >> 14;
    d = d.wrapping_add(e);
    f = f.wrapping_sub(b);
    c ^= e << 20;
    e = e.wrapping_add(f);
    g = g.wrapping_sub(c);
    d ^= f >> 17;
    f = f.wrapping_add(g);
    h = h.wrapping_sub(d);
    e ^= g << 14;
    g = g.wrapping_add(h);
    *v = [a, b, c, d, e, f, g, h];
}

pub(super) fn sns_xor(bytes: &mut [u8], seed: u64) {
    if bytes.is_empty() {
        return;
    }
    let mut result = [0u64; WORDS];
    result[0] = seed;
    let mut memory = [0u64; WORDS];
    let mut state = [MASK_GOLDEN; 8];
    for _ in 0..4 {
        mix(&mut state);
    }
    for pass in 0..2 {
        for start in (0..WORDS).step_by(8) {
            for (j, word) in state.iter_mut().enumerate() {
                let source = if pass == 0 {
                    result[start + j]
                } else {
                    memory[start + j]
                };
                *word = word.wrapping_add(source);
            }
            mix(&mut state);
            memory[start..start + 8].copy_from_slice(&state);
        }
    }
    let (mut aa, mut bb, mut cc) = (0u64, 0u64, 0u64);
    for block in bytes.chunks_mut(WORDS * 8) {
        cc = cc.wrapping_add(1);
        bb = bb.wrapping_add(cc);
        for i in 0..WORDS {
            let x = memory[i];
            let transformed = match i % 4 {
                0 => !(aa ^ (aa << 21)),
                1 => aa ^ (aa >> 5),
                2 => aa ^ (aa << 12),
                _ => aa ^ (aa >> 33),
            };
            aa = transformed.wrapping_add(memory[(i + 128) % WORDS]);
            let y = memory[((x >> 3) & 255) as usize]
                .wrapping_add(aa)
                .wrapping_add(bb);
            memory[i] = y;
            bb = memory[((y >> 11) & 255) as usize].wrapping_add(x);
            result[i] = bb;
        }
        for (chunk, word) in block.chunks_mut(8).zip(result.iter().rev()) {
            for (byte, key) in chunk.iter_mut().zip(word.to_be_bytes()) {
                *byte ^= key;
            }
        }
    }
    result.fill(0);
    memory.fill(0);
}
