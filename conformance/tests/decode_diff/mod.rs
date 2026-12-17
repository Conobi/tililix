//! Both sides of the decode differential: libghostty through the oracle subject, the engine through
//! its own parser and decoder, folded into the dump fields the decoders decide.

#![allow(dead_code)] // each test binary uses a part of this module

pub mod cases;
pub mod pen;

use tililix_conformance::diff::diff;
use tililix_conformance::divergence::{Context, DivergenceFile, Verdict};
use tililix_conformance::dump::StateDump;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::Subject;
use tililix_conformance::types::{normalise_events, Level, NormEvent, Size};
use tililix_engine::parser::{
    Action, ColourOp, ColourRequest, Decoder, DynSlot, Event, Flow, PaletteReset, Parser, Sink,
    ValidatedLimits,
};

pub const SIZE: Size = Size::new(2, 8);

/// Everything the engine side learns from one input.
struct Fold<'a> {
    decoder: Decoder,
    base: &'a StateDump,
    palette: Vec<(u8, u8, u8)>,
    fg: Option<(u8, u8, u8)>,
    bg: Option<(u8, u8, u8)>,
    cursor: Option<(u8, u8, u8)>,
    pen: pen::Pen,
    link: Option<Vec<u8>>,
    title: Option<String>,
    pwd: Option<Vec<u8>>,
    events: Vec<NormEvent>,
    cell: Option<(pen::Pen, Option<Vec<u8>>)>,
}

impl<'a> Fold<'a> {
    fn new(base: &'a StateDump) -> Fold<'a> {
        Fold {
            decoder: Decoder::new(),
            base,
            palette: base.colours.palette.clone().unwrap_or_default(),
            fg: base.colours.fg,
            bg: base.colours.bg,
            cursor: base.colours.cursor,
            pen: pen::Pen::default(),
            link: None,
            title: None,
            pwd: None,
            events: Vec::new(),
            cell: None,
        }
    }

    fn base_palette(&self, index: usize) -> Option<(u8, u8, u8)> {
        self.base.colours.palette.as_ref()?.get(index).copied()
    }
}

impl Sink for Fold<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        if let Event::Text(t) = &event {
            // The cases print `x` after the sequence: that cell carries the pen and the link.
            if self.cell.is_none() && !t.is_empty() {
                self.cell = Some((self.pen.clone(), self.link.clone()));
            }
            return Flow::Continue;
        }
        let Some(action) = self.decoder.decode(event) else {
            return Flow::Continue;
        };
        match action {
            Action::Sgr(attrs) => {
                for a in attrs.iter() {
                    self.pen.apply(a);
                }
            }
            Action::Hyperlink(link) => self.link = link.map(|l| l.uri.as_bytes().to_vec()),
            Action::Title(t) => {
                self.title = Some(t.to_owned());
                self.events.push(NormEvent::Title(t.to_owned()));
            }
            Action::Pwd(p) => {
                self.pwd = Some(p.to_vec());
                self.events.push(NormEvent::Pwd(p.to_vec()));
            }
            Action::Notify(n) => self.events.push(NormEvent::Notification {
                title: n.title.into_owned(),
                body: n.body.into_owned(),
            }),
            Action::Progress(p) => self.events.push(NormEvent::Progress(format!("{p:?}"))),
            Action::Bell => self.events.push(NormEvent::Bell),
            Action::Colour(ColourOp::Palette(items)) => {
                for it in items.iter() {
                    if let ColourRequest::Set(c) = it.request {
                        if let Some(slot) = self.palette.get_mut(usize::from(it.index)) {
                            *slot = (c.r, c.g, c.b);
                        }
                    }
                }
            }
            Action::Colour(ColourOp::PaletteReset(items)) => {
                for r in items.iter() {
                    match r {
                        PaletteReset::All => {
                            self.palette = self.base.colours.palette.clone().unwrap_or_default();
                        }
                        PaletteReset::Index(i) => {
                            let i = usize::from(i);
                            if let (Some(b), Some(slot)) =
                                (self.base_palette(i), self.palette.get_mut(i))
                            {
                                *slot = b;
                            }
                        }
                    }
                }
            }
            Action::Colour(ColourOp::Dynamic(items)) => {
                for it in items.iter() {
                    if let ColourRequest::Set(c) = it.request {
                        let v = Some((c.r, c.g, c.b));
                        match it.slot {
                            DynSlot::Foreground => self.fg = v,
                            DynSlot::Background => self.bg = v,
                            DynSlot::Cursor => self.cursor = v,
                            _ => {}
                        }
                    }
                }
            }
            Action::Colour(ColourOp::DynamicReset(slot)) => match slot {
                DynSlot::Foreground => self.fg = self.base.colours.fg,
                DynSlot::Background => self.bg = self.base.colours.bg,
                DynSlot::Cursor => self.cursor = self.base.colours.cursor,
                _ => {}
            },
            _ => {}
        }
        Flow::Continue
    }
}

