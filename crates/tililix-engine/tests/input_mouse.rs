//! The mouse encoder: ported Ghostty tests, the spec's edge-case catalogue, the GTK tests that
//! pin today's behaviour, and the full format x mode x button grid against the plain model.

mod input_mouse_support;

use input_mouse_support::{
    event, geo, gtk, modes, mods, once, run, unit, with_mods, Model, BUTTONS, FORMATS, TRACKINGS,
};
use tililix_engine::input::mouse::{
    encode_mouse, GridCell, MouseButton as B, MouseFormat as F, MouseKind, MouseKind::Motion,
    MouseKind::Press, MouseKind::Release, MouseState, MouseTracking as T, MOUSE_OUT_MAX,
};

const ALL_MODS: fn() -> tililix_engine::input::Mods = || mods(true, true, true);

// ---- ported from Ghostty's mouse_encode.zig -------------------------------------------

#[test]
fn x10_press_left_ignores_modifiers() {
    let e = with_mods(event(Press(B::Left), 0.0, 0.0), ALL_MODS());
    let out = run(
        &e,
        modes(T::X10, F::X10),
        unit(),
        &mut MouseState::default(),
    );
    assert_eq!(out, [0x1b, b'[', b'M', 32, 33, 33]);
}

#[test]
fn x10_ignores_release() {
    assert!(once(Release(B::Left), 0.0, 0.0, modes(T::X10, F::X10), unit()).is_empty());
}

#[test]
fn normal_ignores_motion() {
    assert!(once(
        Motion(Some(B::Left)),
        0.0,
        0.0,
        modes(T::Normal, F::Sgr),
        unit()
    )
    .is_empty());
}

#[test]
fn button_mode_requires_a_button() {
    assert!(once(Motion(None), 0.0, 0.0, modes(T::Button, F::Sgr), unit()).is_empty());
}

#[test]
fn sgr_release_keeps_the_button() {
    let out = once(Release(B::Right), 4.0, 5.0, modes(T::Any, F::Sgr), unit());
    assert_eq!(out, b"\x1b[<2;5;6m");
}

#[test]
fn sgr_motion_with_no_button_is_code_35() {
    let out = once(Motion(None), 1.0, 2.0, modes(T::Any, F::Sgr), unit());
    assert_eq!(out, b"\x1b[<35;2;3M");
}

#[test]
fn urxvt_with_modifiers() {
    let e = with_mods(event(Press(B::Left), 2.0, 3.0), ALL_MODS());
    let out = run(
        &e,
        modes(T::Any, F::Urxvt),
        unit(),
        &mut MouseState::default(),
    );
    assert_eq!(out, b"\x1b[60;3;4M");
}

#[test]
fn utf8_encodes_large_coordinates() {
    let out = once(Press(B::Left), 300.0, 400.0, modes(T::Any, F::Utf8), unit());
    assert_eq!(
        out,
        [0x1b, b'[', b'M', 32, 0xC5, 0x8D, 0xC6, 0xB1],
        "U+014D and U+01B1"
    );
}

#[test]
fn utf8_encodes_extended_buttons() {
    let out = once(Press(B::Eight), 2.0, 3.0, modes(T::Any, F::Utf8), unit());
    assert_eq!(out, "\x1b[M\u{A0}#$".as_bytes());
}

#[test]
fn x10_coordinate_limit() {
    assert!(once(Press(B::Left), 223.0, 0.0, modes(T::X10, F::X10), unit()).is_empty());
    assert!(once(Press(B::Left), 0.0, 223.0, modes(T::X10, F::X10), unit()).is_empty());
}

#[test]
fn sgr_wheel_buttons_are_64_to_67() {
    for (button, code) in [(B::Four, 64), (B::Five, 65), (B::Six, 66), (B::Seven, 67)] {
        let out = once(Press(button), 0.0, 0.0, modes(T::Any, F::Sgr), unit());
        assert_eq!(out, format!("\x1b[<{code};1;1M").as_bytes());
    }
}

#[test]
fn urxvt_release_uses_button_three() {
    let out = once(Release(B::Right), 2.0, 3.0, modes(T::Any, F::Urxvt), unit());
    assert_eq!(out, b"\x1b[35;3;4M");
}

