//! A safe SipHash-1-3 keyed by the host's seed, so attacker-chosen table keys cannot be
//! made to collide. `RandomState` and `DefaultHasher` are banned in this crate.

use std::hash::{BuildHasher, Hasher};

#[cfg(target_endian = "big")]
compile_error!("SeededSip13 pins little-endian integer feeding; its output equals the byte-wise implementation on little-endian targets only");

#[cfg(test)]
thread_local! {
    /// Hashers built on this thread: lets a test count the hashes an operation costs.
    pub(crate) static BUILT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// SipHash-1-3 over a byte stream, fed in whole words; integers are fed little-endian.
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

    /// Appends the low `n` bytes (1..=8) of `value`, little-endian; no bit of `value` is set above byte `n`.
    #[inline]
    fn push(&mut self, value: u64, n: u32) {
        self.length = self.length.wrapping_add(u64::from(n));
        let fill = self.ntail;
        let total = fill.wrapping_add(n);
        self.tail |= value.wrapping_shl(fill.wrapping_mul(8));
        if total >= 8 {
            let word = self.tail;
            self.absorb(word);
            let used = 8u32.wrapping_sub(fill);
            self.tail = if used >= 8 {
                0
            } else {
                value.wrapping_shr(used.wrapping_mul(8))
            };
            self.ntail = total.wrapping_sub(8);
        } else {
            self.ntail = total;
        }
    }
}

impl Hasher for SeededSip13 {
    fn write(&mut self, bytes: &[u8]) {
        let mut bytes = bytes;
        // Only the head that completes a pending tail goes byte by byte.
        while self.ntail != 0 {
            let Some((&byte, rest)) = bytes.split_first() else {
                return;
            };
            self.push(u64::from(byte), 1);
            bytes = rest;
        }
        let mut words = bytes.chunks_exact(8);
        for chunk in &mut words {
            let mut word = [0u8; 8];
            word.copy_from_slice(chunk);
            self.length = self.length.wrapping_add(8);
            self.absorb(u64::from_le_bytes(word));
        }
        let rest = words.remainder();
        if let Ok(n) = u32::try_from(rest.len()) {
            if n > 0 {
                let packed = rest.iter().fold((0u64, 0u32), |(acc, shift), &b| {
                    (
                        acc | u64::from(b).wrapping_shl(shift),
                        shift.wrapping_add(8),
                    )
                });
                self.push(packed.0, n);
            }
        }
    }

    fn write_u8(&mut self, i: u8) {
        self.push(u64::from(i), 1);
    }

    fn write_u16(&mut self, i: u16) {
        self.push(u64::from(i), 2);
    }

    fn write_u32(&mut self, i: u32) {
        self.push(u64::from(i), 4);
    }

