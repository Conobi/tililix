//! OSC 4, 10 to 12, 104 and 110 to 112 over the terminal's colours, with replies echoing the request's terminator.

use super::reports::ReplyOut;
use super::state::Term;
use crate::effects::{ColourSlot, Reply};
use crate::parser::{ColourOp, ColourRequest, DynSlot, PaletteReset, Rgb, Terminator};

/// Most items one colour operation acts on; OSC 4 has 256 entries, so honest programs never reach it.
pub(crate) const MAX_COLOUR_ITEMS: usize = 512;

/// Applies one parsed colour operation; queries are answered through `out`.
pub(crate) fn apply(term: &mut Term, op: ColourOp<'_>, out: &mut dyn ReplyOut) {
    match op {
        ColourOp::Palette(items) => {
            let terminator = items.terminator;
            for item in items.iter().take(MAX_COLOUR_ITEMS) {
                match item.request {
                    ColourRequest::Set(rgb) => term.colours.set_palette(item.index, rgb),
                    ColourRequest::Query => {
                        let c = term.colours.palette_entry(item.index);
                        out.reply(Reply::Colour {
                            slot: ColourSlot::Palette(item.index),
                            rgb: (c.r, c.g, c.b),
                            terminator,
                        });
                    }
                }
            }
        }
        ColourOp::Dynamic(items) => {
            let terminator = items.terminator;
            for item in items.iter().take(MAX_COLOUR_ITEMS) {
                dynamic(term, out, item.slot, item.request, terminator);
            }
        }
        ColourOp::PaletteReset(items) => {
            for item in items.iter().take(MAX_COLOUR_ITEMS) {
                match item {
                    PaletteReset::All => term.colours.reset_palette(),
                    PaletteReset::Index(i) => term.colours.reset_entry(i),
                }
            }
        }
        ColourOp::DynamicReset(slot) => match slot {
            DynSlot::Foreground => term.colours.set_foreground(None),
            DynSlot::Background => term.colours.set_background(None),
            DynSlot::Cursor => term.colours.set_cursor(None),
            _ => {}
        },
    }
}

fn dynamic(
    term: &mut Term,
    out: &mut dyn ReplyOut,
    slot: DynSlot,
    req: ColourRequest,
    terminator: Terminator,
) {
    let colours = &mut term.colours;
    match (slot, req) {
        (DynSlot::Foreground, ColourRequest::Set(c)) => colours.set_foreground(Some(c)),
        (DynSlot::Background, ColourRequest::Set(c)) => colours.set_background(Some(c)),
        (DynSlot::Cursor, ColourRequest::Set(c)) => colours.set_cursor(Some(c)),
        (DynSlot::Foreground, ColourRequest::Query) => {
            answer(out, ColourSlot::Foreground, Some(colours.fg), terminator)
        }
        (DynSlot::Background, ColourRequest::Query) => {
            answer(out, ColourSlot::Background, Some(colours.bg), terminator)
        }
        (DynSlot::Cursor, ColourRequest::Query) => answer(
            out,
            ColourSlot::Cursor,
            Some(colours.cursor.unwrap_or(colours.fg)),
            terminator,
        ),
        _ => {}
    }
}

fn answer(out: &mut dyn ReplyOut, slot: ColourSlot, rgb: Option<Rgb>, terminator: Terminator) {
    if let Some(c) = rgb {
        out.reply(Reply::Colour {
            slot,
            rgb: (c.r, c.g, c.b),
            terminator,
        });
    }
}