#[test]
fn an_unsupported_button_press_is_ignored() {
    assert!(once(Press(B::Ten), 1.0, 1.0, modes(T::Any, F::Sgr), unit()).is_empty());
}

#[test]
fn sgr_pixels_use_surface_coordinates() {
    let out = once(
        Press(B::Left),
        10.0,
        20.0,
        modes(T::Any, F::SgrPixels),
        unit(),
    );
    assert_eq!(out, b"\x1b[<0;10;20M");
}

#[test]
fn sgr_pixels_release_keeps_the_button() {
    let out = once(
        Release(B::Right),
        10.0,
        20.0,
        modes(T::Any, F::SgrPixels),
        unit(),
    );
    assert_eq!(out, b"\x1b[<2;10;20m");
}

#[test]
fn a_position_equal_to_the_screen_size_is_inside_and_clamped() {
    let out = once(
        Press(B::Left),
        10.0,
        10.0,
        modes(T::Normal, F::Sgr),
        geo(10, 10, 2, 2),
    );
    assert_eq!(
        out, b"\x1b[<0;5;5M",
        "reported in Normal mode, so it is not outside"
    );
}

#[test]
fn outside_motion_without_a_held_button_is_ignored() {
    let out = once(
        Motion(Some(B::Left)),
        -1.0,
        -1.0,
        modes(T::Any, F::Sgr),
        unit(),
    );
    assert!(out.is_empty());
}

#[test]
fn outside_motion_with_a_held_button_is_reported_at_the_clamped_cell() {
    let mut s = MouseState::default();
    let any = modes(T::Any, F::Sgr);
    run(&event(Press(B::Left), 5.0, 5.0), any, unit(), &mut s);
    let out = run(
        &event(Motion(Some(B::Left)), -1.0, -1.0),
        any,
        unit(),
        &mut s,
    );
    assert_eq!(out, b"\x1b[<32;1;1M");
}

#[test]
fn motion_is_deduped_by_cell_except_in_sgr_pixels() {
    let mut s = MouseState::default();
    let motion = event(Motion(Some(B::Left)), 5.0, 6.0);
    assert!(!run(&motion, modes(T::Any, F::Sgr), unit(), &mut s).is_empty());
    assert!(run(&motion, modes(T::Any, F::Sgr), unit(), &mut s).is_empty());
    assert!(!run(&motion, modes(T::Any, F::SgrPixels), unit(), &mut s).is_empty());
    assert!(
        !run(&motion, modes(T::Any, F::SgrPixels), unit(), &mut s).is_empty(),
        "every time"
    );
}

// ---- the spec's edge-case catalogue (4.3) ---------------------------------------------

#[test]
fn tracking_none_sends_nothing_whatever_the_event() {
    for f in FORMATS {
        for b in BUTTONS {
            for kind in [Press(b), Release(b), Motion(Some(b))] {
                assert!(once(kind, 5.0, 5.0, modes(T::None, f), unit()).is_empty());
            }
        }
        assert!(once(Motion(None), 5.0, 5.0, modes(T::None, f), unit()).is_empty());
    }
}

#[test]
fn x10_drop_still_updates_last_cell() {
    let mut s = MouseState::default();
    let m = modes(T::X10, F::X10);
    let out = run(&event(Press(B::Left), 223.0, 5.0), m, unit(), &mut s);
    assert!(out.is_empty());
    assert_eq!(s.last_cell(), Some(GridCell { x: 223, y: 5 }));
}

#[test]
fn x10_press_at_cell_222_is_sent() {
    let out = once(Press(B::Left), 222.0, 5.0, modes(T::X10, F::X10), unit());
    assert_eq!(out, [0x1b, b'[', b'M', 32, 255, 38]);
}

#[test]
fn any_mode_motion_without_a_button_is_code_35_and_deduped() {
    let mut s = MouseState::default();
    let m = modes(T::Any, F::X10);
    assert_eq!(
        run(&event(Motion(None), 3.0, 4.0), m, unit(), &mut s),
        [0x1b, b'[', b'M', 67, 36, 37]
    );
    assert!(run(&event(Motion(None), 3.0, 4.0), m, unit(), &mut s).is_empty());
}

