//! Colour rules of one frame: the colour each default role takes (tinted background, DECSCNM
//! swap), inverse through the vt cell flags, dim, unfocused effects, and the pond rule.

use tililix_vt::snapshot::{Rgb, SnapshotColors};
use tililix_vt::{Cell, CellFlags, Color};

use super::apply_unfocused_effects;
use crate::types::{FrameParams, SearchColors, SrgbAlpha, UnfocusedEffects};

/// One cell's colours, straight sRGB plus an alpha byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CellColors {
    /// Text and decoration colour after inverse, DECSCNM, dim and effects; a change breaks runs.
    pub fg: [u8; 4],
    /// Underline colour: the SGR 58 colour with dim and effects (never inverted), else `fg`.
    pub underline: [u8; 4],
    /// Background instance colour; `None` lets the clear show through.
    pub bg: Option<[u8; 4]>,
    /// Opaque colour under the cell before effects: the block cursor redraws its glyph in it.
    pub plain_bg: [u8; 3],
    /// What a glyph anchored here is drawn over (the cell background as drawn, else the
    /// clear colour with its alpha); the luminance correction blends against it.
    pub under: [u8; 4],
}

/// The frame-wide colour roles, built once per frame from the snapshot and the params.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FramePalette {
    default_fg: [u8; 3],
    default_bg: [u8; 3],
    /// The default-fg role before tint (snapshot colours, DECSCNM swap applied).
    plain_fg: [u8; 3],
    /// The base's colour before tint: the snapshot background, its foreground under DECSCNM.
    scheme_bg: [u8; 3],
    clear_alpha: f32,
    cursor: [u8; 3],
    effects: UnfocusedEffects,
    redacted: bool,
    /// Search highlight colours, as given (no effects).
    search: SearchColors,
}

impl FramePalette {
    /// Default fg from the snapshot, default bg from `params.background` (tinted, always
    /// filled), swapped whenever DECSCNM is on: the snapshot's colours never reflect reverse
    /// screen. Effects only when unfocused.
    pub(super) fn new(colors: &SnapshotColors, reverse_video: bool, params: &FrameParams) -> Self {
        let (fg, bg) = (rgb(colors.foreground), params.background.rgb);
        let (default_fg, default_bg) = if reverse_video { (bg, fg) } else { (fg, bg) };
        let scheme = rgb(colors.background);
        let (plain_fg, scheme_bg) = if reverse_video {
            (scheme, fg)
        } else {
            (fg, scheme)
        };
        let effects = if params.focused {
            UnfocusedEffects::default()
        } else {
            params.unfocused
        };
        Self {
            default_fg,
            default_bg,
            plain_fg,
            scheme_bg,
            clear_alpha: params.background.alpha,
            cursor: colors.cursor.map_or(default_fg, rgb),
            effects,
            redacted: apply_unfocused_effects([0.0; 3], 1.0, effects).2,
            search: params.search_colors,
        }
    }

    /// Viewport clear: the default background role with the pane's opacity.
    pub(super) fn clear(&self) -> SrgbAlpha {
        SrgbAlpha {
            rgb: self.default_bg,
            alpha: self.clear_alpha,
        }
    }

    /// Default foreground role, opaque, no effects (URL underline).
    pub(super) fn default_fg(&self) -> [u8; 4] {
        opaque(self.default_fg)
    }

    /// OSC 12 colour, else the default fg role, with unfocused effects.
    pub(super) fn cursor(&self) -> [u8; 4] {
        self.with_effects(self.cursor, 1.0)
    }

    /// Whether the cell's background before tint and effects is the base's colour before
    /// tint: a default background, an explicit colour equal to it, or (`BG_IS_DEFAULT_FG`) the
    /// untinted default-fg role equal to it. Selection plays no part.
    pub(super) fn is_scheme_background(&self, cell: &Cell) -> bool {
        if cell.flags.contains(CellFlags::BG_IS_DEFAULT_FG) {
            return self.plain_fg == self.scheme_bg;
        }
        match cell.attrs.bg {
            Color::Rgb(r, g, b) => [r, g, b] == self.scheme_bg,
            Color::Default => true,
        }
    }

