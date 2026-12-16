//! The pen model of the SGR differential: the engine's decoded attributes, resolved into the
//! fields the oracle subject reports for a printed cell.
//!
//! The oracle reports cells in the product's resolved form (`tililix-vt`): palette indexes and
//! the default colours become RGB when the cell is read, bold lifts ANSI 0 to 7 to the bright
//! entries, inverse swaps the colours (the inverse bit is never reported) and a cell with no
//! background keeps `Default`. The model resolves the same way, through the final palette.

use tililix_conformance::dump::{attr, Colour};
use tililix_engine::parser::{SgrAttr, SgrColour, UnderlineStyle};

/// A colour as the pen holds it, before it is resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spec {
    #[default]
    Default,
    Palette(u8),
    Rgb(u8, u8, u8),
}

impl From<SgrColour> for Spec {
    fn from(c: SgrColour) -> Spec {
        match c {
            SgrColour::Rgb(r, g, b) => Spec::Rgb(r, g, b),
            SgrColour::Indexed(i) => Spec::Palette(i),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pen {
    pub fg: Spec,
    pub bg: Spec,
    pub underline_colour: Spec,
    pub underline: u8,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub strike: bool,
    pub inverse: bool,
    pub invisible: bool,
}

/// A printed cell's style fields as the oracle subject reports them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellStyle {
    pub fg: Colour,
    pub bg: Colour,
    pub underline_colour: Colour,
    pub underline: u8,
    pub attrs: u8,
}

type Rgb = (u8, u8, u8);

fn resolve(spec: Spec, default: Rgb, palette: &[Rgb]) -> Rgb {
    match spec {
        Spec::Default => default,
        Spec::Rgb(r, g, b) => (r, g, b),
        Spec::Palette(i) => palette.get(usize::from(i)).copied().unwrap_or(default),
    }
}

fn rgb((r, g, b): Rgb) -> Colour {
    Colour::Rgb(r, g, b)
}

impl Pen {
    pub fn apply(&mut self, a: SgrAttr) {
        match a {
            SgrAttr::Reset => *self = Pen::default(),
            SgrAttr::Bold(on) => {
                self.bold = on;
                if !on {
                    self.faint = false;
                }
            }
            SgrAttr::Faint => self.faint = true,
            SgrAttr::Italic(on) => self.italic = on,
            SgrAttr::Underline(s) => {
                self.underline = match s {
                    UnderlineStyle::None => 0,
                    UnderlineStyle::Single => 1,
                    UnderlineStyle::Double => 2,
                    UnderlineStyle::Curly => 3,
                    UnderlineStyle::Dotted => 4,
                    UnderlineStyle::Dashed => 5,
                };
            }
            SgrAttr::Inverse(on) => self.inverse = on,
            SgrAttr::Invisible(on) => self.invisible = on,
            SgrAttr::Strikethrough(on) => self.strike = on,
            // The dump has no blink or overline field.
            SgrAttr::Blink(_) | SgrAttr::Overline(_) => {}
            SgrAttr::Fg(c) => self.fg = c.into(),
            SgrAttr::Bg(c) => self.bg = c.into(),
            SgrAttr::UnderlineColour(c) => self.underline_colour = c.into(),
            SgrAttr::DefaultFg => self.fg = Spec::Default,
            SgrAttr::DefaultBg => self.bg = Spec::Default,
            SgrAttr::DefaultUnderlineColour => self.underline_colour = Spec::Default,
        }
    }

    /// The reported style of a cell printed with this pen.
    pub fn cell(&self, palette: &[Rgb], default_fg: Rgb, default_bg: Rgb) -> CellStyle {
        let fg_spec = match self.fg {
            Spec::Palette(i) if self.bold && i < 8 => Spec::Palette(i + 8),
            other => other,
        };
        let fg = resolve(fg_spec, default_fg, palette);
        let (bg, has_bg) = if self.bg == Spec::Default {
            (default_bg, false)
        } else {
            (resolve(self.bg, default_bg, palette), true)
        };
        let (fg, bg, has_bg) = if self.inverse {
            (bg, fg, true)
        } else {
            (fg, bg, has_bg)
        };
        let mut attrs = 0;
        for (on, bit) in [
            (self.bold, attr::BOLD),
            (self.italic, attr::ITALIC),
            (self.strike, attr::STRIKE),
            (self.faint, attr::DIM),
            (self.invisible, attr::INVISIBLE),
        ] {
            if on {
                attrs |= bit;
            }
        }
        CellStyle {
            fg: rgb(fg),
            bg: if has_bg { rgb(bg) } else { Colour::Default },
            underline_colour: if self.underline_colour == Spec::Default {
                Colour::Default
            } else {
                rgb(resolve(self.underline_colour, default_fg, palette))
            },
            underline: self.underline,
            attrs,
        }
    }
}