    fn write_u64(&mut self, i: u64) {
        self.push(i, 8);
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
        #[cfg(test)]
        BUILT.with(|n| n.set(n.get().wrapping_add(1)));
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

    /// The previous implementation, byte by byte: the oracle for every word-feeding path.
    struct Bytewise(SeededSip13);

    impl Bytewise {
        fn new(k0: u64, k1: u64) -> Bytewise {
            Bytewise(SeededSip13::with_keys(k0, k1))
        }

        fn write(&mut self, bytes: &[u8]) {
            for &byte in bytes {
                self.0.tail |= u64::from(byte).wrapping_shl(self.0.ntail.wrapping_mul(8));
                self.0.ntail += 1;
                self.0.length += 1;
                if self.0.ntail == 8 {
                    let word = self.0.tail;
                    self.0.absorb(word);
                    self.0.tail = 0;
                    self.0.ntail = 0;
                }
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Bytes(usize),
        U8,
        U16,
        U32,
        U64,
    }

    /// The bytes an op feeds, little-endian, from a deterministic stream.
    fn payload(op: Op, seed: u64) -> Vec<u8> {
        let n = match op {
            Op::Bytes(n) => n,
            Op::U8 => 1,
            Op::U16 => 2,
            Op::U32 => 4,
            Op::U64 => 8,
        };
        (0..n)
            .map(|i| (seed.wrapping_mul(0x9E37_79B9).wrapping_add(i as u64 * 131) >> 3) as u8)
            .collect()
    }

    fn feed(h: &mut SeededSip13, op: Op, bytes: &[u8]) {
        match op {
            Op::Bytes(_) => h.write(bytes),
            Op::U8 => h.write_u8(bytes[0]),
            Op::U16 => h.write_u16(u16::from_le_bytes(bytes.try_into().unwrap())),
            Op::U32 => h.write_u32(u32::from_le_bytes(bytes.try_into().unwrap())),
            Op::U64 => h.write_u64(u64::from_le_bytes(bytes.try_into().unwrap())),
        }
    }

    const K: (u64, u64) = (0x0123_4567_89AB_CDEF, 0xFEDC_BA98_7654_3210);

    #[test]
    fn every_pending_tail_by_every_length_by_every_write_method_equals_the_bytewise_hash() {
        // Key mutation: the word-feed absorbs when `total > 8` instead of `>= 8`.
        for pending in 0..8usize {
            let prefix = payload(Op::Bytes(pending), 7);
            for op in [Op::Bytes(0), Op::U8, Op::U16, Op::U32, Op::U64] {
                let lengths: Vec<usize> = if let Op::Bytes(_) = op {
                    (0..=16).collect()
                } else {
                    vec![0]
                };
                for len in lengths {
                    let op = if let Op::Bytes(_) = op {
                        Op::Bytes(len)
                    } else {
                        op
                    };
                    let bytes = payload(op, 11);
                    let mut ours = SeededSip13::with_keys(K.0, K.1);
                    ours.write(&prefix);
                    feed(&mut ours, op, &bytes);
                    let mut reference = Bytewise::new(K.0, K.1);
                    reference.write(&prefix);
                    reference.write(&bytes);
                    assert_eq!(
                        ours.finish(),
                        reference.0.finish(),
                        "pending {pending} {op:?}"
                    );
                }
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn mixed_write_sequences_equal_the_bytewise_hash(
            ops in proptest::collection::vec((0u8..5, 0usize..20, proptest::prelude::any::<u64>()), 0..12)
        ) {
            let mut ours = SeededSip13::with_keys(K.0, K.1);
            let mut reference = Bytewise::new(K.0, K.1);
            for (kind, len, seed) in ops {
                let op = [Op::U8, Op::U16, Op::U32, Op::U64, Op::Bytes(len)][usize::from(kind)];
                let bytes = payload(op, seed);
                feed(&mut ours, op, &bytes);
                reference.write(&bytes);
            }
            proptest::prop_assert_eq!(ours.finish(), reference.0.finish());
        }
    }

    #[test]
    #[allow(clippy::disallowed_types)] // the std `DefaultHasher` is this test's oracle
    fn integer_writes_equal_the_std_oracle_with_zero_keys() {
        let mut ours = SeededSip13::with_keys(0, 0);
        let mut std_hasher = std::hash::DefaultHasher::new();
        for (i, v) in [3u64, 0xFFFF_FFFF_FFFF, 0, 7].iter().enumerate() {
            ours.write_u16(*v as u16);
            std_hasher.write(&(*v as u16).to_ne_bytes());
            ours.write_u64(*v);
            std_hasher.write(&v.to_ne_bytes());
            ours.write_u32((*v >> i) as u32);
            std_hasher.write(&((*v >> i) as u32).to_ne_bytes());
        }
        assert_eq!(ours.finish(), std_hasher.finish());
    }

    #[test]
    fn the_word_path_absorbs_whole_words_without_touching_the_tail() {
        let mut h = SeededSip13::with_keys(K.0, K.1);
        h.write_u64(0x0102_0304_0506_0708);
        assert_eq!((h.ntail, h.length), (0, 8));
        h.write_u32(1);
        h.write_u16(2);
        h.write_u8(3);
        assert_eq!((h.ntail, h.length), (7, 15));
        h.push(0xFF, 1);
        assert_eq!(h.ntail, 0, "the eighth pending byte absorbs the word");
    }
}
