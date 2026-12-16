//! OSC 4, 10 to 19, 104 and 110 to 119: the decoders and the lazy item iterators of the colour carriers.
//!
//! The carriers (`PaletteItems` and friends) hold payload bytes; the decoders only check that a list has a
//! first valid item. The iterators parse on demand, in order, with libghostty's rules: tokens split at `;`
//! with empty tokens skipped; OSC 4 and 10 to 19 stop at the first malformed entry, OSC 104 skips it.

use super::spec;
use crate::parser::action::{
    Action, ColourOp, DynSlot, DynamicItems, PaletteItems, PaletteResetItems,
};
use crate::parser::event::Osc;
use crate::parser::protocol::Rgb;
use crate::parser::registry::{Decoded, Skip};

/// Highest index OSC 4 and 104 accept as a special colour (256 to 260: bold, underline, blink, reverse, italic).
const LAST_SPECIAL: u16 = 260;
/// Highest index libghostty parses at all (`u9`).
const INDEX_MAX: u16 = 511;

/// What one colour value asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourRequest {
    /// Set the colour.
    Set(Rgb),
    /// Report the colour (`?`); the reply echoes the sequence's terminator.
    Query,
}

/// One OSC 4 entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    /// Palette index, 0 to 255.
    pub index: u8,
    /// Set or query.
    pub request: ColourRequest,
}

/// One OSC 10 to 19 value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicItem {
    /// The slot it addresses.
    pub slot: DynSlot,
    /// Set or query.
    pub request: ColourRequest,
}

/// One OSC 104 entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteReset {
    /// Reset the whole palette (no entry, or no readable entry).
    All,
    /// Reset one entry.
    Index(u8),
}

/// The next non-empty `;`-separated token, advancing `rest`.
fn next_token<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    loop {
        if rest.is_empty() {
            return None;
        }
        let end = rest.iter().position(|&b| b == b';').unwrap_or(rest.len());
        let (token, tail) = rest.split_at(end);
        *rest = tail.get(1..).unwrap_or_default();
        if !token.is_empty() {
            return Some(token);
        }
    }
}

/// A decimal index up to 511; signs, separators and larger values are `None`.
fn parse_index(token: &[u8]) -> Option<u16> {
    if token.is_empty() {
        return None;
    }
    let mut value = 0u16;
    for &b in token {
        let digit = b.checked_sub(b'0').filter(|d| *d <= 9)?;
        value = value.checked_mul(10)?.checked_add(u16::from(digit))?;
        if value > INDEX_MAX {
            return None;
        }
    }
    Some(value)
}

/// `?` is a query; anything else must be a colour specification.
fn request_of(token: &[u8]) -> Option<ColourRequest> {
    if token == b"?" {
        Some(ColourRequest::Query)
    } else {
        spec::parse(token).map(ColourRequest::Set)
    }
}

/// The entries of an OSC 4 payload, in order, up to the first malformed pair.
#[derive(Clone, Debug)]
pub struct PaletteIter<'a> {
    rest: &'a [u8],
    stopped: bool,
}

/// One step of `PaletteIter`.
enum Pair {
    Item(PaletteItem),
    Special,
    Stop,
}

impl PaletteIter<'_> {
    /// Reads the next index and value tokens.
    fn pair(&mut self) -> Pair {
        let (Some(index), Some(value)) = (next_token(&mut self.rest), next_token(&mut self.rest))
        else {
            return Pair::Stop;
        };
        let Some(index) = parse_index(index) else {
            return Pair::Stop;
        };
        if index > LAST_SPECIAL {
            return Pair::Stop;
        }
        let Some(request) = request_of(value) else {
            return Pair::Stop;
        };
        match u8::try_from(index) {
            Ok(index) => Pair::Item(PaletteItem { index, request }),
            Err(_) => Pair::Special,
        }
    }
}

impl Iterator for PaletteIter<'_> {
    type Item = PaletteItem;

    fn next(&mut self) -> Option<PaletteItem> {
        while !self.stopped {
            match self.pair() {
                Pair::Item(item) => return Some(item),
                Pair::Special => {}
                Pair::Stop => self.stopped = true,
            }
        }
        None
    }
}

