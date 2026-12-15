//! A safe SipHash-1-3 keyed by the host's seed, so attacker-chosen table keys cannot be
//! made to collide. `RandomState` and `DefaultHasher` are banned in this crate.

use std::hash::{BuildHasher, Hasher};

/// SipHash-1-3 over a byte stream, fed byte by byte (table keys are a few bytes, interned rarely).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SeededSip13 {
    v0: u64,
    v1: u64,
    v2: u64,
    v3: u64,
    tail: u64,
    ntail: u32,
    length: u64,
}

impl SeededSip13 {
    /// A hasher with the two 64-bit SipHash keys.
    pub(crate) fn with_keys(k0: u64, k1: u64) -> SeededSip13 {
        SeededSip13 {
            v0: k0 ^ 0x736f_6d65_7073_6575,
            v1: k1 ^ 0x646f_7261_6e64_6f6d,
            v2: k0 ^ 0x6c79_6765_6e65_7261,
            v3: k1 ^ 0x7465_6462_7974_6573,
            tail: 0,
            ntail: 0,
            length: 0,
        }
    }

    fn round(&mut self) {
        self.v0 = self.v0.wrapping_add(self.v1);
        self.v2 = self.v2.wrapping_add(self.v3);
        self.v1 = self.v1.rotate_left(13) ^ self.v0;
        self.v3 = self.v3.rotate_left(16) ^ self.v2;
        self.v0 = self.v0.rotate_left(32);
        self.v2 = self.v2.wrapping_add(self.v1);
        self.v0 = self.v0.wrapping_add(self.v3);
        self.v1 = self.v1.rotate_left(17) ^ self.v2;
        self.v3 = self.v3.rotate_left(21) ^ self.v0;
        self.v2 = self.v2.rotate_left(32);
    }

    fn absorb(&mut self, word: u64) {
        self.v3 ^= word;
        self.round();
        self.v0 ^= word;
    }
}

impl Hasher for SeededSip13 {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.tail |= u64::from(byte).wrapping_shl(self.ntail.wrapping_mul(8));
            self.ntail = self.ntail.wrapping_add(1);
            self.length = self.length.wrapping_add(1);
            if self.ntail == 8 {
                let word = self.tail;
                self.absorb(word);
                self.tail = 0;
                self.ntail = 0;
            }
        }
    }

    fn finish(&self) -> u64 {
        let mut state = *self;
        let last = (state.length & 0xff).wrapping_shl(56) | state.tail;
        state.absorb(last);
        state.v2 ^= 0xff;
        state.round();
        state.round();
        state.round();
        state.v0 ^ state.v1 ^ state.v2 ^ state.v3
    }
}

/// Builds `SeededSip13` hashers with the keys derived from the host's seed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SeededSip13Build {
    k0: u64,
    k1: u64,
}

impl SeededSip13Build {
    /// Derives both keys from `seed` with splitmix64; the same seed always gives the same keys.
    pub(crate) fn new(seed: u64) -> SeededSip13Build {
        let mut state = seed;
        let k0 = splitmix64(&mut state);
        let k1 = splitmix64(&mut state);
        SeededSip13Build { k0, k1 }
    }
}

impl BuildHasher for SeededSip13Build {
    type Hasher = SeededSip13;

    fn build_hasher(&self) -> SeededSip13 {
        SeededSip13::with_keys(self.k0, self.k1)
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ z.wrapping_shr(30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z.wrapping_shr(27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z.wrapping_shr(31)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `std`'s `DefaultHasher` is SipHash-1-3 with both keys zero: the test-only oracle.
    #[allow(clippy::disallowed_types)]
    fn std_sip13(chunks: &[&[u8]]) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        for chunk in chunks {
            hasher.write(chunk);
        }
        hasher.finish()
    }

    fn ours(chunks: &[&[u8]]) -> u64 {
        let mut hasher = SeededSip13::with_keys(0, 0);
        for chunk in chunks {
            hasher.write(chunk);
        }
        hasher.finish()
    }

    #[test]
    fn matches_std_sip13_for_every_length_up_to_forty_bytes() {
        let data: Vec<u8> = (0..40_u8)
            .map(|b| b.wrapping_mul(7).wrapping_add(3))
            .collect();
        for len in 0..=data.len() {
            let whole: &[u8] = &data[..len];
            assert_eq!(ours(&[whole]), std_sip13(&[whole]), "length {len}");
        }
    }

    #[test]
    fn matches_std_sip13_however_the_input_is_split() {
        let data: Vec<u8> = (0..29_u8).collect();
        for split in 0..=data.len() {
            let (a, b) = data.split_at(split);
            assert_eq!(ours(&[a, b]), std_sip13(&[&data]), "split at {split}");
        }
    }

    #[test]
    fn the_same_seed_hashes_the_same_and_another_seed_differs() {
        let hash = |seed: u64, bytes: &[u8]| {
            let mut hasher = SeededSip13Build::new(seed).build_hasher();
            hasher.write(bytes);
            hasher.finish()
        };
        assert_eq!(hash(1, b"abc"), hash(1, b"abc"));
        assert_ne!(hash(1, b"abc"), hash(2, b"abc"));
        assert_ne!(hash(1, b"abc"), hash(1, b"abd"));
    }

    #[test]
    fn a_zero_seed_still_gives_working_keys() {
        let mut hasher = SeededSip13Build::new(0).build_hasher();
        hasher.write(b"abc");
        let a = hasher.finish();
        let mut other = SeededSip13Build::new(0).build_hasher();
        other.write(b"abd");
        assert_ne!(a, other.finish());
    }
}
