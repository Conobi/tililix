//! The pen: the attributes a written cell carries, the blank fill, SGR and protection application.

use crate::engine::state::{Pen, ProtectedMode, Term};
use crate::parser::{sgr_simple, ProtectionOp, SgrAttr, SgrColour, SgrParams, UnderlineStyle};
use crate::storage::{
    CellAttrs, Color, Fill, FillKind, Semantic, Style, StyleId, Tables, Underline,
};

/// The cell attributes of a write: `Output` is the unmarked cell, as in libghostty.
#[inline]
pub(crate) fn cell_attrs(pen: &Pen) -> CellAttrs {
    CellAttrs {
        protected: pen.protected,
        semantic: match pen.semantic {
            Semantic::Output => Semantic::None,
            other => other,
        },
    }
}

/// What erased and inserted blanks become: the pen's background only, never its other attributes.
pub(crate) fn fill_of(pen: &Pen, tables: &mut Tables, unprotected_only: bool) -> Fill {
    let bg = pen.style.style().bg;
    let style = if bg == Color::Default {
        StyleId::DEFAULT
    } else {
        tables.intern_style(Style {
            bg,
            ..Style::default()
        })
    };
    let kind = if unprotected_only {
        FillKind::UnprotectedOnly
    } else {
        FillKind::All
    };
    Fill { style, kind }
}

fn colour(c: SgrColour) -> Color {
    match c {
        SgrColour::Indexed(n) => Color::Palette(n),
        SgrColour::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn underline(u: UnderlineStyle) -> Underline {
    match u {
        UnderlineStyle::None => Underline::None,
        UnderlineStyle::Single => Underline::Single,
        UnderlineStyle::Double => Underline::Double,
        UnderlineStyle::Curly => Underline::Curly,
        UnderlineStyle::Dotted => Underline::Dotted,
        UnderlineStyle::Dashed => Underline::Dashed,
    }
}

fn apply_attr(s: &mut Style, attr: SgrAttr) {
    match attr {
        SgrAttr::Reset => *s = Style::default(),
        // 22 clears bold and faint together (the decoder reports it as `Bold(false)`).
        SgrAttr::Bold(on) => {
            s.attrs = s.attrs.with_bold(on);
            if !on {
                s.attrs = s.attrs.with_faint(false);
            }
        }
        SgrAttr::Faint => s.attrs = s.attrs.with_faint(true),
        SgrAttr::Italic(on) => s.attrs = s.attrs.with_italic(on),
        SgrAttr::Underline(u) => s.attrs = s.attrs.with_underline(underline(u)),
        SgrAttr::Blink(on) => s.attrs = s.attrs.with_blink(on),
        SgrAttr::Inverse(on) => s.attrs = s.attrs.with_inverse(on),
        SgrAttr::Invisible(on) => s.attrs = s.attrs.with_invisible(on),
        SgrAttr::Strikethrough(on) => s.attrs = s.attrs.with_strike(on),
        SgrAttr::Overline(on) => s.attrs = s.attrs.with_overline(on),
        SgrAttr::Fg(c) => s.fg = colour(c),
        SgrAttr::Bg(c) => s.bg = colour(c),
        SgrAttr::UnderlineColour(c) => s.underline_color = colour(c),
        SgrAttr::DefaultFg => s.fg = Color::Default,
        SgrAttr::DefaultBg => s.bg = Color::Default,
        SgrAttr::DefaultUnderlineColour => s.underline_color = Color::Default,
    }
}

/// The low byte of a parameter: what libghostty keeps of a channel or index above 255.
const fn low(value: u16) -> u8 {
    let [lo, _] = value.to_le_bytes();
    lo
}

/// Walks a list with no colon through the attribute table, without the group iterator: the same attributes in
/// the same order as [`walk_groups`], which stays the reference for it and runs for any list with a colon.
#[inline]
fn walk_plain(next: &mut Style, list: &[u16]) {
    if list.is_empty() {
        *next = Style::default();
        return;
    }
    let mut at = 0usize;
    while let Some(&code) = list.get(at) {
        at = at.saturating_add(1);
        if matches!(code, 38 | 48 | 58) {
            let colour = match list.get(at..) {
                Some([5, index, ..]) => {
                    at = at.saturating_add(2);
                    Color::Palette(low(*index))
                }
                Some([2, r, g, b, ..]) => {
                    at = at.saturating_add(4);
                    Color::Rgb(low(*r), low(*g), low(*b))
                }
                // Cut short, or an unknown selector: the rest of the list is not attributes.
                _ => return,
            };
            match code {
                38 => next.fg = colour,
                48 => next.bg = colour,
                _ => next.underline_color = colour,
            }
        } else {
            match code {
                // The codes real output is made of, set directly; `sgr_simple` is the table for the rest.
                0 => *next = Style::default(),
                1 => next.attrs = next.attrs.with_bold(true),
                30..=37 => next.fg = Color::Palette(low(code.saturating_sub(30))),
                39 => next.fg = Color::Default,
                90..=97 => next.fg = Color::Palette(low(code.saturating_sub(82))),
                _ => {
                    if let Some(attr) = sgr_simple(code) {
                        apply_attr(next, attr);
                    }
                }
            }
        }
    }
}

/// The reference walk: every attribute the group iterator yields, applied in order.
fn walk_groups(next: &mut Style, params: SgrParams<'_>) {
    for attr in params.iter() {
        apply_attr(next, attr);
    }
}

/// Applies an SGR list to the active screen's pen; the pen is touched only when the result differs.
pub(crate) fn apply_sgr(term: &mut Term, params: SgrParams<'_>) {
    let pen = &mut term.screen_state_mut().pen;
    let before = pen.style.style();
    let mut next = before;
    if params.colons().0 == 0 {
        walk_plain(&mut next, params.params());
    } else {
        walk_groups(&mut next, params);
    }
    // SGR 0 keeps an open hyperlink (the pen's `set` ignores link edits), so do not count it as a change.
    next.link = before.link;
    if next != before {
        pen.style.set(|held| *held = next);
    }
}

#[cfg(test)]
/// The two walks over `list` from `start`, for the equivalence tests.
pub(crate) fn walks(start: Style, list: &[u16], colons: crate::parser::SepSet) -> (Style, Style) {
    let params = SgrParams::new(list, colons);
    let (mut plain, mut groups) = (start, start);
    walk_plain(&mut plain, list);
    walk_groups(&mut groups, params);
    (plain, groups)
}

/// SPA/EPA/DECSCA: on protects and selects the family, off only unprotects (the family stays).
pub(crate) fn apply_protection(term: &mut Term, op: ProtectionOp) {
    let st = term.screen_state_mut();
    match op {
        ProtectionOp::IsoOn => {
            st.pen.protected = true;
            st.protected_mode = ProtectedMode::Iso;
        }
        ProtectionOp::DecOn => {
            st.pen.protected = true;
            st.protected_mode = ProtectedMode::Dec;
        }
        ProtectionOp::IsoOff | ProtectionOp::DecOff => st.pen.protected = false,
    }
}
