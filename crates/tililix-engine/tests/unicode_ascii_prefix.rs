//! The shared printable-ASCII scan against the byte-by-byte definition.

use tililix_engine::unicode::printable_ascii_prefix;

fn naive(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|b| (0x20..=0x7E).contains(*b))
        .count()
}

#[test]
fn every_byte_value_at_every_position_ends_the_run_exactly_there() {
    for len in [0usize, 1, 7, 8, 9, 15, 16, 17, 31, 40] {
        for at in 0..len {
            for v in 0..=255u8 {
                let mut buf = vec![b'a'; len];
                buf[at] = v;
                assert_eq!(
                    printable_ascii_prefix(&buf),
                    naive(&buf),
                    "len {len} at {at} byte {v:#x}"
                );
            }
        }
    }
}

#[test]
fn random_buffers_match_the_definition() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..20_000 {
        let len = usize::try_from(next() % 70).unwrap_or(0);
        let buf: Vec<u8> = (0..len)
            .map(|_| match next() % 8 {
                0 => u8::try_from(next() % 256).unwrap_or(0),
                _ => u8::try_from(0x20 + next() % 0x5F).unwrap_or(b'a'),
            })
            .collect();
        assert_eq!(printable_ascii_prefix(&buf), naive(&buf), "{buf:?}");
    }
}