#[test]
fn button_mode_motion_needs_a_button_and_a_new_cell() {
    let mut s = MouseState::default();
    let m = modes(T::Button, F::Sgr);
    assert!(run(&event(Motion(None), 3.0, 4.0), m, unit(), &mut s).is_empty());
    assert_eq!(
        run(&event(Motion(Some(B::Left)), 3.0, 4.0), m, unit(), &mut s),
        b"\x1b[<32;4;5M"
    );
    assert!(run(&event(Motion(Some(B::Left)), 3.5, 4.5), m, unit(), &mut s).is_empty());
}

#[test]
fn dedup_does_not_apply_to_press_or_release() {
    let mut s = MouseState::default();
    let m = modes(T::Any, F::Sgr);
    for kind in [
        Press(B::Left),
        Press(B::Left),
        Release(B::Left),
        Release(B::Left),
    ] {
        assert!(!run(&event(kind, 3.0, 4.0), m, unit(), &mut s).is_empty());
    }
}

#[test]
fn a_release_outside_the_viewport_is_always_reported() {
    for t in [T::Normal, T::Button, T::Any] {
        let out = once(Release(B::Left), -5.0, -5.0, modes(t, F::Sgr), unit());
        assert_eq!(out, b"\x1b[<0;1;1m", "{t:?}");
    }
}

#[test]
fn a_press_outside_in_normal_mode_is_not_reported() {
    assert!(once(
        Press(B::Left),
        2000.0,
        2000.0,
        modes(T::Normal, F::Sgr),
        unit()
    )
    .is_empty());
    assert!(once(Press(B::Left), -1.0, 5.0, modes(T::X10, F::Sgr), unit()).is_empty());
}

#[test]
fn a_press_outside_the_viewport_counts_as_held() {
    for t in [T::Button, T::Any] {
        let out = once(Press(B::Left), 2000.0, 2000.0, modes(t, F::Sgr), unit());
        assert_eq!(
            out, b"\x1b[<0;1000;1000M",
            "{t:?}: reported at the clamped cell"
        );
    }
}

#[test]
fn button_ten_updates_last_cell_but_sends_nothing() {
    let mut s = MouseState::default();
    let out = run(
        &event(Press(B::Ten), 7.0, 9.0),
        modes(T::Any, F::Sgr),
        unit(),
        &mut s,
    );
    assert!(out.is_empty());
    assert_eq!(
        s.last_cell(),
        Some(GridCell { x: 7, y: 9 }),
        "step 4 precedes step 5"
    );
    assert!(!s.any_held());
}

#[test]
fn unreportable_buttons_do_not_make_outside_motion_report() {
    for b in [B::Unknown, B::Ten, B::Eleven] {
        let mut s = MouseState::default();
        let any = modes(T::Any, F::Sgr);
        run(&event(Press(b), 5.0, 5.0), any, unit(), &mut s);
        let out = run(
            &event(Motion(Some(B::Left)), -1.0, -1.0),
            any,
            unit(),
            &mut s,
        );
        assert!(out.is_empty(), "{b:?}");
    }
}

#[test]
fn forgetting_a_button_stops_outside_motion_reporting() {
    let mut s = MouseState::default();
    let any = modes(T::Any, F::Sgr);
    run(&event(Press(B::Left), 5.0, 5.0), any, unit(), &mut s);
    s.forget(B::Left);
    assert!(run(
        &event(Motion(Some(B::Left)), -1.0, -1.0),
        any,
        unit(),
        &mut s
    )
    .is_empty());
}

#[test]
fn legacy_and_urxvt_releases_are_code_three_whichever_button() {
    for b in [B::Left, B::Middle, B::Right, B::Four, B::Nine] {
        let x10 = once(Release(b), 1.0, 1.0, modes(T::Normal, F::X10), unit());
        assert_eq!(x10, [0x1b, b'[', b'M', 35, 34, 34], "{b:?}");
        let urxvt = once(Release(b), 1.0, 1.0, modes(T::Normal, F::Urxvt), unit());
        assert_eq!(urxvt, b"\x1b[35;2;2M", "{b:?}");
    }
}

