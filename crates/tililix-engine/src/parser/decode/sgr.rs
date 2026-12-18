//! SGR: the row wraps the parameter list; this file turns it into attributes.
//!
//! The list is walked one parameter group at a time. A group is one parameter, or the parameters joined
//! by colons (`4:3`, `38:2::r:g:b`), which belong together and are taken or skipped as a unit. Unknown
//! codes are skipped and the walk goes on; an extended colour written with semicolons that is cut short
//! or names an unknown selector ends the walk, because what follows would be read as attributes it was
//! never meant to be.

use std::iter::FusedIterator;

use crate::parser::action::{Action, SgrParams};
use crate::parser::event::{Csi, SepSet};
use crate::parser::registry::Decoded;

/// `CSI Pm m`: hands the list on untouched, an empty list meaning reset.
pub(crate) fn decode_sgr<'a>(csi: &Csi<'a>) -> Decoded<'a> {
    Ok(Action::Sgr(SgrParams::new(csi.params, csi.colons)))
}

/// The underline shapes of SGR 4, `4:n`, 21 and 24.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlineStyle {
    /// SGR 24 and `4:0`.
    None,
    /// SGR 4, `4:1`, and `4:n` for an `n` the engine does not know.
    Single,
    /// SGR 21 and `4:2`.
    Double,
    /// `4:3`.
    Curly,
    /// `4:4`.
    Dotted,
    /// `4:5`.
    Dashed,
}

/// A colour an SGR sequence sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SgrColour {
    /// A palette entry: 0 to 7 for 30-37 and 40-47, 8 to 15 for 90-97 and 100-107, any for `38;5;n`.
    Indexed(u8),
    /// A direct colour; each channel is the low byte of its parameter, as libghostty keeps it.
    Rgb(u8, u8, u8),
}

/// One thing an SGR sequence does to the pen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SgrAttr {
    /// SGR 0: every attribute and colour back to the default.
    Reset,
    /// SGR 1 (`true`); SGR 22 (`false`) is normal intensity and clears faint as well.
    Bold(bool),
    /// SGR 2.
    Faint,
    /// SGR 3 and 23.
    Italic(bool),
    /// SGR 4, 21, 24 and `4:n`.
    Underline(UnderlineStyle),
    /// SGR 5 and 6 (slow and rapid blink are one attribute) and 25.
    Blink(bool),
    /// SGR 7 and 27.
    Inverse(bool),
    /// SGR 8 and 28.
    Invisible(bool),
    /// SGR 9 and 29.
    Strikethrough(bool),
    /// SGR 53 and 55.
    Overline(bool),
    /// SGR 30-37, 90-97 and 38.
    Fg(SgrColour),
    /// SGR 40-47, 100-107 and 48.
    Bg(SgrColour),
    /// SGR 58.
    UnderlineColour(SgrColour),
    /// SGR 39.
    DefaultFg,
    /// SGR 49.
    DefaultBg,
    /// SGR 59.
    DefaultUnderlineColour,
}

/// The attributes of one SGR parameter list, in order; allocation-free and fused.
#[derive(Clone, Debug)]
pub struct SgrIter<'a> {
    params: &'a [u16],
    colons: SepSet,
    idx: usize,
}

impl<'a> SgrParams<'a> {
    /// The attributes in order. Unknown codes are skipped and the walk goes on; an empty list is one `Reset`.
    pub fn iter(&self) -> SgrIter<'a> {
        SgrIter {
            params: self.params,
            colons: self.colons,
            idx: 0,
        }
    }
}

impl Iterator for SgrIter<'_> {
    type Item = SgrAttr;

    fn next(&mut self) -> Option<SgrAttr> {
        while self.idx < self.params.len() {
            let (used, attr) = parse_one(self.params, self.colons, self.idx);
            // `parse_one` always uses at least one parameter (proved); the clamp is a guard against a hang.
            self.idx = self.idx.saturating_add(used.max(1));
            if attr.is_some() {
                return attr;
            }
        }
        if self.params.is_empty() && self.idx == 0 {
            self.idx = 1;
            return Some(SgrAttr::Reset);
        }
        None
    }
}

impl FusedIterator for SgrIter<'_> {}

/// Parses the group that starts at `start`: how many parameters it used (at least one, at most all that
/// remain) and the attribute, if the group is one.
fn parse_one(params: &[u16], colons: SepSet, start: usize) -> (usize, Option<SgrAttr>) {
    let Some((&code, tail)) = params.get(start..).and_then(<[u16]>::split_first) else {
        return (1, None);
    };
    let remaining = tail.len().saturating_add(1);
    if colons.is_colon(start) {
        let glen = group_len(remaining, colons, start);
        let group = params
            .get(start..)
            .and_then(|rest| rest.get(..glen))
            .unwrap_or_default();
        let attr = match (code, group) {
            (4, [_, style]) => Some(SgrAttr::Underline(underline_style(*style))),
            (38 | 48 | 58, _) => joined_colour(group).map(|colour| slot_attr(code, colour)),
            _ => None,
        };
        return (glen, attr);
    }
    match (code, tail) {
        (38 | 48 | 58, [5, index, ..]) => {
            (3, Some(slot_attr(code, SgrColour::Indexed(low(*index)))))
        }
        (38 | 48 | 58, [2, r, g, b, ..]) => (
            5,
            Some(slot_attr(code, SgrColour::Rgb(low(*r), low(*g), low(*b)))),
        ),
        // Cut short, or an unknown selector: the rest of the list is not attributes.
        (38 | 48 | 58, _) => (remaining, None),
        _ => (1, simple(code)),
    }
}

