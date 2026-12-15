//! Each dependency declared in the manifest links, with the features the engine relies on.

use proptest::prelude::*;

#[test]
fn lz4_round_trips_with_the_safe_codec() {
    let data = b"abcabcabcabc".repeat(64);
    let packed = lz4_flex::compress_prepend_size(&data);
    assert!(packed.len() < data.len());
    assert_eq!(
        lz4_flex::decompress_size_prepended(&packed).expect("valid block"),
        data
    );
}

#[test]
fn lz4_rejects_a_truncated_block() {
    let data = b"abcabcabcabc".repeat(64);
    let packed = lz4_flex::compress_prepend_size(&data);
    assert!(lz4_flex::decompress_size_prepended(&packed[..packed.len() / 2]).is_err());
}

#[test]
fn miniz_oxide_inflates_what_it_deflates() {
    let data = vec![0_u8; 4096];
    let zipped = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
    assert_eq!(
        miniz_oxide::inflate::decompress_to_vec_zlib(&zipped).expect("valid stream"),
        data
    );
}

#[test]
fn png_is_linked() {
    assert_eq!(png::BitDepth::Eight as u8, 8);
}

proptest! {
    #[test]
    fn proptest_runs(a in 0_u32..1000, b in 0_u32..1000) {
        prop_assert_eq!(a + b, b + a);
    }
}

#[test]
fn simdutf8_compat_reports_the_std_error_positions() {
    let bytes = std::hint::black_box(&b"ab\xE3\x81"[..]);
    let fast = simdutf8::compat::from_utf8(bytes).expect_err("truncated scalar");
    let std = std::str::from_utf8(bytes).expect_err("truncated scalar");
    assert_eq!(fast.valid_up_to(), std.valid_up_to());
    assert_eq!(fast.error_len(), std.error_len());
}
