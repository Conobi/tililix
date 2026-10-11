//! The cell grid shaders read: one `RGBA32UI` texel per viewport cell, row 0 = top row at
//! texel y 0, packed from the snapshot (after the terminal lock is released) and sent row by
//! row as rows change. Owner thread; every method taking a `&Gl` needs that context current.

use tililix_vt::snapshot::Snapshot;
use tililix_vt::{Cell, CellFlags};

use super::colors::FramePalette;

/// Bytes of one cell's texel: four 32-bit words (code point, text, background, reserved).
pub const GRID_TEXEL_BYTES: usize = 16;

const STYLE_BOLD: u32 = 1;
const STYLE_ITALIC: u32 = 2;
const STYLE_FAINT: u32 = 4;
const STYLE_UNDERLINE: u32 = 8;
const STYLE_STRIKETHROUGH: u32 = 16;
const FLAG_SELECTED: u32 = 1;
const FLAG_CURSOR: u32 = 2;
const FLAG_WIDE_SECOND_HALF: u32 = 4;
const FLAG_MORE: u32 = 8;
const FLAG_SCHEME_BACKGROUND: u32 = 16;

/// Frame-wide inputs of the grid: the colour roles (tinted default background, the scheme
/// colour the pond test compares with, DECSCNM), redaction and focus effects. A change of any
/// of them resends every row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GridView {
    palette: FramePalette,
}

impl GridView {
    /// The view of a frame drawn with `palette`.
    pub(super) fn new(palette: &FramePalette) -> Self {
        Self { palette: *palette }
    }
}

/// One cell's texel: `[code point, text rgb | style << 24, background rgb | flags << 24, 0]`.
/// Colours are taken before dimming and focus effects; the background is the one shown under
/// a running Tililix shader (a scheme-coloured cell reads as the tinted default role).
/// Concealed and redacted cells keep their colours and style but lose their character and
/// their `more` mark.
fn pack_cell(cell: &Cell, view: &GridView, selected: bool, cursor: bool) -> [u32; 4] {
    let palette = &view.palette;
    let hidden = cell.attrs.invisible || palette.redacted();
    let spacer = cell.flags.contains(CellFlags::WIDE_CHAR_SPACER);
    let code = if hidden || spacer || !cell.has_text() {
        0
    } else {
        u32::from(cell.c)
    };
    let more = !hidden && cell.flags.contains(CellFlags::HAS_EXTRA) && cell.extra.is_some();
    let a = &cell.attrs;
    let style = bit(a.bold, STYLE_BOLD)
        | bit(a.italic, STYLE_ITALIC)
        | bit(a.dim, STYLE_FAINT)
        | bit(a.underline, STYLE_UNDERLINE)
        | bit(a.strikethrough, STYLE_STRIKETHROUGH);
    let flags = bit(selected, FLAG_SELECTED)
        | bit(cursor, FLAG_CURSOR)
        | bit(spacer, FLAG_WIDE_SECOND_HALF)
        | bit(more, FLAG_MORE)
        | bit(palette.is_scheme_background(cell), FLAG_SCHEME_BACKGROUND);
    [
        code,
        word(palette.text_color(cell)) | style << 24,
        word(palette.cell(cell, true).plain_bg) | flags << 24,
        0,
    ]
}

/// `value` when `on`, else 0.
fn bit(on: bool, value: u32) -> u32 {
    if on {
        value
    } else {
        0
    }
}

