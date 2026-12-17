//! Streams generated from the sequence registry: every supported row, valid parameter shapes,
//! printable runs of every width class and cut points, as a pure function of `(seed, index)`.

use tililix_engine::parser::{SeqDef, SeqKind, Support, REGISTRY};

use crate::corpus::Stream;
use crate::shapes::Rng;
use crate::types::Size;

/// The seed the smoke, full and nightly tiers share.
pub const SEED: u64 = 0x6A7E;
/// Bytes one stream may hold.
pub const MAX_BYTES: usize = 64 * 1024;
/// Items (sequences or text runs) one stream may hold.
pub const MAX_ITEMS: usize = 2_000;
/// Supported rows guaranteed in each stream, so that every row appears in many streams.
const ROWS_PER_STREAM: usize = 8;

const NUMBERS: [u32; 16] = [
    0, 1, 2, 3, 4, 5, 7, 8, 10, 24, 25, 80, 100, 255, 1000, 65535,
];
const WORDS: [&str; 6] = ["hello", "Zz09", "a b c", "tab\there", "~!@#", "x"];
const WIDE: [&str; 6] = [
    "\u{4e2d}",
    "\u{1f600}",
    "\u{ff21}",
    "e\u{301}",
    "\u{1f468}\u{200d}\u{1f469}",
    "\u{1f1fa}\u{1f1f8}",
];
const SIZES: [(u16, u16); 4] = [(5, 20), (10, 40), (24, 80), (3, 7)];
/// The window operations the grammar emits: the state reports and the title stack, never a resize.
const WINDOW_OPS: [u32; 4] = [11, 18, 22, 23];

/// What the generator may emit.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Emit the shapes the engine cancels and libghostty dispatches (a string cut by ESC), which fire
    /// reviewed divergences and would truncate most streams.
    pub allow_fired: bool,
}

fn supported() -> Vec<&'static SeqDef> {
    REGISTRY
        .iter()
        .filter(|d| d.support == Support::Supported)
        .collect()
}

fn pick<'a, T>(rng: &mut Rng, items: &'a [T]) -> &'a T {
    &items[usize::try_from(rng.below(items.len() as u64)).unwrap_or(0)]
}

fn params(rng: &mut Rng, def: &SeqDef) -> String {
    let (lo, hi) = def.arity;
    let n = lo
        + u8::try_from(rng.below(u64::from(hi.min(lo.saturating_add(6)).saturating_sub(lo)) + 1))
            .unwrap_or(0);
    let mut out = String::new();
    for i in 0..n {
        if i > 0 {
            out.push(if def.id == "SGR" && rng.below(5) == 0 {
                ':'
            } else {
                ';'
            });
        }
        if rng.below(6) != 0 {
            out.push_str(&pick(rng, &NUMBERS).to_string());
        }
    }
    out
}

fn render(rng: &mut Rng, def: &SeqDef, opts: Options, out: &mut Vec<u8>) {
    match def.kind {
        SeqKind::C0 | SeqKind::Esc | SeqKind::Dcs | SeqKind::Apc => {
            out.extend_from_slice(def.sample)
        }
        SeqKind::Osc => {
            out.extend_from_slice(b"\x1b]");
            out.extend_from_slice(def.final_or_number.to_string().as_bytes());
            let payloads: [&[u8]; 4] = [b";?", b";rgb:ff/00/80", b";Title", b";1;x"];
            out.extend_from_slice(pick::<&[u8]>(rng, &payloads));
            let ends: [&[u8]; 2] = [b"\x07", b"\x1b\\"];
            out.extend_from_slice(pick::<&[u8]>(rng, &ends));
            if opts.allow_fired && rng.below(4) == 0 {
                out.extend_from_slice(b"\x1b]0;cut\x1bM");
            }
        }
        SeqKind::Csi if def.id == "XTWINOPS" => {
            out.extend_from_slice(format!("\x1b[{}t", pick(rng, &WINDOW_OPS)).as_bytes());
        }
        SeqKind::Csi => {
            out.extend_from_slice(b"\x1b[");
            if let Some(l) = def.leader {
                out.push(l);
            }
            out.extend_from_slice(params(rng, def).as_bytes());
            out.extend_from_slice(def.intermediates);
            if rng.below(40) == 0 {
                // A cut point: CAN abandons the sequence, so nothing runs.
                out.push(0x18);
                return;
            }
            out.push(u8::try_from(def.final_or_number).unwrap_or(b'm'));
        }
    }
}

fn text(rng: &mut Rng, out: &mut Vec<u8>) {
    match rng.below(4) {
        0 => out.extend_from_slice(pick(rng, &WORDS).as_bytes()),
        1 => out.extend_from_slice(pick(rng, &WIDE).as_bytes()),
        2 => out.extend_from_slice(b"\r\n"),
        _ => {
            for _ in 0..rng.below(30) {
                out.push(b'a' + u8::try_from(rng.below(26)).unwrap_or(0));
            }
        }
    }
}

/// The grid of stream `index`.
pub fn size_of(index: usize) -> Size {
    let (r, c) = SIZES[index % SIZES.len()];
    Size::new(r, c)
}

/// Stream number `index` of `seed`: a pure function, at most [`MAX_BYTES`] and [`MAX_ITEMS`].
pub fn stream(seed: u64, index: usize, opts: Options) -> Vec<u8> {
    let rows = supported();
    let mut rng = Rng::new(seed ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut out = Vec::new();
    let mut items = 0usize;
    let guaranteed: Vec<usize> = (0..ROWS_PER_STREAM)
        .map(|j| index.wrapping_mul(ROWS_PER_STREAM).wrapping_add(j) % rows.len())
        .collect();
    for slot in 0..(ROWS_PER_STREAM + 6) {
        let def = match guaranteed.get(slot) {
            Some(i) => rows[*i],
            None => *pick(&mut rng, &rows),
        };
        for _ in 0..(1 + rng.below(3)) {
            text(&mut rng, &mut out);
            items += 1;
        }
        render(&mut rng, def, opts, &mut out);
        items += 1;
        if out.len() > MAX_BYTES - 256 || items >= MAX_ITEMS - 4 {
            break;
        }
    }
    text(&mut rng, &mut out);
    out.truncate(MAX_BYTES);
    out
}

/// The first `count` streams of `seed` as comparison inputs.
pub fn streams(seed: u64, count: usize, opts: Options) -> Vec<Stream> {
    (0..count)
        .map(|i| Stream {
            name: format!("grammar:{seed:x}:{i}"),
            size: size_of(i),
            bytes: stream(seed, i, opts),
            graphics: false,
        })
        .collect()
}

/// How many of the first `count` streams hit each supported row, by id.
pub fn row_counts(seed: u64, count: usize, opts: Options) -> Vec<(&'static str, usize)> {
    let mut counts: std::collections::BTreeMap<&'static str, usize> =
        supported().iter().map(|d| (d.id, 0)).collect();
    for i in 0..count {
        for id in crate::coverage::rows_of(&stream(seed, i, opts)) {
            if let Some(n) = counts.get_mut(id) {
                *n += 1;
            }
        }
    }
    counts.into_iter().collect()
}
