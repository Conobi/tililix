//! Pen helpers. Key mutations: `cell_attrs` copying `Semantic::Output` into the cell; the fill keeping
//! the pen's foreground or attributes.

use super::Fx;
use crate::engine::pen::{apply_protection, apply_sgr, walks};
use crate::engine::pen::{cell_attrs, fill_of};
use crate::engine::state::Pen;
use crate::engine::state::ProtectedMode;
use crate::parser::{ProtectionOp, SepSet, SgrParams};
use crate::storage::{CellAttrs, Color, FillKind, Semantic, Style, StyleId, Underline};

#[test]
fn output_semantic_is_the_unmarked_cell() {
    // Key mutation: `cell_attrs` stores `pen.semantic` as is.
    assert_eq!(cell_attrs(&Pen::new()), CellAttrs::NONE);
}

#[test]
fn prompt_input_and_protection_carry_over() {
    let mut pen = Pen::new();
    pen.semantic = Semantic::Prompt;
    pen.protected = true;
    let a = cell_attrs(&pen);
    assert_eq!((a.semantic, a.protected), (Semantic::Prompt, true));
    pen.semantic = Semantic::Input;
    assert_eq!(cell_attrs(&pen).semantic, Semantic::Input);
}

#[test]
fn fill_keeps_only_the_background() {
    // Key mutation: the fill style is the whole pen style.
    let mut fx = Fx::new(2, 4);
    let mut pen = Pen::new();
    pen.style.set(|s| {
        s.bg = Color::Palette(4);
        s.fg = Color::Palette(1);
        s.attrs = s.attrs.with_bold(true);
    });
    let fill = fill_of(&pen, fx.screens.tables_mut(), false);
    assert_ne!(fill.style, StyleId::DEFAULT);
    let want = Style {
        bg: Color::Palette(4),
        ..Style::default()
    };
    assert_eq!(fx.screens.tables().style(fill.style), want);
    assert_eq!(fill.kind, FillKind::All);
}

#[test]
fn a_default_background_gives_the_default_style_whatever_else_is_set() {
    let mut fx = Fx::new(2, 4);
    let mut pen = Pen::new();
    pen.style.set(|s| s.attrs = s.attrs.with_inverse(true));
    let fill = fill_of(&pen, fx.screens.tables_mut(), true);
    assert_eq!(fill.style, StyleId::DEFAULT);
    assert_eq!(fill.kind, FillKind::UnprotectedOnly);
}

fn sgr(params: &[u16]) -> Style {
    let mut fx = Fx::new(2, 4);
    apply_sgr(&mut fx.term, SgrParams::new(params, SepSet(0)));
    fx.term.screen_state().pen.style.style()
}

#[test]
fn each_attribute_sets_and_clears_alone() {
    let on = |f: fn(Style) -> bool, p: &[u16]| assert!(f(sgr(p)), "{p:?}");
    on(|s| s.attrs.bold(), &[1]);
    on(|s| s.attrs.faint(), &[2]);
    on(|s| s.attrs.italic(), &[3]);
    on(|s| s.attrs.blink(), &[5]);
    on(|s| s.attrs.inverse(), &[7]);
    on(|s| s.attrs.invisible(), &[8]);
    on(|s| s.attrs.strike(), &[9]);
    on(|s| s.attrs.overline(), &[53]);
    on(|s| !s.attrs.italic(), &[3, 23]);
    on(|s| !s.attrs.inverse(), &[7, 27]);
}

#[test]
fn sgr_22_clears_bold_and_faint_together() {
    // Key mutation: 22 clears only bold.
    let s = sgr(&[1, 2, 22]);
    assert!(!s.attrs.bold() && !s.attrs.faint());
}

#[test]
fn colours_map_to_palette_and_rgb() {
    assert_eq!(sgr(&[31]).fg, Color::Palette(1));
    assert_eq!(sgr(&[91]).fg, Color::Palette(9));
    assert_eq!(sgr(&[44]).bg, Color::Palette(4));
    assert_eq!(sgr(&[38, 5, 200]).fg, Color::Palette(200));
    assert_eq!(sgr(&[38, 2, 1, 2, 3]).fg, Color::Rgb(1, 2, 3));
    assert_eq!(sgr(&[48, 2, 4, 5, 6]).bg, Color::Rgb(4, 5, 6));
    assert_eq!(sgr(&[58, 5, 3]).underline_color, Color::Palette(3));
    assert_eq!(sgr(&[31, 39]).fg, Color::Default);
    assert_eq!(sgr(&[44, 49]).bg, Color::Default);
    assert_eq!(sgr(&[58, 5, 3, 59]).underline_color, Color::Default);
}

#[test]
fn underline_kinds_come_from_the_colon_form() {
    let mut fx = Fx::new(2, 4);
    apply_sgr(&mut fx.term, SgrParams::new(&[4, 3], SepSet(1)));
    assert_eq!(
        fx.term.screen_state().pen.style.style().attrs.underline(),
        Underline::Curly
    );
    assert_eq!(sgr(&[4]).attrs.underline(), Underline::Single);
    assert_eq!(sgr(&[21]).attrs.underline(), Underline::Double);
    assert_eq!(sgr(&[4, 24]).attrs.underline(), Underline::None);
}