/// How many parameters, from `start`, are chained by colons: at least 1, at most `remaining`.
///
/// A colon after the last parameter joins nothing, so a trailing colon cannot reach past the list.
fn group_len(remaining: usize, colons: SepSet, start: usize) -> usize {
    let mut len = 1;
    while len < remaining && colons.is_colon(start.saturating_add(len).saturating_sub(1)) {
        len = len.saturating_add(1);
    }
    len
}

/// The colour of a colon group: `38:5:i`, `38:2:r:g:b` or `38:2:colour-space:r:g:b`; any other shape is none.
fn joined_colour(group: &[u16]) -> Option<SgrColour> {
    match group {
        [_, 5, index] => Some(SgrColour::Indexed(low(*index))),
        [_, 2, r, g, b] | [_, 2, _, r, g, b] => Some(SgrColour::Rgb(low(*r), low(*g), low(*b))),
        _ => None,
    }
}

/// The style of `4:n`; an unknown `n` is a single underline, as libghostty draws it.
const fn underline_style(n: u16) -> UnderlineStyle {
    match n {
        0 => UnderlineStyle::None,
        2 => UnderlineStyle::Double,
        3 => UnderlineStyle::Curly,
        4 => UnderlineStyle::Dotted,
        5 => UnderlineStyle::Dashed,
        _ => UnderlineStyle::Single,
    }
}

/// The attribute that sets `colour` in the slot a colour code (38, 48 or 58) names.
const fn slot_attr(code: u16, colour: SgrColour) -> SgrAttr {
    match code {
        38 => SgrAttr::Fg(colour),
        48 => SgrAttr::Bg(colour),
        _ => SgrAttr::UnderlineColour(colour),
    }
}

/// The attribute of a code that takes no sub-parameter, if it is one.
pub(crate) const fn simple(code: u16) -> Option<SgrAttr> {
    Some(match code {
        0 => SgrAttr::Reset,
        1 => SgrAttr::Bold(true),
        2 => SgrAttr::Faint,
        3 => SgrAttr::Italic(true),
        4 => SgrAttr::Underline(UnderlineStyle::Single),
        5 | 6 => SgrAttr::Blink(true),
        7 => SgrAttr::Inverse(true),
        8 => SgrAttr::Invisible(true),
        9 => SgrAttr::Strikethrough(true),
        21 => SgrAttr::Underline(UnderlineStyle::Double),
        22 => SgrAttr::Bold(false),
        23 => SgrAttr::Italic(false),
        24 => SgrAttr::Underline(UnderlineStyle::None),
        25 => SgrAttr::Blink(false),
        27 => SgrAttr::Inverse(false),
        28 => SgrAttr::Invisible(false),
        29 => SgrAttr::Strikethrough(false),
        30..=37 => SgrAttr::Fg(SgrColour::Indexed(low(code.saturating_sub(30)))),
        39 => SgrAttr::DefaultFg,
        40..=47 => SgrAttr::Bg(SgrColour::Indexed(low(code.saturating_sub(40)))),
        49 => SgrAttr::DefaultBg,
        53 => SgrAttr::Overline(true),
        55 => SgrAttr::Overline(false),
        59 => SgrAttr::DefaultUnderlineColour,
        90..=97 => SgrAttr::Fg(SgrColour::Indexed(low(code.saturating_sub(82)))),
        100..=107 => SgrAttr::Bg(SgrColour::Indexed(low(code.saturating_sub(92)))),
        _ => return None,
    })
}

/// The low byte of a parameter: what libghostty keeps of a channel or index above 255.
const fn low(value: u16) -> u8 {
    let [lo, _] = value.to_le_bytes();
    lo
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every list of up to five
    /// parameters over nine code classes, every colon mask, every start: at least one parameter used and
    /// never more than remain.
    #[test]
    fn parse_one_consumes_within_the_list_exhaustively() {
        let alphabet = [0u16, 2, 4, 5, 38, 48, 58, 99, 300];
        let mut checked = 0u64;
        for len in 1..=5u32 {
            let total = alphabet.len().pow(len);
            for n in 0..total {
                let mut rest = n;
                let params: Vec<u16> = (0..len)
                    .map(|_| {
                        let digit = rest % alphabet.len();
                        rest /= alphabet.len();
                        alphabet[digit]
                    })
                    .collect();
                for mask in 0..(1u32 << len) {
                    for start in 0..params.len() {
                        let (used, _) = parse_one(&params, SepSet(mask), start);
                        assert!(
                            used >= 1 && used <= params.len() - start,
                            "{params:?} {mask:b} {start}: {used}"
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 5_000_000, "the sweep shrank: {checked}");
    }
}
