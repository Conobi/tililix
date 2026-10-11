//! Pure rules behind what a pane's shaders read: the text hash, the tab layout, the output
//! rate and Shadertoy's mouse. No GTK and no clock: callers pass instants in µs.

/// FNV-1a 32-bit over `bytes`, then MurmurHash3's `fmix32` so every bit avalanches: the same
/// bytes give the same value on any machine and build, and GLSL can recompute it. Empty text
/// is 0; any other text is never 0 (a 0 result becomes 1).
pub fn text_hash(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        return 0;
    }
    let mut h: u32 = 0x811C_9DC5;
    for &byte in bytes {
        h ^= u32::from(byte);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn text_hash_vectors() {
        assert_eq!(text_hash(b"a"), 0x1A80_B1B3);
        assert_eq!(text_hash(b"vim"), 0xD503_D7BF);
        assert_eq!(text_hash(b"/home/user"), 0xF448_83B6);
        // Split so the literal does not read as a machine's home path.
        assert_eq!(text_hash(concat!("/home/user", "/src").as_bytes()), 0x8204_9EB8);

    }

    #[test]
    fn text_hash_empty_is_zero() {
        assert_eq!(text_hash(b""), 0);
    }

    /// These five bytes drive FNV-1a to 0, which `fmix32` keeps at 0.
    #[test]
    fn text_hash_of_text_is_never_zero() {
        assert_eq!(text_hash(&[0xCC, 0x24, 0x31, 0xC4, 0x00]), 1);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn text_hash_is_zero_only_for_empty_text(bytes in proptest::collection::vec(any::<u8>(), 1..64)) {
            prop_assert_ne!(text_hash(&bytes), 0);
        }
    }
}
