//! Hostile inputs: NaN, infinities, huge grids, the UTF-8 surrogate hole, floods and random
//! event sequences against the plain model.

mod input_mouse_support;
mod input_support;

use input_mouse_support::{
    event, geo, gtk, modes, mods, once, run, unit, with_mods, Model, BUTTONS, FORMATS, TRACKINGS,
};
use proptest::prelude::*;
use tililix_engine::input::mouse::{
    encode_mouse, MouseButton as B, MouseFormat as F, MouseKind, MouseKind::Motion,
    MouseKind::Press, MouseKind::Release, MouseState, MouseTracking as T, MOUSE_OUT_MAX,
};

#[test]
fn nan_position_drops_the_event() {
    for t in TRACKINGS {
        for f in FORMATS {
            for b in BUTTONS {
                for kind in [Press(b), Motion(Some(b)), Motion(None)] {
                    for (x, y) in [(f32::NAN, 5.0), (5.0, f32::NAN), (f32::NAN, f32::NAN)] {
                        let mut s = MouseState::default();
                        run(
                            &event(Press(B::Left), 3.0, 3.0),
                            modes(T::Any, f),
                            unit(),
                            &mut s,
                        );
                        let before = s;
                        let out = run(&event(kind, x, y), modes(t, f), unit(), &mut s);
                        assert!(out.is_empty(), "{t:?} {f:?} {kind:?}");
                        assert_eq!(s, before, "no state change: {t:?} {f:?} {kind:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn release_removes_its_button_even_on_nan() {
    for (x, y) in [(f32::NAN, 5.0), (5.0, f32::NAN)] {
        let mut s = MouseState::default();
        let any = modes(T::Any, F::Sgr);
        run(&event(Press(B::Left), 5.0, 5.0), any, unit(), &mut s);
        let out = run(&event(Release(B::Left), x, y), any, unit(), &mut s);
        assert!(out.is_empty());
        assert!(!s.any_held());
        assert!(run(
            &event(Motion(Some(B::Left)), -1.0, -1.0),
            any,
            unit(),
            &mut s
        )
        .is_empty());
        assert_eq!(
            s.last_cell().map(|c| (c.x, c.y)),
            Some((5, 5)),
            "the dedup cell is untouched"
        );
    }
}

#[test]
fn infinities_and_huge_values_clamp() {
    let sgr = modes(T::Any, F::Sgr);
    // A release is always reported, wherever it is, so these reach the clamp.
    let cases = [
        (f32::INFINITY, f32::NEG_INFINITY, "\x1b[<0;80;1m"),
        (f32::MAX, f32::MIN, "\x1b[<0;80;1m"),
        (f32::NEG_INFINITY, f32::INFINITY, "\x1b[<0;1;24m"),
        (f32::MIN, f32::MAX, "\x1b[<0;1;24m"),
    ];
    for (x, y, want) in cases {
        assert_eq!(once(Release(B::Left), x, y, sgr, gtk()), want.as_bytes());
    }
    let pixels = once(
        Release(B::Left),
        f32::INFINITY,
        f32::NEG_INFINITY,
        modes(T::Any, F::SgrPixels),
        gtk(),
    );
    assert_eq!(pixels, b"\x1b[<0;2147483647;-2147483648m");
}

#[test]
fn negative_zero_and_subnormals_behave_as_zero() {
    let any = modes(T::Any, F::Sgr);
    let zero = once(Press(B::Left), 0.0, 0.0, any, gtk());
    assert_eq!(
        once(Press(B::Left), -0.0, f32::MIN_POSITIVE / 2.0, any, gtk()),
        zero
    );
    let px = once(
        Press(B::Left),
        -0.0,
        f32::MIN_POSITIVE / 2.0,
        modes(T::Any, F::SgrPixels),
        gtk(),
    );
    assert_eq!(px, b"\x1b[<0;0;0M", "never `-0`");
}

#[test]
fn negative_positions_in_pixel_mode_print_negative_integers() {
    let out = once(
        Release(B::Left),
        -5.0,
        -7.0,
        modes(T::Any, F::SgrPixels),
        gtk(),
    );
    assert_eq!(out, b"\x1b[<0;-5;-7m");
}

#[test]
fn utf8_format_never_forms_a_surrogate_or_three_bytes() {
    let wide = geo(70_001, 100, 1, 1);
    let m = modes(T::Any, F::Utf8);
    for col in 0..=70_000_u32 {
        let out = once(Press(B::Left), col as f32, 0.0, m, wide);
        assert!(out.len() <= 9, "{col}");
        assert_eq!(&out[..4], [0x1b, b'[', b'M', 32]);
        let tail = std::str::from_utf8(&out[4..]).expect("valid UTF-8, so no surrogate");
        let scalars: Vec<u32> = tail.chars().map(u32::from).collect();
        assert_eq!(scalars, [col.min(2014) + 33, 33], "{col}");
        assert!(
            scalars.iter().all(|c| *c <= 0x7FF),
            "two bytes at most: {col}"
        );
    }
    for row in [55_262_u32, 55_263, 57_310, 57_311, 65_535] {
        let tall = geo(100, 70_001, 1, 1);
        let out = once(Press(B::Left), 0.0, row as f32, m, tall);
        assert!(std::str::from_utf8(&out[4..]).is_ok(), "row {row}");
    }
}

#[test]
fn wide_grid_output_does_not_overflow() {
    for (sw, sh, cw, ch) in [
        (65_536, 65_536, 1, 1),
        (u32::MAX, u32::MAX, 1, 1),
        (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
    ] {
        for f in FORMATS {
            let out = once(
                Press(B::Left),
                f32::MAX,
                f32::MAX,
                modes(T::Any, f),
                geo(sw, sh, cw, ch),
            );
            assert!(out.len() <= MOUSE_OUT_MAX, "{sw} {f:?}");
            if f == F::Sgr && (sw, cw) == (u32::MAX, 1) {
                assert_eq!(
                    out, b"\x1b[<0;4294967295;4294967295M",
                    "x+1 at u32::MAX - 1, no overflow"
                );
            }
            if f == F::X10 && (sw, cw) != (u32::MAX, u32::MAX) {
                assert!(out.is_empty(), "past 222 the X10 format drops");
            }
        }
    }
    let at_65535 = once(
        Press(B::Left),
        65_535.0,
        0.0,
        modes(T::Any, F::Sgr),
        geo(65_536, 10, 1, 1),
    );
    assert_eq!(at_65535, b"\x1b[<0;65536;1M");
}

#[test]
fn the_longest_report_is_31_bytes() {
    let m = modes(T::Any, F::SgrPixels);
    let mut s = MouseState::default();
    run(&event(Press(B::Nine), 5.0, 5.0), m, gtk(), &mut s);
    let e = with_mods(
        event(Motion(Some(B::Nine)), f32::MIN, f32::MIN),
        mods(true, true, true),
    );
    let out = run(&e, m, gtk(), &mut s);
    assert_eq!(out, b"\x1b[<189;-2147483648;-2147483648M");
    assert_eq!(out.len(), 31);
    assert!(out.len() <= MOUSE_OUT_MAX);
}

#[test]
fn utf8_reports_are_at_most_nine_bytes() {
    let wide = geo(5000, 5000, 1, 1);
    let mut s = MouseState::default();
    let m = modes(T::Any, F::Utf8);
    run(&event(Press(B::Nine), 1.0, 1.0), m, wide, &mut s);
    let e = with_mods(
        event(Motion(Some(B::Nine)), 4999.0, 4999.0),
        mods(true, true, true),
    );
    assert_eq!(run(&e, m, wide, &mut s).len(), 9);
}

#[test]
fn a_flood_of_identical_motion_reports_once() {
    let mut s = MouseState::default();
    let m = modes(T::Any, F::Sgr);
    let e = event(Motion(None), 100.0, 100.0);
    let reports = (0..200_000)
        .filter(|_| !run(&e, m, gtk(), &mut s).is_empty())
        .count();
    assert_eq!(reports, 1);
}

#[test]
fn a_flood_of_presses_keeps_the_held_set_bounded_and_clearable() {
    let mut s = MouseState::default();
    let none = modes(T::None, F::Sgr);
    for round in 0..10_000_u32 {
        for b in BUTTONS {
            run(&event(Press(b), round as f32, 0.0), none, unit(), &mut s);
        }
    }
    assert_eq!(s.lowest_held(), Some(B::Left));
    for b in BUTTONS {
        run(&event(Release(b), 0.0, 0.0), none, unit(), &mut s);
    }
    assert!(!s.any_held());
}

#[test]
fn hostile_geometry_is_total() {
    let geometries = [
        geo(0, 0, 1, 1),
        geo(0, 0, u32::MAX, u32::MAX),
        geo(5, 5, 9, 9),
        geo(1, u32::MAX, u32::MAX, 1),
        geo(u32::MAX, 0, 1, u32::MAX),
    ];
    let positions = [
        -1.0,
        0.0,
        4.5,
        5.0,
        1e9,
        f32::MAX,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ];
    for g in geometries {
        for f in FORMATS {
            for x in positions {
                for y in positions {
                    let out = once(Press(B::Left), x, y, modes(T::Any, f), g);
                    assert!(out.len() <= MOUSE_OUT_MAX);
                }
            }
        }
    }
    let out = once(
        Press(B::Left),
        3.0,
        3.0,
        modes(T::Any, F::Sgr),
        geo(5, 5, 9, 9),
    );
    assert_eq!(
        out, b"\x1b[<0;1;1M",
        "a cell larger than the screen is a 1x1 grid"
    );
}

const GEOMETRIES: [(u32, u32, u32, u32); 9] = [
    (640, 384, 8, 16),
    (1000, 1000, 1, 1),
    (10, 10, 2, 2),
    (0, 0, 1, 1),
    (5, 5, 9, 9),
    (801, 603, 9, 17),
    (65_536, 65_536, 1, 1),
    (u32::MAX, u32::MAX, 1, 1),
    (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
];

const POSITIONS: [f32; 19] = [
    f32::MIN,
    -100.0,
    -0.5,
    -0.0,
    0.0,
    0.5,
    7.9,
    8.0,
    12.0,
    300.0,
    639.9,
    640.0,
    641.0,
    700.0,
    1e9,
    f32::MAX,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NAN,
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(input_support::cases()))]

    #[test]
    fn random_sequences_match_the_reference_and_stay_bounded(
        tracking in prop::sample::select(TRACKINGS.to_vec()),
        format in prop::sample::select(FORMATS.to_vec()),
        geometry in prop::sample::select(GEOMETRIES.to_vec()),
        ops in prop::collection::vec((0..10_u8, 0..12_usize, 0..8_u8, 0..19_usize, 0..19_usize), 1..64),
    ) {
        let m = modes(tracking, format);
        let g = geo(geometry.0, geometry.1, geometry.2, geometry.3);
        let (mut state, mut model) = (MouseState::default(), Model::default());
        for (op, button, bits, xi, yi) in ops {
            let b = BUTTONS[button];
            match op {
                8 => { state.forget(b); model.forget(b); continue; }
                9 => { state.reset(); model.reset(); continue; }
                _ => {}
            }
            let kind: MouseKind = match op % 4 { 0 => Press(b), 1 => Release(b), 2 => Motion(Some(b)), _ => Motion(None) };
            let e = with_mods(event(kind, POSITIONS[xi], POSITIONS[yi]), mods(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0));
            let got = encode_mouse(&e, m, g, &mut state);
            let want = model.step(&e, m, g);
            prop_assert_eq!(got.as_slice(), &want[..]);
            prop_assert!(got.len() <= MOUSE_OUT_MAX);
            prop_assert_eq!(state.any_held(), model.any_held());
            if !got.is_empty() {
                let bytes = got.as_slice();
                prop_assert_eq!(&bytes[..2], b"\x1b[");
                prop_assert!(bytes[1..].iter().all(|c| *c >= 0x20), "no control byte after the CSI: {:?}", bytes);
            }
        }
    }
}
