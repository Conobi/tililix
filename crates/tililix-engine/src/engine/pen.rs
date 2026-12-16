//! The pen: the attributes a written cell carries, the blank fill, SGR and protection application.

use crate::engine::state::{Pen, ProtectedMode, Term};
use crate::parser::{ProtectionOp, SgrAttr, SgrColour, SgrParams, UnderlineStyle};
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

/// Applies an SGR list to the active screen's pen; the pen is touched only when the result differs.
pub(crate) fn apply_sgr(term: &mut Term, params: SgrParams<'_>) {
    let pen = &mut term.screen_state_mut().pen;
    let before = pen.style.style();
    let mut next = before;
    for attr in params.iter() {
        apply_attr(&mut next, attr);
    }
    // SGR 0 keeps an open hyperlink (the pen's `set` ignores link edits), so do not count it as a change.
    next.link = before.link;
    if next != before {
        pen.style.set(|held| *held = next);
    }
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