/// `r | g << 8 | b << 16`, the colour bits of a texel word.
fn word([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::colors::tests::params;
    use crate::types::{FrameParams, UnfocusedEffects};
    use tililix_vt::Terminal;

    /// Default foreground and scheme background of every test terminal.
    const FG: [u8; 3] = [200, 201, 202];
    const SCHEME: [u8; 3] = [10, 11, 12];
    /// `params().background`: the tinted default background role.
    const TINT: [u8; 3] = [30, 31, 46];

    fn terminal(rows: usize, cols: usize) -> Terminal {
        let mut term = Terminal::new(rows, cols, 0).expect("terminal");
        term.set_default_color_overrides(
            Some((FG[0], FG[1], FG[2])),
            Some((SCHEME[0], SCHEME[1], SCHEME[2])),
        );
        term
    }

    /// Feeds `bytes`, then refreshes `snap` in place so row generations advance.
    fn refresh(term: &mut Terminal, snap: &mut Snapshot, bytes: &[u8]) {
        term.feed(bytes);
        let render = term.render_handle();
        let mut guard = render.lock();
        term.begin_snapshot(&mut guard, snap);
        guard.finish_snapshot(snap);
    }

    fn view(snap: &Snapshot, params: &FrameParams) -> GridView {
        GridView::new(&FramePalette::new(
            snap.colors(),
            snap.modes().reverse_video,
            params,
        ))
    }

    /// Row 0 after feeding `bytes`, packed without selection or cursor marks.
    fn row0(term: &mut Terminal, bytes: &[u8], params: &FrameParams) -> Vec<[u32; 4]> {
        let mut snap = Snapshot::new();
        refresh(term, &mut snap, bytes);
        let view = view(&snap, params);
        snap.screen()
            .row(0)
            .iter()
            .map(|c| pack_cell(c, &view, false, false))
            .collect()
    }

    #[test]
    fn grid_pack_code_point_wide_and_blank() {
        let t = row0(&mut terminal(1, 5), "a 中".as_bytes(), &params());
        let codes: Vec<u32> = t.iter().map(|t| t[0]).collect();
        assert_eq!(codes, [u32::from('a'), 0, 0x4E2D, 0, 0]);
        assert_eq!(t[2][2] >> 24, FLAG_SCHEME_BACKGROUND, "first half: no mark");
        assert_eq!(
            t[3][2] >> 24,
            FLAG_WIDE_SECOND_HALF | FLAG_SCHEME_BACKGROUND
        );
        assert_eq!(t[0][3], 0, "reserved word");
    }

    #[test]
    fn grid_pack_colours_after_inverse_and_decscnm() {
        let t = row0(
            &mut terminal(1, 4),
            b"\x1b[38;2;1;2;3;48;2;4;5;6mA\x1b[7mB\x1b[0mC",
            &params(),
        );
        assert_eq!(t[0], [u32::from('A'), word([1, 2, 3]), word([4, 5, 6]), 0]);
        assert_eq!(
            t[1],
            [u32::from('B'), word([4, 5, 6]), word([1, 2, 3]), 0],
            "inverse"
        );
        let plain = word(TINT) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(
            t[2],
            [u32::from('C'), word(FG), plain, 0],
            "tinted default role"
        );
        let t = row0(&mut terminal(1, 4), b"\x1b[?5hC\x1b[7mD", &params());
        let swapped = word(FG) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(t[0], [u32::from('C'), word(TINT), swapped, 0], "DECSCNM");
        assert_eq!(
            t[1],
            [u32::from('D'), word(FG), word(TINT), 0],
            "inverse under DECSCNM"
        );
    }

    #[test]
    fn grid_pack_style_bits() {
        let t = row0(&mut terminal(1, 3), b"\x1b[1;3;2;4;9mA\x1b[0mB", &params());
        let all = STYLE_BOLD | STYLE_ITALIC | STYLE_FAINT | STYLE_UNDERLINE | STYLE_STRIKETHROUGH;
        assert_eq!(all, 1 | 2 | 4 | 8 | 16);
        assert_eq!((t[0][1] >> 24, t[1][1] >> 24), (all, 0));
    }

    #[test]
    fn grid_pack_flag_bits() {
        let mut snap = Snapshot::new();
        refresh(&mut terminal(1, 2), &mut snap, b"x");
        let v = view(&snap, &params());
        let cell = snap.screen().cell(0, 0);
        assert_eq!(
            pack_cell(cell, &v, true, false)[2] >> 24,
            1 | 16,
            "selected"
        );
        assert_eq!(pack_cell(cell, &v, false, true)[2] >> 24, 2 | 16, "cursor");
        let flags = [
            FLAG_SELECTED,
            FLAG_CURSOR,
            FLAG_WIDE_SECOND_HALF,
            FLAG_MORE,
            FLAG_SCHEME_BACKGROUND,
        ];
        assert_eq!(flags, [1, 2, 4, 8, 16]);
    }

    #[test]
    fn grid_pack_concealed_and_redacted_keep_their_colours() {
        let t = row0(
            &mut terminal(1, 2),
            b"\x1b[8;38;2;1;2;3;48;2;4;5;6mS",
            &params(),
        );
        assert_eq!(t[0], [0, word([1, 2, 3]), word([4, 5, 6]), 0], "concealed");
        let mut p = params();
        p.focused = false;
        p.unfocused = UnfocusedEffects {
            transparency: 0.9,
            desaturation: 0.0,
        };
        let t = row0(&mut terminal(1, 2), b"\x1b[38;2;1;2;3mR", &p);
        let bg = word(TINT) | FLAG_SCHEME_BACKGROUND << 24;
        assert_eq!(
            t[0],
            [0, word([1, 2, 3]), bg, 0],
            "redacted, colours before effects"
        );
    }

    #[test]
    fn grid_pack_kitty_above_keeps_the_character() {
        let mut term = terminal(1, 4);
        tililix_vt::enable_kitty_graphics(&term, 1 << 20).expect("kitty graphics");
        let mut snap = Snapshot::new();
        refresh(
            &mut term,
            &mut snap,
            b"abc\x1b[1;2H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=3,z=1,C=1,q=2;AAD//w==\x1b\\",
        );
        assert!(!snap.kitty().placements.is_empty(), "image over 'b'");
        let v = view(&snap, &params());
        let b = pack_cell(snap.screen().cell(0, 1), &v, false, false);
        assert_eq!(b[0], u32::from('b'));
    }

    #[test]
    fn grid_pack_grapheme_sets_more() {
        let t = row0(&mut terminal(1, 2), "e\u{301}".as_bytes(), &params());
        assert_eq!(t[0][0], u32::from('e'));
        assert_eq!(t[0][2] >> 24, FLAG_MORE | FLAG_SCHEME_BACKGROUND);
    }

    #[test]
    fn pond_flag_ignores_selection() {
        let mut snap = Snapshot::new();
        refresh(
            &mut terminal(1, 2),
            &mut snap,
            b"\x1b[48;2;10;11;12mX\x1b[48;2;10;11;13mY",
        );
        let v = view(&snap, &params());
        let row = snap.screen().row(0);
        let both = (FLAG_SELECTED | FLAG_SCHEME_BACKGROUND) << 24;
        assert_eq!(pack_cell(&row[0], &v, true, false)[2], word(TINT) | both);
        assert_eq!(
            pack_cell(&row[1], &v, true, false)[2],
            word([10, 11, 13]) | FLAG_SELECTED << 24,
            "one shade off"
        );
    }
}
