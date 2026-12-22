//! Resolution of engine cells into the renderer's cells: pure, no GL, no display.

use std::num::NonZeroU64;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Colours, Engine, EngineConfig};
use tililix_engine::parser::Rgb;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::storage::{
    Attrs, Cell as EngineCell, CellFlags as EngineFlags, Color as EColor, Content, Size, Style,
    StyleId, Underline as EUnderline, Wide,
};
use tililix_render::compat::{
    resolve_cell, CellAttributes, CellFlags, Color, ResolvedCell, Underline,
};

fn style(f: impl FnOnce(&mut Style)) -> Style {
    let mut s = Style::default();
    f(&mut s);
    s
}

fn cell(ch: Option<char>, wide: Wide) -> EngineCell {
    let content = ch.map_or(Content::EMPTY, Content::scalar);
    EngineCell::new(content, StyleId::DEFAULT, EngineFlags::NONE.with_wide(wide))
}

fn colours() -> Colours {
    let mut c = Colours::default();
    c.palette[1] = Rgb { r: 205, g: 0, b: 0 };
    c.palette[9] = Rgb {
        r: 255,
        g: 85,
        b: 85,
    };
    c.fg = Rgb {
        r: 0xcd,
        g: 0xd6,
        b: 0xf4,
    };
    c.bg = Rgb {
        r: 0x1e,
        g: 0x1e,
        b: 0x2e,
    };
    c
}

const FG: Color = Color::Rgb(0xcd, 0xd6, 0xf4);
const BG: Color = Color::Rgb(0x1e, 0x1e, 0x2e);

fn resolve(ch: char, s: &Style) -> ResolvedCell {
    resolve_cell(&cell(Some(ch), Wide::Narrow), s, "", &colours())
}

fn attrs(a: Attrs) -> Attrs {
    a
}

#[test]
fn sgr_colours_resolve_to_rgb() {
    let s = style(|s| {
        s.fg = EColor::Palette(1);
        s.bg = EColor::Rgb(1, 2, 3);
    });
    let c = resolve('A', &s);
    assert_eq!(c.c, 'A');
    assert_eq!(c.attrs.fg, Color::Rgb(205, 0, 0));
    assert_eq!(c.attrs.bg, Color::Rgb(1, 2, 3));
    assert_eq!(c.flags, CellFlags::empty());
}

#[test]
fn plain_text_uses_the_default_foreground() {
    let c = resolve('A', &Style::default());
    assert_eq!(c.attrs.fg, FG);
    assert_eq!(c.attrs.bg, Color::Default);
    assert_eq!(c.flags, CellFlags::FG_IS_DEFAULT_FG);
}

#[test]
fn an_sgr_foreground_is_not_a_default() {
    let c = resolve('A', &style(|s| s.fg = EColor::Palette(1)));
    assert!(!c.flags.contains(CellFlags::FG_IS_DEFAULT_FG));
}

#[test]
fn bold_makes_ansi_colours_bright() {
    let s = style(|s| {
        s.fg = EColor::Palette(1);
        s.attrs = attrs(Attrs::default().with_bold(true));
    });
    let c = resolve('A', &s);
    assert_eq!(c.attrs.fg, Color::Rgb(255, 85, 85));
    assert!(c.attrs.bold);
}

#[test]
fn bold_brightens_only_ansi_0_to_7() {
    let bold = |fg| {
        resolve(
            'A',
            &style(|s| {
                s.fg = fg;
                s.attrs = Attrs::default().with_bold(true);
            }),
        )
        .attrs
        .fg
    };
    assert_eq!(bold(EColor::Palette(1)), Color::Rgb(255, 85, 85));
    assert_eq!(bold(EColor::Palette(9)), Color::Rgb(255, 85, 85));
    let p = colours().palette[200];
    assert_eq!(bold(EColor::Palette(200)), Color::Rgb(p.r, p.g, p.b));
}

#[test]
fn inverse_swaps_into_an_explicit_background() {
    let s = style(|s| {
        s.fg = EColor::Palette(1);
        s.bg = EColor::Rgb(1, 2, 3);
        s.attrs = Attrs::default().with_inverse(true);
    });
    let c = resolve('A', &s);
    assert_eq!(c.attrs.fg, Color::Rgb(1, 2, 3));
    assert_eq!(c.attrs.bg, Color::Rgb(205, 0, 0));
    assert!(!c.attrs.inverse, "inverse is already applied");
}

#[test]
fn inverse_without_colours_swaps_both_defaults() {
    let c = resolve(
        'A',
        &style(|s| s.attrs = Attrs::default().with_inverse(true)),
    );
    assert_eq!((c.attrs.fg, c.attrs.bg), (BG, FG));
    assert_eq!(
        c.flags,
        CellFlags::FG_IS_DEFAULT_BG | CellFlags::BG_IS_DEFAULT_FG
    );
}

#[test]
fn inverse_with_a_background_leaves_the_default_foreground_as_bg() {
    let s = style(|s| {
        s.bg = EColor::Rgb(1, 2, 3);
        s.attrs = Attrs::default().with_inverse(true);
    });
    let c = resolve('A', &s);
    assert_eq!(c.attrs.bg, FG);
    assert_eq!(c.flags, CellFlags::BG_IS_DEFAULT_FG);
}