impl<'a> PaletteItems<'a> {
    /// The entries in order, up to the first malformed pair (xterm's rule); special-colour indexes are skipped.
    pub fn iter(&self) -> PaletteIter<'a> {
        PaletteIter {
            rest: self.payload,
            stopped: false,
        }
    }
}

/// The values of an OSC 10 to 19 payload for consecutive slots, up to the first malformed one.
#[derive(Clone, Debug)]
pub struct DynamicIter<'a> {
    rest: &'a [u8],
    slot: Option<DynSlot>,
}

impl Iterator for DynamicIter<'_> {
    type Item = DynamicItem;

    fn next(&mut self) -> Option<DynamicItem> {
        let slot = self.slot?;
        let request = next_token(&mut self.rest).and_then(request_of);
        let Some(request) = request else {
            self.slot = None;
            return None;
        };
        self.slot = DynSlot::from_offset(slot.offset().saturating_add(1));
        Some(DynamicItem { slot, request })
    }
}

impl<'a> DynamicItems<'a> {
    /// The values in order, each for the next slot after `first()`, up to the first malformed one.
    pub fn iter(&self) -> DynamicIter<'a> {
        DynamicIter {
            rest: self.payload,
            slot: Some(self.first),
        }
    }
}

/// The entries of an OSC 104 payload: unreadable ones are skipped, and an empty result is "reset all".
#[derive(Clone, Debug)]
pub struct PaletteResetIter<'a> {
    rest: &'a [u8],
    any: bool,
    done: bool,
}

impl Iterator for PaletteResetIter<'_> {
    type Item = PaletteReset;

    fn next(&mut self) -> Option<PaletteReset> {
        while !self.done {
            let Some(token) = next_token(&mut self.rest) else {
                self.done = true;
                return (!self.any).then_some(PaletteReset::All);
            };
            if let Some(index) = parse_index(token).filter(|i| *i <= LAST_SPECIAL) {
                self.any = true;
                if let Ok(index) = u8::try_from(index) {
                    return Some(PaletteReset::Index(index));
                }
            }
        }
        None
    }
}

impl<'a> PaletteResetItems<'a> {
    /// The entries to reset; yields `All` once when none was readable (including an empty payload).
    pub fn iter(&self) -> PaletteResetIter<'a> {
        PaletteResetIter {
            rest: self.payload,
            any: false,
            done: false,
        }
    }
}

/// The slot of OSC `number` for a group starting at `base` (10 or 110).
fn slot_of(number: u16, base: u16) -> Option<DynSlot> {
    DynSlot::from_offset(u8::try_from(number.checked_sub(base)?).ok()?)
}

/// OSC 4: palette entries to set or query; at least one valid pair.
pub(crate) fn palette<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let items = PaletteItems::new(osc.payload, osc.terminator);
    if items.iter().next().is_none() {
        return Err(Skip::Malformed);
    }
    Ok(Action::Colour(ColourOp::Palette(items)))
}

/// OSC 104: never malformed (an empty list resets everything).
pub(crate) fn palette_reset<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    Ok(Action::Colour(ColourOp::PaletteReset(
        PaletteResetItems::new(osc.payload),
    )))
}

/// OSC 10 to 19: values for consecutive slots; at least one valid value.
pub(crate) fn dynamic<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let first = slot_of(osc.number, 10).ok_or(Skip::Unknown)?;
    let items = DynamicItems::new(first, osc.payload, osc.terminator);
    if items.iter().next().is_none() {
        return Err(Skip::Malformed);
    }
    Ok(Action::Colour(ColourOp::Dynamic(items)))
}

/// OSC 110 to 119: takes no argument (libghostty ignores the reset when one follows).
pub(crate) fn dynamic_reset<'a>(osc: &Osc<'a>) -> Decoded<'a> {
    let slot = slot_of(osc.number, 110).ok_or(Skip::Unknown)?;
    let mut rest = osc.payload;
    if next_token(&mut rest).is_some() {
        return Err(Skip::Malformed);
    }
    Ok(Action::Colour(ColourOp::DynamicReset(slot)))
}
