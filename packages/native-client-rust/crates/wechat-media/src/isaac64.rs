//! The ISAAC64 keystream WeChat's CDN media uses.
//!
//! A 64-bit key seeds the first result word; the other 255 start at zero. The
//! generator then runs Bob Jenkins' ISAAC64: result words are consumed from the
//! last to the first, and each is emitted big-endian. XORing data with the
//! stream both encrypts and decrypts it.
//!
//! Channels videos cover only a prefix with it (see [`crate::channels`]);
//! Moments images and videos may cover the whole file. Create one
//! [`Isaac64Keystream`] per key and feed it the bytes in order; never restart
//! the generator part-way through a file.

const MASK_GOLDEN: u64 = 0x9e37_79b9_7f4a_7c13;
const WORDS: usize = 256;

/// An ISAAC64 keystream for one key, generated on demand.
pub struct Isaac64Keystream {
    memory: [u64; WORDS],
    result: [u64; WORDS],
    aa: u64,
    bb: u64,
    cc: u64,
    /// Result words not yet consumed in this round; the next one is `result[left - 1]`.
    left: usize,
    /// The big-endian bytes of the word being consumed.
    word: [u8; 8],
    /// Bytes of `word` already used; 8 when a new word is needed.
    used: usize,
}

impl std::fmt::Debug for Isaac64Keystream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Isaac64Keystream(<redacted>)")
    }
}

impl Drop for Isaac64Keystream {
    fn drop(&mut self) {
        self.memory.fill(0);
        self.result.fill(0);
        self.word.fill(0);
        (self.aa, self.bb, self.cc) = (0, 0, 0);
    }
}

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

impl Isaac64Keystream {
    /// Seed the generator with a media key.
    pub fn new(seed: u64) -> Self {
        // The seeded words live in the struct, whose Drop overwrites them,
        // and the local mixing state is overwritten below. This is a best
        // effort, not a guarantee: copies left by moving the value, or
        // overwrites the compiler removes, are not covered.
        let mut stream = Self {
            memory: [0; WORDS],
            result: [0; WORDS],
            aa: 0,
            bb: 0,
            cc: 0,
            left: 0,
            word: [0; 8],
            used: 8,
        };
        stream.result[0] = seed;
        let mut state = [MASK_GOLDEN; 8];
        for _ in 0..4 {
            mix(&mut state);
        }
        for pass in 0..2 {
            for start in (0..WORDS).step_by(8) {
                for (j, word) in state.iter_mut().enumerate() {
                    let source = if pass == 0 {
                        stream.result[start + j]
                    } else {
                        stream.memory[start + j]
                    };
                    *word = word.wrapping_add(source);
                }
                mix(&mut state);
                stream.memory[start..start + 8].copy_from_slice(&state);
            }
        }
        state.fill(0);
        stream
    }

    /// One ISAAC64 round: 256 new result words.
    fn generate(&mut self) {
        self.cc = self.cc.wrapping_add(1);
        self.bb = self.bb.wrapping_add(self.cc);
        for i in 0..WORDS {
            let x = self.memory[i];
            let aa = self.aa;
            let transformed = match i % 4 {
                0 => !(aa ^ (aa << 21)),
                1 => aa ^ (aa >> 5),
                2 => aa ^ (aa << 12),
                _ => aa ^ (aa >> 33),
            };
            self.aa = transformed.wrapping_add(self.memory[(i + 128) % WORDS]);
            let y = self.memory[((x >> 3) & 255) as usize]
                .wrapping_add(self.aa)
                .wrapping_add(self.bb);
            self.memory[i] = y;
            self.bb = self.memory[((y >> 11) & 255) as usize].wrapping_add(x);
            self.result[i] = self.bb;
        }
        self.left = WORDS;
    }

    fn next_byte(&mut self) -> u8 {
        if self.used == 8 {
            if self.left == 0 {
                self.generate();
            }
            self.left -= 1;
            self.word = self.result[self.left].to_be_bytes();
            self.used = 0;
        }
        let byte = self.word[self.used];
        self.used += 1;
        byte
    }

    /// Write the next `out.len()` keystream bytes to `out`.
    pub fn fill(&mut self, out: &mut [u8]) {
        for byte in out {
            *byte = self.next_byte();
        }
    }

    /// XOR `data` with the next `data.len()` keystream bytes.
    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            *byte ^= self.next_byte();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_of_any_size_continue_one_stream() {
        let mut whole = vec![0u8; 4 * 2048];
        Isaac64Keystream::new(42).fill(&mut whole);
        let mut stream = Isaac64Keystream::new(42);
        let mut pieces = Vec::new();
        for size in [1usize, 7, 8, 9, 2040, 2048, 2047, 13] {
            let mut piece = vec![0u8; size];
            stream.fill(&mut piece);
            pieces.extend(piece);
        }
        assert_eq!(pieces, whole[..pieces.len()]);
        let plain: Vec<u8> = (0..whole.len()).map(|i| (i * 7 % 251) as u8).collect();
        let mut data = plain.clone();
        Isaac64Keystream::new(42).apply(&mut data);
        assert!(data
            .iter()
            .zip(&plain)
            .zip(&whole)
            .all(|((c, p), k)| *c == p ^ k));
        Isaac64Keystream::new(42).apply(&mut data);
        assert_eq!(data, plain);
    }

    #[test]
    fn different_keys_give_different_streams() {
        let (mut a, mut b) = ([0u8; 64], [0u8; 64]);
        Isaac64Keystream::new(1).fill(&mut a);
        Isaac64Keystream::new(2).fill(&mut b);
        assert_ne!(a, b);
    }
}