#[test]
fn inverse_with_a_foreground_leaves_the_default_background_as_fg() {
    let s = style(|s| {
        s.fg = EColor::Rgb(1, 2, 3);
        s.attrs = Attrs::default().with_inverse(true);
    });
    let c = resolve('A', &s);
    assert_eq!(c.attrs.fg, BG);
    assert_eq!(c.flags, CellFlags::FG_IS_DEFAULT_BG);
}

#[test]
fn inverse_with_both_colours_has_no_default() {
    let s = style(|s| {
        s.fg = EColor::Rgb(7, 8, 9);
        s.bg = EColor::Rgb(9, 8, 7);
        s.attrs = Attrs::default().with_inverse(true);
    });
    let c = resolve('A', &s);
    assert_eq!(c.flags, CellFlags::empty());
    assert_eq!(c.attrs.fg, Color::Rgb(9, 8, 7));
    assert_eq!(c.attrs.bg, Color::Rgb(7, 8, 9));
}

#[test]
fn an_inverted_blank_cell_flags_the_default_foreground_background() {
    let inverse = style(|s| s.attrs = Attrs::default().with_inverse(true));
    let c = resolve_cell(&cell(None, Wide::Narrow), &inverse, "", &colours());
    assert_eq!(c.flags, CellFlags::BG_IS_DEFAULT_FG);
    assert_eq!(c.attrs.bg, FG);
    let c = resolve_cell(
        &cell(None, Wide::Narrow),
        &style(|s| {
            s.fg = EColor::Rgb(7, 8, 9);
            s.attrs = Attrs::default().with_inverse(true);
        }),
        "",
        &colours(),
    );
    assert_eq!(c.flags, CellFlags::empty());
    let c = resolve_cell(&cell(None, Wide::Narrow), &Style::default(), "", &colours());
    assert_eq!(c.attrs.bg, Color::Default);
}

#[test]
fn sgr_and_inverse_reach_the_default_colour_flags() {
    let flags = |s: &Style| resolve('A', s).flags;
    assert_eq!(flags(&Style::default()), CellFlags::FG_IS_DEFAULT_FG);
    assert_eq!(
        flags(&style(|s| s.fg = EColor::Palette(1))),
        CellFlags::empty()
    );
    assert_eq!(
        flags(&style(|s| s.attrs = Attrs::default().with_inverse(true))),
        CellFlags::FG_IS_DEFAULT_BG | CellFlags::BG_IS_DEFAULT_FG
    );
}

#[test]
fn decscnm_leaves_the_default_colours_unswapped() {
    // The reverse-screen mode lives in the frame's modes, not in the cell: the cell keeps the
    // scheme's own foreground and the renderer swaps once.
    let c = resolve('A', &Style::default());
    assert_eq!(c.attrs.fg, FG);
}

#[test]
fn sgr_8_conceals_and_28_reveals() {
    let hidden = resolve(
        'A',
        &style(|s| s.attrs = Attrs::default().with_invisible(true)),
    );
    assert!(hidden.attrs.invisible);
    assert_eq!(hidden.c, 'A', "the character stays for copying");
    assert!(!resolve('A', &Style::default()).attrs.invisible);
}

#[test]
fn wide_and_grapheme_cells() {
    let wide = resolve_cell(
        &cell(Some('\u{4e2d}'), Wide::Wide),
        &Style::default(),
        "",
        &colours(),
    );
    assert!(wide.flags.contains(CellFlags::WIDE_CHAR));
    let cluster = EngineCell::new(
        Content::cluster(0).expect("index"),
        StyleId::DEFAULT,
        EngineFlags::NONE,
    );
    let c = resolve_cell(&cluster, &Style::default(), "e\u{301}", &colours());
    assert_eq!(c.c, 'e');
    assert!(c.flags.contains(CellFlags::HAS_EXTRA));
    assert_eq!(c.extra.as_deref(), Some(&vec!['e', '\u{301}']));
}

#[test]
fn a_wide_character_that_wraps_leaves_a_spacer_head() {
    let head = resolve_cell(
        &cell(None, Wide::SpacerHead),
        &Style::default(),
        "",
        &colours(),
    );
    assert_eq!(head.c, '\0');
    assert!(head
        .flags
        .contains(CellFlags::WIDE_CHAR_SPACER | CellFlags::WIDE_CHAR_SPACER_HEAD));
}

#[test]
fn a_spacer_tail_is_nul_and_keeps_only_its_background() {
    let s = style(|s| {
        s.bg = EColor::Rgb(1, 2, 3);
        s.attrs = Attrs::default()
            .with_underline(EUnderline::Single)
            .with_bold(true);
    });
    let tail = resolve_cell(&cell(None, Wide::SpacerTail), &s, "", &colours());
    assert_eq!(tail.c, '\0');
    assert_eq!(tail.flags, CellFlags::WIDE_CHAR_SPACER);
    assert_eq!(
        tail.attrs,
        CellAttributes {
            bg: Color::Rgb(1, 2, 3),
            ..CellAttributes::default()
        }
    );
}

