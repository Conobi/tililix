//! The seven-byte printable test against the byte-by-byte definition.

use tililix_engine::unicode::starts_with_seven_printable;

#[test]
fn seven_printable_bytes_are_needed_to_pass() {
    assert!(starts_with_seven_printable(b"abcdefg"));
    assert!(starts_with_seven_printable(b"abcdefg\x01"));
    assert!(!starts_with_seven_printable(b"abcdef"));
    assert!(!starts_with_seven_printable(b""));
    for len in [6usize, 7, 8, 9, 16] {
        for at in 0..len {
            for v in 0..=255u8 {
                let mut buf = vec![b'a'; len];
                buf[at] = v;
                let want = len >= 7 && buf.iter().take(7).all(|b| (0x20..=0x7E).contains(b));
                assert_eq!(starts_with_seven_printable(&buf), want, "{len} {at} {v:#x}");
            }
        }
    }
}