    /// Text colour after inverse and DECSCNM, before dim and effects. Roles come from the vt
    /// flags, not from `attrs`, which carry libghostty's untinted defaults after an inverse swap.
    pub(super) fn text_color(&self, cell: &Cell) -> [u8; 3] {
        let flags = cell.flags;
        if flags.contains(CellFlags::FG_IS_DEFAULT_FG) {
            self.default_fg
        } else if flags.contains(CellFlags::FG_IS_DEFAULT_BG) {
            self.default_bg
        } else {
            match cell.attrs.fg {
                Color::Rgb(r, g, b) => [r, g, b],
                Color::Default => self.default_fg,
            }
        }
    }

    /// Colours of one cell; explicit colours are kept. With `pond` (a Tililix shader paints
    /// under the text), a scheme-coloured cell (`is_scheme_background`) draws no background and
    /// sits on the tinted default role, like a default-background cell.
    pub(super) fn cell(&self, cell: &Cell, pond: bool) -> CellColors {
        let fg = self.text_color(cell);
        let bg = self.background_role(cell, pond);
        let alpha = if cell.attrs.dim { 0.5 } else { 1.0 };
        let drawn_bg = bg.map(|c| self.with_effects(c, 1.0));
        let fg = self.with_effects(fg, alpha);
        let underline = match cell.attrs.underline_color {
            Color::Rgb(r, g, b) => self.with_effects([r, g, b], alpha),
            Color::Default => fg,
        };
        CellColors {
            fg,
            underline,
            bg: drawn_bg,
            plain_bg: bg.unwrap_or(self.default_bg),
            under: drawn_bg.unwrap_or_else(|| straight(self.clear())),
        }
    }

    /// `cell(cell, pond).plain_bg` without the text colour and effects work.
    pub(super) fn plain_bg(&self, cell: &Cell, pond: bool) -> [u8; 3] {
        self.background_role(cell, pond).unwrap_or(self.default_bg)
    }

    /// Background before effects; `None` lets the clear show through (a default background,
    /// or with `pond` a scheme-coloured cell).
    fn background_role(&self, cell: &Cell, pond: bool) -> Option<[u8; 3]> {
        if pond && self.is_scheme_background(cell) {
            None
        } else if cell.flags.contains(CellFlags::BG_IS_DEFAULT_FG) {
            Some(self.default_fg)
        } else {
            match cell.attrs.bg {
                Color::Rgb(r, g, b) => Some([r, g, b]),
                Color::Default => None,
            }
        }
    }

    /// Unfocused text is drawn as blocks instead of glyphs.
    pub(super) fn redacted(&self) -> bool {
        self.redacted
    }

    /// Search highlight colours; they ignore the unfocused effects.
    pub(super) fn search(&self) -> SearchColors {
        self.search
    }

    /// Zero when focused.
    pub(super) fn effects(&self) -> UnfocusedEffects {
        self.effects
    }

    /// `rgb` at `alpha` after the frame's effects. A focused pane (no effect) keeps the
    /// bytes as they are: this runs twice per rebuilt cell.
    fn with_effects(&self, [r, g, b]: [u8; 3], alpha: f32) -> [u8; 4] {
        if self.effects == UnfocusedEffects::default() {
            let a = if alpha == 1.0 { 255 } else { unit(alpha) };
            return [r, g, b, a];
        }
        let f = |c: u8| f32::from(c) / 255.0;
        let ([r, g, b], a, _) = apply_unfocused_effects([f(r), f(g), f(b)], alpha, self.effects);
        [unit(r), unit(g), unit(b), unit(a)]
    }
}

/// Straight sRGB bytes plus an alpha byte.
pub(super) fn straight(c: SrgbAlpha) -> [u8; 4] {
    [c.rgb[0], c.rgb[1], c.rgb[2], unit(c.alpha)]
}