#[test]
fn underline_styles_reach_the_snapshot() {
    for (kind, want) in [
        (EUnderline::Single, Underline::Single),
        (EUnderline::Double, Underline::Double),
        (EUnderline::Curly, Underline::Curly),
        (EUnderline::Dotted, Underline::Dotted),
        (EUnderline::Dashed, Underline::Dashed),
        (EUnderline::None, Underline::None),
    ] {
        let c = resolve(
            'A',
            &style(|s| s.attrs = Attrs::default().with_underline(kind)),
        );
        assert_eq!(c.attrs.underline, want);
    }
}

#[test]
fn underline_colour_is_resolved_and_cleared() {
    let c = resolve('A', &style(|s| s.underline_color = EColor::Rgb(1, 2, 3)));
    assert_eq!(c.attrs.underline_color, Color::Rgb(1, 2, 3));
    let c = resolve('A', &style(|s| s.underline_color = EColor::Palette(1)));
    assert_eq!(c.attrs.underline_color, Color::Rgb(205, 0, 0));
    assert_eq!(
        resolve('A', &Style::default()).attrs.underline_color,
        Color::Default
    );
}

#[test]
fn a_blank_cell_keeps_only_its_background() {
    let s = style(|s| {
        s.bg = EColor::Rgb(1, 2, 3);
        s.attrs = Attrs::default()
            .with_underline(EUnderline::Single)
            .with_strike(true)
            .with_bold(true);
    });
    let c = resolve_cell(&cell(None, Wide::Narrow), &s, "", &colours());
    assert_eq!(c.c, ' ');
    assert_eq!(
        c.attrs,
        CellAttributes {
            bg: Color::Rgb(1, 2, 3),
            ..CellAttributes::default()
        }
    );
}

#[test]
fn an_erased_cell_keeps_only_its_background() {
    let erased = style(|s| s.bg = EColor::Palette(1));
    let c = resolve_cell(&cell(None, Wide::Narrow), &erased, "", &colours());
    assert_eq!(c.attrs.bg, Color::Rgb(205, 0, 0));
    assert_eq!(c.attrs.underline, Underline::None);
    assert!(!c.attrs.strikethrough);
}

#[test]
fn a_printed_space_keeps_underline_and_strike() {
    let s = style(|s| {
        s.attrs = Attrs::default()
            .with_underline(EUnderline::Single)
            .with_strike(true);
    });
    let c = resolve(' ', &s);
    assert_eq!(c.attrs.underline, Underline::Single);
    assert!(c.attrs.strikethrough);
}

#[test]
fn an_empty_cluster_text_reads_as_a_space() {
    let cluster = EngineCell::new(
        Content::cluster(0).expect("index"),
        StyleId::DEFAULT,
        EngineFlags::NONE,
    );
    let c = resolve_cell(&cluster, &Style::default(), "", &colours());
    assert_eq!(c.c, ' ');
    assert!(c.extra.is_none());
}

#[test]
fn the_engine_alone_decides_a_cells_width() {
    let c = resolve('\u{4e2d}', &Style::default());
    assert!(!c.flags.contains(CellFlags::WIDE_CHAR));
}

#[test]
fn resolved_cell_stays_within_40_bytes() {
    assert!(std::mem::size_of::<ResolvedCell>() <= 40);
}

#[test]
fn blink_and_overline_are_not_drawn_today() {
    let plain = resolve('A', &Style::default());
    let decorated = resolve(
        'A',
        &style(|s| s.attrs = Attrs::default().with_blink(true).with_overline(true)),
    );
    assert_eq!(plain, decorated);
}

/// An engine, a capture and the resolved first row of `bytes` fed to it.
fn first_row(bytes: &[u8], cols: u16) -> Vec<ResolvedCell> {
    let size = Size { rows: 1, cols };
    let mut engine = Engine::with_config(EngineConfig::new(size, NonZeroU64::MIN)).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    engine.feed(bytes, &mut fx);
    let mut frame = Frame::new();
    frame
        .begin(engine.frame_inputs(0), ViewRequest::follow(1))
        .expect("capture")
        .complete();
    frame
        .row(0)
        .cells()
        .iter()
        .map(|c| {
            resolve_cell(
                c,
                &frame.style(0, c.style()),
                frame.cluster(0, c),
                frame.colours(),
            )
        })
        .collect()
}

#[test]
fn a_link_flags_its_cells_only() {
    let row = first_row(b"\x1b]8;;http://a/\x07ab\x1b]8;;\x07c", 6);
    let linked = |i: usize| row[i].flags.contains(CellFlags::HYPERLINK);
    assert!(linked(0) && linked(1));
    assert!(!linked(2) && !linked(3));
    // a wide cell's spacer shares the style, so it carries the link too
    let row = first_row("\x1b]8;;http://a/\x07\u{4e2d}".as_bytes(), 4);
    assert!(row[0].flags.contains(CellFlags::HYPERLINK));
    assert!(row[1]
        .flags
        .contains(CellFlags::HYPERLINK | CellFlags::WIDE_CHAR_SPACER));
}