#[test]
fn release_of_an_unreportable_button_in_a_legacy_format_is_code_three() {
    for b in [B::Unknown, B::Ten, B::Eleven] {
        let out = once(Release(b), 1.0, 1.0, modes(T::Normal, F::Urxvt), unit());
        assert_eq!(
            out, b"\x1b[35;2;2M",
            "{b:?}: libghostty resolves code 3 before the button"
        );
        let sgr = once(Release(b), 1.0, 1.0, modes(T::Normal, F::Sgr), unit());
        assert!(
            sgr.is_empty(),
            "{b:?}: SGR keeps the button, which has no code"
        );
    }
}

#[test]
fn utf8_cells_use_one_byte_up_to_94_and_two_from_95() {
    let wide = geo(3000, 100, 1, 1);
    let at = |x: f32| once(Press(B::Left), x, 0.0, modes(T::Any, F::Utf8), wide);
    assert_eq!(at(94.0).len(), 3 + 1 + 1 + 1, "x+33 = 127");
    assert_eq!(at(95.0).len(), 3 + 1 + 2 + 1, "x+33 = 128");
    let at_2014 = at(2014.0);
    assert_eq!(at_2014.len(), 3 + 1 + 2 + 1);
    assert_eq!(
        &at_2014[4..6],
        [0xDF, 0xBF],
        "U+07FF, the largest two-byte scalar"
    );
    assert_eq!(at(2015.0), at_2014, "above 2014 clamps");
    assert_eq!(at(2999.0), at_2014);
}

#[test]
fn modifiers_add_4_8_16_and_motion_adds_32() {
    let m = modes(T::Any, F::Sgr);
    let code = |mods, kind| {
        let out = run(
            &with_mods(event(kind, 1.0, 1.0), mods),
            m,
            unit(),
            &mut MouseState::default(),
        );
        String::from_utf8(out).expect("ascii")
    };
    assert_eq!(
        code(mods(true, false, false), Press(B::Left)),
        "\x1b[<4;2;2M"
    );
    assert_eq!(
        code(mods(false, true, false), Press(B::Left)),
        "\x1b[<8;2;2M"
    );
    assert_eq!(
        code(mods(false, false, true), Press(B::Left)),
        "\x1b[<16;2;2M"
    );
    assert_eq!(
        code(mods(true, true, true), Motion(Some(B::Nine))),
        "\x1b[<189;2;2M"
    );
    let side = tililix_engine::input::Mods::SHIFT_SIDE | tililix_engine::input::Mods::SUPER;
    assert_eq!(
        code(side, Press(B::Left)),
        "\x1b[<0;2;2M",
        "side bits and super change nothing"
    );
}

#[test]
fn sgr_reports_start_with_the_terminfo_kmous_prefix() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/terminfo/xterm-tililix-256color.terminfo");
    let text = std::fs::read_to_string(path).expect("the terminfo source is tracked");
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("kmous="))
        .expect("kmous");
    let value = line
        .trim()
        .trim_start_matches("kmous=")
        .trim_end_matches(',')
        .replace("\\E", "\x1b");
    let out = once(Press(B::Left), 0.0, 0.0, modes(T::Normal, F::Sgr), unit());
    assert!(out.starts_with(value.as_bytes()), "{value:?}");
}

// ---- today's GTK tests, through the engine ---------------------------------------------