fn unit(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn rgb(c: Rgb) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn opaque([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::types::{
        CursorStyle, FeatureSetId, FrameParams, SearchColors, SrgbAlpha, UnfocusedEffects,
    };
    use tililix_vt::snapshot::Rgb;
    use tililix_vt::{CellAttributes, CellFlags};

    const FG: Rgb = Rgb {
        r: 200,
        g: 201,
        b: 202,
    };
    const TINT: [u8; 3] = [30, 31, 46];

    fn colors(cursor: Option<Rgb>) -> SnapshotColors {
        SnapshotColors {
            foreground: FG,
            background: Rgb { r: 0, g: 0, b: 0 },
            cursor,
            palette: [Rgb { r: 0, g: 0, b: 0 }; 256],
        }
    }

    pub(in crate::frame) fn params() -> FrameParams {
        FrameParams {
            size_px: (80, 40),
            scale: 1.0,
            top_inset_px: 0,
            focused: true,
            cursor_visible: true,
            cursor_style: CursorStyle::Block,
            selection_color: SrgbAlpha {
                rgb: [0, 0, 255],
                alpha: 0.3,
            },
            hovered_url: Vec::new(),
            unfocused: UnfocusedEffects::default(),
            background: SrgbAlpha {
                rgb: TINT,
                alpha: 0.92,
            },
            ligatures: true,
            feature_set: FeatureSetId::DEFAULT,
            preedit: None,
            search_colors: SearchColors::default(),
            shader: None,
        }
    }

    fn cell(flags: CellFlags, fg: Color, bg: Color) -> Cell {
        Cell {
            c: 'x',
            flags,
            attrs: CellAttributes {
                fg,
                bg,
                ..CellAttributes::default()
            },
            extra: None,
        }
    }

    #[test]
    fn clear_is_the_tinted_background_with_its_alpha() {
        let p = FramePalette::new(&colors(None), false, &params());
        assert_eq!(
            p.clear(),
            SrgbAlpha {
                rgb: TINT,
                alpha: 0.92
            }
        );
        assert_eq!(p.default_fg(), [200, 201, 202, 255]);
    }

    #[test]
    fn reverse_video_swaps_default_roles_and_keeps_the_alpha() {
        let p = FramePalette::new(&colors(None), true, &params());
        assert_eq!(
            p.clear(),
            SrgbAlpha {
                rgb: [200, 201, 202],
                alpha: 0.92
            }
        );
        assert_eq!(p.default_fg(), [30, 31, 46, 255]);
    }

    #[test]
    fn cursor_defaults_to_the_default_fg_role() {
        assert_eq!(
            FramePalette::new(&colors(None), false, &params()).cursor(),
            [200, 201, 202, 255]
        );
        assert_eq!(
            FramePalette::new(&colors(None), true, &params()).cursor(),
            [30, 31, 46, 255]
        );
        let osc12 = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(
            FramePalette::new(&colors(osc12), true, &params()).cursor(),
            [1, 2, 3, 255]
        );
    }

    #[test]
    fn effects_apply_only_when_unfocused() {
        let mut p = params();
        p.unfocused = UnfocusedEffects {
            transparency: 0.5,
            desaturation: 0.0,
        };
        let focused = FramePalette::new(&colors(None), false, &p);
        assert_eq!(focused.effects(), UnfocusedEffects::default());
        assert_eq!(focused.cursor()[3], 255);
        p.focused = false;
        let unfocused = FramePalette::new(&colors(None), false, &p);
        assert_eq!(unfocused.cursor()[3], 128);
        assert!(!unfocused.redacted());
    }

    #[test]
    fn default_bg_cell_has_no_background_instance() {
        let p = FramePalette::new(&colors(None), false, &params());
        let c = p.cell(
            &cell(
                CellFlags::FG_IS_DEFAULT_FG,
                Color::Rgb(9, 9, 9),
                Color::Default,
            ),
            false,
        );
        assert_eq!(
            c,
            CellColors {
                fg: [200, 201, 202, 255],
                underline: [200, 201, 202, 255],
                bg: None,
                plain_bg: TINT,
                under: [30, 31, 46, 235]
            }
        );
    }

    #[test]
    fn explicit_colours_are_opaque_and_untouched() {
        let p = FramePalette::new(&colors(None), true, &params());
        let c = p.cell(
            &cell(
                CellFlags::empty(),
                Color::Rgb(10, 20, 30),
                Color::Rgb(40, 50, 60),
            ),
            false,
        );
        assert_eq!(
            c,
            CellColors {
                fg: [10, 20, 30, 255],
                underline: [10, 20, 30, 255],
                bg: Some([40, 50, 60, 255]),
                plain_bg: [40, 50, 60],
                under: [40, 50, 60, 255]
            }
        );
    }

    #[test]
    fn inverted_default_cell_uses_the_tinted_roles() {
        let p = FramePalette::new(&colors(None), false, &params());
        let flags = CellFlags::FG_IS_DEFAULT_BG | CellFlags::BG_IS_DEFAULT_FG;
        let c = p.cell(
            &cell(flags, Color::Rgb(0, 0, 0), Color::Rgb(9, 9, 9)),
            false,
        );
        assert_eq!(c.fg, [30, 31, 46, 255]);
        assert_eq!(c.bg, Some([200, 201, 202, 255]));
    }

    #[test]
    fn reverse_video_swaps_flagged_roles_only() {
        let p = FramePalette::new(&colors(None), true, &params());
        let plain = p.cell(
            &cell(
                CellFlags::FG_IS_DEFAULT_FG,
                Color::Rgb(9, 9, 9),
                Color::Default,
            ),
            false,
        );
        assert_eq!(
            (plain.fg, plain.bg, plain.under),
            ([30, 31, 46, 255], None, [200, 201, 202, 235])
        );
        let inverted = p.cell(
            &cell(
                CellFlags::BG_IS_DEFAULT_FG,
                Color::Rgb(5, 6, 7),
                Color::Rgb(9, 9, 9),
            ),
            false,
        );
        assert_eq!(inverted.bg, Some([30, 31, 46, 255]));
        assert_eq!(inverted.fg, [5, 6, 7, 255]);
    }

    #[test]
    fn dim_halves_alpha() {
        let p = FramePalette::new(&colors(None), false, &params());
        let mut c = cell(CellFlags::empty(), Color::Rgb(10, 20, 30), Color::Default);
        c.attrs.dim = true;
        assert_eq!(p.cell(&c, false).fg, [10, 20, 30, 128]);
    }

    #[test]
    fn unfocused_effects_reach_text_and_background() {
        let mut pr = params();
        pr.focused = false;
        pr.unfocused = UnfocusedEffects {
            transparency: 0.0,
            desaturation: 1.0,
        };
        let p = FramePalette::new(&colors(None), false, &pr);
        let c = p.cell(
            &cell(
                CellFlags::empty(),
                Color::Rgb(255, 0, 0),
                Color::Rgb(0, 255, 0),
            ),
            false,
        );
        assert_eq!(c.fg, [54, 54, 54, 255]);
        assert_eq!(c.bg, Some([182, 182, 182, 255]));
        assert_eq!(
            c.under,
            [182, 182, 182, 255],
            "glyphs blend against the background as drawn"
        );
        assert_eq!(c.plain_bg, [0, 255, 0]);
    }

    #[test]
    fn redaction_is_frame_wide_at_a_fixed_alpha() {
        let mut pr = params();
        pr.focused = false;
        pr.unfocused = UnfocusedEffects {
            transparency: 0.9,
            desaturation: 0.0,
        };
        let p = FramePalette::new(&colors(None), false, &pr);
        assert!(p.redacted());
        assert_eq!(
            p.cell(
                &cell(CellFlags::empty(), Color::Rgb(9, 9, 9), Color::Default),
                false
            )
            .fg[3],
            51
        );
    }

    /// The snapshot's defaults never reflect DECSCNM, so the frame's swap gives the default
    /// fg as the clear and the tinted background as text; an inverted cell under DECSCNM
    /// looks like a plain one. A program's OSC 10 foreground is swapped the same single time.
    #[test]
    fn reverse_video_from_a_terminal_is_swapped_once() {
        for (program, fg) in [
            (&b""[..], [200, 201, 202]),
            (&b"\x1b]10;rgb:01/02/03\x07"[..], [1, 2, 3]),
        ] {
            let mut term = tililix_vt::Terminal::without_scrollback(2, 4).expect("terminal");
            term.set_default_colors((200, 201, 202), (10, 10, 10), None, &[]);
            term.feed(program);
            term.feed(b"\x1b[?5hA\x1b[7mB");
            let snap = term.snapshot();
            assert!(snap.modes().reverse_video);
            let p = FramePalette::new(snap.colors(), true, &params());
            assert_eq!(p.clear().rgb, fg);
            assert_eq!(
                p.cell(snap.screen().cell(0, 0), false).fg,
                [30, 31, 46, 255]
            );
            let [r, g, b] = fg;
            let inverted = p.cell(snap.screen().cell(0, 1), false);
            assert_eq!(
                (inverted.fg, inverted.bg),
                ([r, g, b, 255], Some([30, 31, 46, 255]))
            );
        }
    }

    fn bg(color: Color) -> Cell {
        cell(CellFlags::FG_IS_DEFAULT_FG, Color::Rgb(1, 1, 1), color)
    }

    #[test]
    fn pond_clears_only_an_exact_scheme_colour() {
        let pal = FramePalette::new(&colors(None), false, &params());
        let scheme = bg(Color::Rgb(0, 0, 0));
        assert!(pal.is_scheme_background(&scheme));
        assert_eq!(
            pal.cell(&scheme, false).bg,
            Some([0, 0, 0, 255]),
            "solid without pond"
        );
        let cleared = pal.cell(&scheme, true);
        assert_eq!(
            (cleared.bg, cleared.plain_bg, cleared.under),
            (None, TINT, [30, 31, 46, 235]),
            "sits on the tinted clear like a default cell"
        );
        let off = bg(Color::Rgb(0, 0, 1));
        assert!(!pal.is_scheme_background(&off));
        assert_eq!(
            pal.cell(&off, true).bg,
            Some([0, 0, 1, 255]),
            "one shade off covers"
        );
    }

    #[test]
    fn pond_follows_decscnm() {
        let pal = FramePalette::new(&colors(None), true, &params());
        let swapped = bg(Color::Rgb(200, 201, 202));
        assert!(pal.is_scheme_background(&swapped));
        assert_eq!(pal.cell(&swapped, true).bg, None);
        let black = bg(Color::Rgb(0, 0, 0));
        assert!(!pal.is_scheme_background(&black));
        assert_eq!(pal.cell(&black, true).bg, Some([0, 0, 0, 255]));
    }

    #[test]
    fn pond_compares_the_untinted_default_fg_for_bg_is_default_fg() {
        let c = cell(
            CellFlags::BG_IS_DEFAULT_FG,
            Color::Rgb(5, 6, 7),
            Color::Rgb(9, 9, 9),
        );
        let pal = FramePalette::new(&colors(None), false, &params());
        assert!(!pal.is_scheme_background(&c));
        assert_eq!(pal.cell(&c, true).bg, Some([200, 201, 202, 255]));
        let mut same = colors(None);
        same.foreground = same.background;
        let pal = FramePalette::new(&same, false, &params());
        assert!(pal.is_scheme_background(&c));
        assert_eq!(pal.cell(&c, true).bg, None);
    }

    #[test]
    fn pond_leaves_default_background_cells_as_they_are() {
        let pal = FramePalette::new(&colors(None), false, &params());
        let c = bg(Color::Default);
        assert!(pal.is_scheme_background(&c));
        assert_eq!(pal.cell(&c, true), pal.cell(&c, false));
        assert_eq!(pal.cell(&c, true).bg, None);
    }

    #[test]
    fn plain_bg_matches_the_full_cell_colours() {
        let mut pr = params();
        pr.focused = false;
        pr.unfocused = UnfocusedEffects {
            transparency: 0.5,
            desaturation: 1.0,
        };
        let cells = [
            bg(Color::Default),
            bg(Color::Rgb(0, 0, 0)),
            bg(Color::Rgb(4, 5, 6)),
            cell(
                CellFlags::BG_IS_DEFAULT_FG,
                Color::Rgb(5, 6, 7),
                Color::Rgb(9, 9, 9),
            ),
        ];
        for reverse in [false, true] {
            let pal = FramePalette::new(&colors(None), reverse, &pr);
            for c in &cells {
                for pond in [false, true] {
                    assert_eq!(pal.plain_bg(c, pond), pal.cell(c, pond).plain_bg);
                }
            }
        }
    }

    #[test]
    fn text_colour_is_taken_before_dim_and_effects() {
        let mut pr = params();
        pr.focused = false;
        pr.unfocused = UnfocusedEffects {
            transparency: 0.0,
            desaturation: 1.0,
        };
        let pal = FramePalette::new(&colors(None), false, &pr);
        let mut c = cell(CellFlags::empty(), Color::Rgb(255, 0, 0), Color::Default);
        c.attrs.dim = true;
        assert_eq!(pal.text_color(&c), [255, 0, 0]);
        assert_ne!(pal.cell(&c, false).fg, [255, 0, 0, 255]);
    }
}