/// A fresh oracle (libghostty keeps the dynamic colours, the palette and the working directory
/// across RIS, so a reused instance would leak one case into the next), the dump before anything
/// is fed, then the dump after `input`: the replies and events of this call only.
pub fn oracle_dumps(oracle: &mut OracleSubject, input: &[u8]) -> (StateDump, StateDump) {
    *oracle = oracle.fresh();
    let base = oracle.dump(Level::L1);
    oracle.feed(input);
    (base, oracle.dump(Level::L1))
}

/// The oracle's dump `theirs` with the fields these decoders decide replaced by the engine's own: title, pwd,
/// events, the three dynamic colours and the palette, and the style and link of cell (0, 0). Cell text,
/// cursor, history and modes are the oracle's; a pass therefore proves exactly the overlaid fields.
pub fn engine_dump(base: &StateDump, theirs: &StateDump, input: &[u8]) -> StateDump {
    let mut fold = Fold::new(base);
    let mut parser = Parser::new();
    parser.feed(input, &ValidatedLimits::DEFAULT, &mut fold);
    let mut out = theirs.clone();
    if let Some(t) = &fold.title {
        out.title = t.clone();
    }
    if let Some(p) = &fold.pwd {
        out.pwd = Some(p.clone());
    }
    out.events = normalise_events(std::mem::take(&mut fold.events));
    out.colours.fg = fold.fg;
    out.colours.bg = fold.bg;
    out.colours.cursor = fold.cursor;
    if out.colours.palette.is_some() {
        out.colours.palette = Some(fold.palette.clone());
    }
    if let Some((pen, link)) = &fold.cell {
        if let Some(cell) = out.screen.first_mut().and_then(|r| r.cells.first_mut()) {
            let default = |c: Option<(u8, u8, u8)>| c.unwrap_or((0, 0, 0));
            let style = pen.cell(&fold.palette, default(fold.fg), default(fold.bg));
            cell.fg = style.fg;
            cell.bg = style.bg;
            cell.underline_colour = style.underline_colour;
            cell.underline = style.underline;
            cell.attrs = style.attrs;
            cell.link = link.clone();
        }
    }
    out
}

/// Whether `id` could really have fired for `bytes`: the triggers are loose (an entry fires on any
/// sequence of its kind), so a random case that an entry explains must also contain the input
/// shape the entry is about, or the entry would hide a new difference.
pub fn plausible(id: &str, bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let params = text
        .trim_start_matches("\x1b[")
        .split('m')
        .next()
        .unwrap_or("");
    let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    match id {
        "csi-trailing-empty-param" => {
            params.starts_with([';', ':'])
                || params.ends_with([';', ':'])
                || has(&[";;", ";:", ":;", "::"])
        }
        "sgr-colon-after-an-empty-parameter" => params.starts_with(':'),
        "sgr-colon-unknown-colour-space" => has(&["38:1", "48:1", "58:1"]),
        "sgr-colon-colour-extra-member" | "sgr-cut-colour-forms" => {
            has(&["38", "48", "58", "53"]) || params.contains(':')
        }
        // `OSC 0`/`OSC 2` with the number straight followed by the terminator.
        "osc-title-without-separator" => {
            matches!(bytes, [0x1b, b']', b'0' | b'2', 0x07 | 0x1b | 0x9c, ..])
        }
        // Only a title past the 1024-byte cut holding a multi-byte scalar can differ there.
        "osc-title-cut-inside-scalar" => {
            (text.starts_with("\x1b]0") || text.starts_with("\x1b]2"))
                && bytes.len() > 1024
                && !bytes.is_ascii()
        }
        "osc-notification-and-progress-refusals" => {
            text.starts_with("\x1b]9") || text.starts_with("\x1b]777")
        }
        "osc-8-parameters-over-512" => text.starts_with("\x1b]8"),
        _ => false,
    }
}

/// The field differences between libghostty and the engine side for `input`.
pub fn diffs(
    oracle: &mut OracleSubject,
    input: &[u8],
) -> Vec<tililix_conformance::diff::FieldDiff> {
    let (base, theirs) = oracle_dumps(oracle, input);
    diff(&theirs, &engine_dump(&base, &theirs, input))
}

/// Feeds `input` to both and classifies the differences; `Equal` or the id of the entry that explains them.
pub fn verdict(oracle: &mut OracleSubject, div: &mut DivergenceFile, input: &[u8]) -> Verdict {
    let (base, theirs) = oracle_dumps(oracle, input);
    let ours = engine_dump(&base, &theirs, input);
    div.classify(&diff(&theirs, &ours), &Context::new(input, SIZE))
}