#[test]
fn drag_outside_needs_a_held_button() {
    let mut s = MouseState::default();
    let m = modes(T::Button, F::Sgr);
    let drag = |s: &mut MouseState| run(&event(Motion(Some(B::Left)), 700.0, 400.0), m, gtk(), s);
    assert!(drag(&mut s).is_empty(), "no button known to be held");
    run(&event(Press(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    assert_eq!(drag(&mut s), b"\x1b[<32;80;24M");
    s.reset();
    run(&event(Release(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    assert!(drag(&mut s).is_empty(), "cleared again");
}

#[test]
fn button_event_tracking_reports_motion_only_while_a_button_is_held() {
    let mut s = MouseState::default();
    let m = modes(T::Button, F::Sgr);
    run(&event(Press(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    run(&event(Release(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    let motion = |s: &mut MouseState, x: f32| {
        let held = s.lowest_held();
        run(&event(Motion(held), x, 20.0), m, gtk(), s)
    };
    assert!(motion(&mut s, 40.0).is_empty(), "after a click");
    run(&event(Press(B::Four), 12.0, 20.0), m, gtk(), &mut s);
    run(&event(Release(B::Four), 12.0, 20.0), m, gtk(), &mut s);
    assert!(motion(&mut s, 60.0).is_empty(), "after a wheel step");
    run(&event(Press(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    assert_eq!(motion(&mut s, 80.0), b"\x1b[<32;11;2M", "a drag");
}

#[test]
fn a_wheel_step_does_not_make_later_motion_report() {
    let mut s = MouseState::default();
    let m = modes(T::Any, F::Sgr);
    run(&event(Press(B::Five), 12.0, 20.0), m, gtk(), &mut s);
    run(&event(Release(B::Five), 12.0, 20.0), m, gtk(), &mut s);
    assert!(
        run(&event(Motion(None), -3.0, 20.0), m, gtk(), &mut s).is_empty(),
        "outside, nothing held"
    );
}

#[test]
fn a_drag_past_the_pane_edge_reports_only_while_a_button_is_held() {
    let mut s = MouseState::default();
    let m = modes(T::Button, F::Sgr);
    let past = |s: &mut MouseState| {
        let held = s.lowest_held();
        run(&event(Motion(held), 700.0, 400.0), m, gtk(), s)
    };
    assert!(past(&mut s).is_empty(), "no button held");
    run(&event(Press(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    assert_eq!(past(&mut s), b"\x1b[<32;80;24M", "a drag out of the pane");
    run(&event(Release(B::Left), 12.0, 20.0), m, gtk(), &mut s);
    assert!(past(&mut s).is_empty(), "after the release");
}

#[test]
fn mouse_reports_follow_the_terminal_mode() {
    let out = once(Press(B::Left), 12.0, 20.0, modes(T::Normal, F::Sgr), gtk());
    assert!(out.starts_with(b"\x1b[<0;"), "{out:?}");
}

// ---- the grid: every format x mode x button x kind x modifiers, against the model -------

#[test]
fn every_format_mode_button_kind_and_modifier_matches_the_reference() {
    let positions = [
        (0.0, 0.0),
        (12.0, 20.0),
        (639.9, 383.9),
        (640.0, 384.0),
        (700.0, 400.0),
        (-5.0, -5.0),
    ];
    let mut cases = 0_u32;
    for t in TRACKINGS {
        for f in FORMATS {
            for b in BUTTONS {
                let kinds = [Press(b), Release(b), Motion(Some(b)), Motion(None)];
                for kind in kinds {
                    for bits in 0..8_u8 {
                        let mods = mods(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                        for (x, y) in positions {
                            for prelude in [false, true] {
                                let m = modes(t, f);
                                let (mut state, mut model) =
                                    (MouseState::default(), Model::default());
                                if prelude {
                                    let first = event(Press(B::Left), 12.0, 20.0);
                                    run(&first, m, gtk(), &mut state);
                                    model.step(&first, m, gtk());
                                }
                                let e = with_mods(event(kind, x, y), mods);
                                let got = run(&e, m, gtk(), &mut state);
                                assert_eq!(
                                    got,
                                    model.step(&e, m, gtk()),
                                    "{t:?} {f:?} {kind:?} {bits} ({x},{y}) {prelude}"
                                );
                                assert!(got.len() <= MOUSE_OUT_MAX);
                                cases += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 5 * 5 * 12 * 4 * 8 * 6 * 2);
}

#[test]
fn encode_mouse_is_a_function_of_its_inputs() {
    let e = event(Press(B::Left), 12.0, 20.0);
    let m = modes(T::Any, F::Sgr);
    let a = encode_mouse(&e, m, gtk(), &mut MouseState::default());
    let b = encode_mouse(&e, m, gtk(), &mut MouseState::default());
    assert_eq!(a, b);
    let _: MouseKind = e.kind;
}
