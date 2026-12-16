//! Pixel kernels of frame loads and composes.
use tililix_engine::graphics::compose::{blend_pixel, blit, blit_within, fill, Mode};

#[test]
fn a_transparent_destination_takes_the_source_exactly() {
    assert_eq!(blend_pixel([9, 8, 7, 0], [1, 2, 3, 4]), [1, 2, 3, 4]);
}

// Catches: a blend that shifts the alpha by 16 instead of dividing by 0xFFFF.
#[test]
fn half_white_over_opaque_black_is_mid_grey() {
    assert_eq!(
        blend_pixel([0, 0, 0, 255], [255, 255, 255, 128]),
        [128, 128, 128, 255]
    );
}

#[test]
fn translucent_over_translucent_follows_the_reference_formula() {
    // Values of wuffs' composite_nonpremul_nonpremul_u32_axxx, worked out by hand.
    assert_eq!(
        blend_pixel([10, 20, 30, 200], [200, 100, 50, 128]),
        [117, 65, 41, 228]
    );
    assert_eq!(
        blend_pixel([100, 50, 25, 100], [200, 100, 50, 128]),
        [172, 86, 43, 178]
    );
    assert_eq!(
        blend_pixel([200, 100, 50, 64], [0, 255, 0, 100]),
        [56, 212, 14, 139]
    );
}

// Catches: a blend that weights the destination by the source alpha instead of its complement.
#[test]
fn half_white_over_opaque_black_has_the_right_alpha() {
    assert_eq!(blend_pixel([0, 0, 0, 255], [255, 255, 255, 128])[3], 255);
}

#[test]
fn an_opaque_source_replaces_and_a_transparent_one_changes_nothing() {
    assert_eq!(
        blend_pixel([5, 6, 7, 200], [10, 20, 30, 255]),
        [10, 20, 30, 255]
    );
    assert_eq!(blend_pixel([5, 6, 7, 200], [10, 20, 30, 0]), [5, 6, 7, 200]);
}

#[test]
fn blend_never_overflows_on_any_channel_extreme() {
    for d in [0u8, 1, 127, 128, 254, 255] {
        for s in [0u8, 1, 127, 128, 254, 255] {
            for da in [0u8, 1, 128, 255] {
                for sa in [0u8, 1, 128, 255] {
                    let _ = blend_pixel([d, d, d, da], [s, s, s, sa]);
                }
            }
        }
    }
}

#[test]
fn overwrite_copies_and_blend_blends_a_block() {
    let mut dst = vec![0u8; 4 * 4 * 4];
    for px in dst.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 0, 0, 255]);
    }
    let src = [255u8, 255, 255, 128].repeat(4);
    assert!(blit(
        &mut dst,
        4,
        (1, 1),
        &src,
        2,
        (0, 0),
        (2, 2),
        Mode::Overwrite
    ));
    assert_eq!(&dst[(4 + 1) * 4..(4 + 1) * 4 + 4], &[255, 255, 255, 128]);
    let mut dst2 = [0u8, 0, 0, 255].repeat(16);
    assert!(blit(
        &mut dst2,
        4,
        (1, 1),
        &src,
        2,
        (0, 0),
        (2, 2),
        Mode::Blend
    ));
    assert_eq!(&dst2[(4 + 1) * 4..(4 + 1) * 4 + 4], &[128, 128, 128, 255]);
    assert_eq!(
        &dst2[0..4],
        &[0, 0, 0, 255],
        "pixels outside the block are untouched"
    );
}

#[test]
fn a_block_outside_either_buffer_is_refused_and_writes_nothing() {
    let mut dst = vec![1u8; 2 * 2 * 4];
    let src = vec![2u8; 2 * 2 * 4];
    assert!(!blit(
        &mut dst,
        2,
        (1, 1),
        &src,
        2,
        (0, 0),
        (2, 2),
        Mode::Overwrite
    ));
    assert!(!blit(
        &mut dst,
        2,
        (0, 0),
        &src,
        2,
        (1, 1),
        (2, 2),
        Mode::Overwrite
    ));
    assert!(!blit(
        &mut dst,
        2,
        (u32::MAX, 0),
        &src,
        2,
        (0, 0),
        (2, 2),
        Mode::Overwrite
    ));
    assert!(dst.iter().all(|b| *b == 1));
}

#[test]
fn blit_within_reads_the_source_before_it_is_overwritten() {
    // 4x1 row: A B C D, copy cells (0..2) onto (2..4) in the same buffer.
    let mut buf: Vec<u8> = [
        [1u8, 1, 1, 255],
        [2, 2, 2, 255],
        [3, 3, 3, 255],
        [4, 4, 4, 255],
    ]
    .concat();
    let mut scratch = Vec::new();
    assert!(blit_within(
        &mut buf,
        4,
        (2, 0),
        (0, 0),
        (2, 1),
        Mode::Overwrite,
        &mut scratch
    )
    .is_ok());
    assert_eq!(
        buf,
        [
            [1u8, 1, 1, 255],
            [2, 2, 2, 255],
            [1, 1, 1, 255],
            [2, 2, 2, 255]
        ]
        .concat()
    );
}

#[test]
fn fill_sets_every_pixel() {
    let mut buf = vec![0u8; 3 * 2 * 4];
    fill(&mut buf, [1, 2, 3, 4]);
    assert!(buf.chunks_exact(4).all(|p| p == [1, 2, 3, 4]));
}

/// The wuffs formula written out plainly: 16-bit channels, truncating divisions.
fn reference_blend(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    if dst[3] == 0 {
        return src;
    }
    let up = |v: u8| u32::from(v) * 0x101;
    let (sa, da0) = (up(src[3]), up(dst[3]));
    let ia = 0xFFFF - sa;
    let da = sa + da0 * ia / 0xFFFF;
    let mut out = [0u8; 4];
    for c in 0..3 {
        let d = up(dst[c]) * da0 / 0xFFFF;
        let v = (up(src[c]) * sa + d * ia) / 0xFFFF;
        let v = (v * 0xFFFF).checked_div(da).unwrap_or(v);
        out[c] = (v >> 8) as u8;
    }
    out[3] = (da >> 8) as u8;
    out
}

#[test]
fn the_blend_matches_the_plain_formula_for_every_alpha_pair() {
    let values = [0u8, 1, 2, 3, 63, 64, 100, 127, 128, 129, 200, 253, 254, 255];
    for da in 0..=255u8 {
        for sa in 0..=255u8 {
            for (i, &d) in values.iter().enumerate() {
                let s = values[(i * 5 + 3) % values.len()];
                let dst = [d, s, values[(i + 7) % values.len()], da];
                let src = [s, values[(i + 2) % values.len()], d, sa];
                assert_eq!(
                    blend_pixel(dst, src),
                    reference_blend(dst, src),
                    "{dst:?} {src:?}"
                );
            }
        }
    }
}
