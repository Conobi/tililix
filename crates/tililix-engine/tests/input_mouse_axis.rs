//! `axis_to_cell`, `axis_to_pixel` and `MouseGeometry`: total, in range, monotonic, and the
//! sweep over every `f32` bit pattern.

use std::num::NonZeroU32;

use tililix_engine::input::mouse::{axis_to_cell, axis_to_pixel, MouseGeometry};

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("non-zero")
}

/// The `(cell, screen)` pairs of the sweep (spec 6.2).
const GEOMETRIES: [(u32, u32); 7] = [
    (1, 0),
    (1, 1),
    (7, 6),
    (8, 8),
    (8, 640),
    (1, u32::MAX),
    (u32::MAX, u32::MAX),
];

fn grid_count(cell: u32, screen: u32) -> u32 {
    (screen / cell).max(1)
}

/// The cell of `v`, by exact integer arithmetic: no float division or `floor`. A finite `f32`
/// is `m * 2^e` with an integer `m < 2^24`, so `floor(v / cell)` is one integer division.
/// NaN is not accepted (the sweep skips it).
fn reference_cell(v: f32, cell: u32, count: u32) -> u32 {
    let last = count - 1;
    let bits = v.to_bits();
    if bits >> 31 == 1 && v != 0.0 {
        return 0; // negative, including -inf: clamps to the first cell
    }
    let exp_field = (bits >> 23) & 0xFF;
    let frac = u128::from(bits & 0x7F_FFFF);
    if exp_field == 0xFF {
        return last; // +inf
    }
    let (m, e) = if exp_field == 0 {
        (frac, -149_i32)
    } else {
        (frac | 1 << 23, exp_field as i32 - 150)
    };
    let index: u128 = if e >= 0 {
        // Past 2^64 every cell is below it: cell * last < 2^64.
        if e >= 64 {
            return last;
        }
        (m << e) / u128::from(cell)
    } else if -e >= 24 {
        0 // m < 2^24 <= 2^-e: below one cell
    } else {
        m / (u128::from(cell) << -e)
    };
    index.min(u128::from(last)) as u32
}

/// Every `stride`-th `f32` bit pattern of one geometry: equal to the integer reference, in range, monotonic against the next
/// float, pixel conversion monotonic too.
fn sweep(cell: u32, screen: u32, stride: usize) {
    let (cell_nz, count) = (nz(cell), nz(grid_count(cell, screen)));
    for bits in (0..=u32::MAX).step_by(stride) {
        let v = f32::from_bits(bits);
        if v.is_nan() {
            continue;
        }
        let here = axis_to_cell(v, cell_nz, count);
        assert!(here < count.get(), "{v:?} gave {here} of {count}");
        assert_eq!(
            here,
            reference_cell(v, cell, count.get()),
            "{v:?} (cell {cell}, count {count}) differs from the integer reference"
        );
        if v.is_finite() {
            let up = v.next_up();
            assert!(
                here <= axis_to_cell(up, cell_nz, count),
                "{v:?} above its successor"
            );
            assert!(
                axis_to_pixel(v) <= axis_to_pixel(up),
                "{v:?} pixel above its successor"
            );
        }
    }
}

#[test]
fn mouse_axis_conversion_fast_subset() {
    for (cell, screen) in GEOMETRIES {
        // An odd stride so the sample is not all-zero mantissas; about a million values each.
        sweep(cell, screen, 4093);
    }
}

#[test]
#[ignore = "long: all 2^32 f32 patterns for 7 geometries, about 10 s each in release"]
fn mouse_axis_conversion_exhaustive() {
    for (cell, screen) in GEOMETRIES {
        sweep(cell, screen, 1);
    }
}

#[test]
fn cells_floor_and_clamp() {
    let (cell, count) = (nz(8), nz(80));
    let at = |v: f32| axis_to_cell(v, cell, count);
    assert_eq!(at(0.0), 0);
    assert_eq!(at(7.999), 0);
    assert_eq!(at(8.0), 1);
    assert_eq!(at(639.9), 79);
    assert_eq!(at(640.0), 79, "exactly the screen size is the last cell");
    assert_eq!(at(641.0), 79);
    assert_eq!(at(-1.0), 0);
    assert_eq!(at(-0.0), 0);
    assert_eq!(at(f32::MIN_POSITIVE / 2.0), 0, "a subnormal behaves as 0");
    assert_eq!(at(f32::INFINITY), 79);
    assert_eq!(at(f32::NEG_INFINITY), 0);
    assert_eq!(at(f32::MAX), 79);
    assert_eq!(at(f32::MIN), 0);
}

#[test]
fn nan_is_zero_in_both_conversions() {
    assert_eq!(axis_to_cell(f32::NAN, nz(8), nz(80)), 0);
    assert_eq!(axis_to_pixel(f32::NAN), 0);
}

#[test]
fn pixels_round_half_away_from_zero_and_saturate() {
    assert_eq!(axis_to_pixel(10.4), 10);
    assert_eq!(axis_to_pixel(10.5), 11);
    assert_eq!(axis_to_pixel(-10.5), -11);
    assert_eq!(axis_to_pixel(-0.0), 0);
    assert_eq!(axis_to_pixel(f32::MIN_POSITIVE / 2.0), 0);
    assert_eq!(axis_to_pixel(f32::INFINITY), i32::MAX);
    assert_eq!(axis_to_pixel(f32::NEG_INFINITY), i32::MIN);
    assert_eq!(axis_to_pixel(f32::MAX), i32::MAX);
    assert_eq!(axis_to_pixel(f32::MIN), i32::MIN);
}

#[test]
fn a_zero_cell_size_has_no_geometry() {
    assert!(MouseGeometry::new(640, 384, 0, 16).is_none());
    assert!(MouseGeometry::new(640, 384, 8, 0).is_none());
    assert!(MouseGeometry::new(0, 0, 0, 0).is_none());
    assert!(MouseGeometry::new(640, 384, 8, 16).is_some());
}

#[test]
fn the_grid_is_screen_over_cell_and_never_empty() {
    let grid = |sw, sh, cw, ch| {
        let g = MouseGeometry::new(sw, sh, cw, ch).expect("non-zero cells");
        (g.columns().get(), g.rows().get())
    };
    assert_eq!(grid(640, 384, 8, 16), (80, 24));
    assert_eq!(grid(0, 0, 8, 16), (1, 1), "a zero screen is a 1x1 grid");
    assert_eq!(
        grid(5, 5, 9, 9),
        (1, 1),
        "a cell larger than the screen is a 1x1 grid"
    );
    assert_eq!(grid(801, 603, 9, 17), (89, 35), "integer division");
    assert_eq!(grid(u32::MAX, u32::MAX, 1, 1), (u32::MAX, u32::MAX));
}

#[test]
fn the_integer_reference_agrees_on_boundaries() {
    // Pixels at, just below and just above each cell edge, on cell sizes that are not powers of 2.
    for cell in [1_u32, 3, 7, 8, 9, 17] {
        for k in 0..40_u32 {
            let edge = (k * cell) as f32;
            for v in [edge, edge.next_down(), edge.next_up()] {
                let want = reference_cell(v, cell, 30);
                assert_eq!(axis_to_cell(v, nz(cell), nz(30)), want, "{v:?} cell {cell}");
            }
        }
    }
}
