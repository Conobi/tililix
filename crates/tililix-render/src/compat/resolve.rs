//! Colour and cell resolution, as the libghostty reader did it: palette indices become RGB
//! through the effective palette, bold makes ANSI 0-7 bright, inverse swaps, and a cell without
//! text keeps only its background.

use std::sync::Arc;

use tililix_engine::engine::Colours;
use tililix_engine::parser::Rgb;
use tililix_engine::storage::{
    Cell as EngineCell, Color as EColor, LinkId, Style, Underline as EUnderline, Wide,
};

use super::cell::{CellAttributes, CellFlags, Color, ResolvedCell, Underline};

/// RGB of a style colour: `Default` is `default`, a palette entry comes from `palette`, direct
/// RGB as is.
pub fn resolve_colour(c: EColor, default: Rgb, palette: &[Rgb; 256]) -> Rgb {
    match c {
        EColor::Default => default,
        EColor::Palette(i) => palette[usize::from(i)],
        EColor::Rgb(r, g, b) => Rgb { r, g, b },
    }
}

fn explicit(c: Rgb) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

fn underline(kind: EUnderline) -> Underline {
    match kind {
        EUnderline::None => Underline::None,
        EUnderline::Single => Underline::Single,
        EUnderline::Double => Underline::Double,
        EUnderline::Curly => Underline::Curly,
        EUnderline::Dotted => Underline::Dotted,
        EUnderline::Dashed => Underline::Dashed,
    }
}

/// Which final colours of a text cell are the terminal defaults: with inverse, the unset
/// background becomes the foreground and the unset foreground the background.
fn default_colour_flags(style: &Style) -> CellFlags {
    let (fg_set, bg_set) = (style.fg != EColor::Default, style.bg != EColor::Default);
    let mut flags = CellFlags::empty();
    if style.attrs.inverse() {
        if !bg_set {
            flags = flags | CellFlags::FG_IS_DEFAULT_BG;
        }
        if !fg_set {
            flags = flags | CellFlags::BG_IS_DEFAULT_FG;
        }
    } else if !fg_set {
        flags = flags | CellFlags::FG_IS_DEFAULT_FG;
    }
    flags
}

/// One engine cell as the renderer draws it. `cluster` is the cell's cluster text
/// (`Frame::cluster`), empty for a scalar or empty cell. A cell is blank when it holds neither
/// scalar nor cluster: an erased cell or a spacer; a printed space is a scalar and keeps its
/// decorations.
pub fn resolve_cell(
    cell: &EngineCell,
    style: &Style,
    cluster: &str,
    colours: &Colours,
) -> ResolvedCell {
    let attrs = style.attrs;
    let mut flags = match cell.wide() {
        Wide::Narrow => CellFlags::empty(),
        Wide::Wide => CellFlags::WIDE_CHAR,
        Wide::SpacerTail => CellFlags::WIDE_CHAR_SPACER,
        Wide::SpacerHead => CellFlags::WIDE_CHAR_SPACER | CellFlags::WIDE_CHAR_SPACER_HEAD,
    };
    if style.link != LinkId::NONE {
        flags = flags | CellFlags::HYPERLINK;
    }
    let inverse = attrs.inverse();
    let scalar = cell.scalar();
    if scalar.is_none() && cell.cluster_index().is_none() {
        if inverse && style.fg == EColor::Default {
            flags = flags | CellFlags::BG_IS_DEFAULT_FG;
        }
        let bg = if inverse {
            explicit(resolve_colour(style.fg, colours.fg, &colours.palette))
        } else if style.bg != EColor::Default {
            explicit(resolve_colour(style.bg, colours.bg, &colours.palette))
        } else {
            Color::Default
        };
        let c = if flags.contains(CellFlags::WIDE_CHAR_SPACER) {
            '\0'
        } else {
            ' '
        };
        return ResolvedCell {
            c,
            flags,
            attrs: CellAttributes {
                bg,
                ..CellAttributes::default()
            },
            extra: None,
        };
    }
    let (c, extra) = match scalar {
        Some(ch) => (ch, None),
        None => {
            let chars: Vec<char> = cluster.chars().collect();
            match chars.as_slice() {
                [] => (' ', None),
                [only] => (*only, None),
                [first, ..] => {
                    flags = flags | CellFlags::HAS_EXTRA;
                    (*first, Some(Arc::new(chars.clone())))
                }
            }
        }
    };
    let fg_colour = match style.fg {
        EColor::Palette(i) if attrs.bold() && i < 8 => EColor::Palette(i + 8),
        other => other,
    };
    let fg = resolve_colour(fg_colour, colours.fg, &colours.palette);
    let (bg, has_bg) = if style.bg != EColor::Default {
        (resolve_colour(style.bg, colours.bg, &colours.palette), true)
    } else {
        (colours.bg, false)
    };
    let (fg, bg, has_bg) = if inverse {
        (bg, fg, true)
    } else {
        (fg, bg, has_bg)
    };
    flags = flags | default_colour_flags(style);
    ResolvedCell {
        c,
        flags,
        attrs: CellAttributes {
            fg: explicit(fg),
            bg: if has_bg { explicit(bg) } else { Color::Default },
            bold: attrs.bold(),
            italic: attrs.italic(),
            underline: underline(attrs.underline()),
            underline_color: if style.underline_color != EColor::Default {
                explicit(resolve_colour(
                    style.underline_color,
                    colours.fg,
                    &colours.palette,
                ))
            } else {
                Color::Default
            },
            strikethrough: attrs.strike(),
            inverse: false,
            dim: attrs.faint(),
            invisible: attrs.invisible(),
        },
        extra,
    }
}