#[test]
fn reset_and_the_empty_list_return_to_the_default_style() {
    assert_eq!(sgr(&[1, 31, 0]), Style::default());
    assert_eq!(sgr(&[]), Style::default());
    let s = sgr(&[1, 0, 3]);
    assert!(s.attrs.italic() && !s.attrs.bold());
}

#[test]
fn reset_leaves_protection_and_semantic_alone() {
    // Key mutation: SGR 0 clears the protected flag.
    let mut fx = Fx::new(2, 4);
    apply_protection(&mut fx.term, ProtectionOp::DecOn);
    fx.term.screen_state_mut().pen.semantic = Semantic::Input;
    apply_sgr(&mut fx.term, SgrParams::new(&[0], SepSet(0)));
    let pen = &fx.term.screen_state().pen;
    assert!(pen.protected);
    assert_eq!(pen.semantic, Semantic::Input);
}

#[test]
fn protection_on_sets_the_mode_and_off_keeps_it() {
    let mut fx = Fx::new(2, 4);
    apply_protection(&mut fx.term, ProtectionOp::IsoOn);
    assert!(fx.term.screen_state().pen.protected);
    assert_eq!(fx.term.screen_state().protected_mode, ProtectedMode::Iso);
    apply_protection(&mut fx.term, ProtectionOp::IsoOff);
    assert!(!fx.term.screen_state().pen.protected);
    assert_eq!(fx.term.screen_state().protected_mode, ProtectedMode::Iso);
    apply_protection(&mut fx.term, ProtectionOp::DecOn);
    assert_eq!(fx.term.screen_state().protected_mode, ProtectedMode::Dec);
}

#[test]
fn a_no_op_sgr_keeps_the_pen_style_untouched() {
    let mut fx = Fx::new(2, 4);
    apply_sgr(&mut fx.term, SgrParams::new(&[1], SepSet(0)));
    let before = fx.term.screen_state().pen.style.clone();
    apply_sgr(&mut fx.term, SgrParams::new(&[1], SepSet(0)));
    assert_eq!(fx.term.screen_state().pen.style.style(), before.style());
}

/// The pens the equivalence tests start from: nothing set, and everything set including a link.
fn starts() -> [Style; 3] {
    let loud = Style {
        fg: Color::Rgb(1, 2, 3),
        bg: Color::Palette(200),
        underline_color: Color::Rgb(9, 8, 7),
        attrs: crate::storage::Attrs::default()
            .with_bold(true)
            .with_faint(true)
            .with_italic(true)
            .with_blink(true)
            .with_inverse(true)
            .with_invisible(true)
            .with_strike(true)
            .with_overline(true)
            .with_underline(Underline::Curly),
        link: crate::storage::LinkId::from_raw(5),
    };
    let tint = Style {
        fg: Color::Palette(4),
        ..Style::default()
    };
    [Style::default(), tint, loud]
}

fn assert_walks_agree(list: &[u16]) {
    for start in starts() {
        let (plain, groups) = walks(start, list, SepSet(0));
        assert_eq!(plain, groups, "{list:?} from {start:?}");
    }
}

#[test]
fn the_plain_walk_equals_the_group_walk_exhaustively() {
    // Codes of every class (simple, colour, unknown, above 255), every list of up to four, and every list of up
    // to six over the colour-relevant ones: cut-short and unknown-selector colours included.
    let wide: [u16; 44] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 21, 22, 23, 24, 25, 27, 28, 29, 30, 37, 38, 39, 40, 47,
        48, 49, 53, 55, 58, 59, 36, 89, 90, 96, 97, 98, 100, 107, 255, 256, 300, 1000, 65535,
    ];
    let narrow: [u16; 9] = [0, 1, 2, 5, 38, 48, 58, 255, 256];
    let mut checked = 0u64;
    let mut walk = |alphabet: &[u16], max_len: u32| {
        for len in 0..=max_len {
            for n in 0..alphabet.len().pow(len) {
                let mut rest = n;
                let list: Vec<u16> = (0..len)
                    .map(|_| {
                        let code = alphabet[rest % alphabet.len()];
                        rest /= alphabet.len();
                        code
                    })
                    .collect();
                assert_walks_agree(&list);
                checked += 1;
            }
        }
    };
    walk(&wide, 4);
    walk(&narrow, 6);
    assert!(checked > 2_500_000, "the sweep shrank: {checked}");
}

#[test]
fn the_plain_walk_equals_the_group_walk_on_the_longest_lists() {
    // The parser keeps at most 32 parameters: a full list of a colour code and its operands, repeated.
    for lead in [38u16, 48, 58, 1, 0] {
        let list: Vec<u16> = (0..32u16)
            .map(|i| if i % 4 == 0 { lead } else { i % 6 })
            .collect();
        assert_walks_agree(&list);
    }
    assert_walks_agree(&[38; 32]);
    assert_walks_agree(&[38, 2, 70000u32 as u16, 300, 255, 1]);
}

mod props {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn the_plain_walk_equals_the_group_walk(list in proptest::collection::vec(
            (0u32..400).prop_map(|n| match n {
                0..=109 => n as u16,
                110..=119 => 250 + (n - 110) as u16,
                120..=129 => u16::MAX,
                _ => (n * 163) as u16,
            }), 0..=32)) {
            assert_walks_agree(&list);
        }
    }
}
