//! The sequence registry: one row per sequence the decoder knows, and the metadata that documents it.
//!
//! `rows.rs` holds the single `registry!` invocation. It expands to `REGISTRY` (the metadata), to one
//! `decode_*` function per event kind (a `match` on the sequence's key, so there is no second dispatch
//! table) and to the string-kind functions the parser's framer calls (`osc_handling`, `dcs_handling`,
//! `apc_handling`). `macros.rs` holds the row grammar.

#[macro_use]
mod macros;
mod rows;

use super::action::Action;
use super::kinds::Handling;

pub use rows::{apc_handling, dcs_handling, osc_handling, REGISTRY};
pub(crate) use rows::{decode_c0, decode_csi, decode_dcs, decode_esc, decode_osc};

/// Which kind of parser event a row decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeqKind {
    /// A C0 control byte.
    C0,
    /// `ESC` intermediates final.
    Esc,
    /// A control sequence.
    Csi,
    /// An operating-system command, keyed by its number.
    Osc,
    /// A device control string, keyed by its header intermediates and final.
    Dcs,
    /// An application program command, keyed by its first payload byte.
    Apc,
}

/// Where a sequence is defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spec {
    /// ECMA-48.
    Ecma48,
    /// DEC terminals.
    Dec,
    /// xterm.
    Xterm,
    /// The Kitty protocols.
    Kitty,
    /// Anything else, named.
    Ext(&'static str),
}

/// How much the engine does with a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Decoded to an action.
    Supported,
    /// Decoded, deliberately without effect.
    ParsedIgnored(&'static str),
    /// Listed in the matrix and skipped by the parser.
    Unsupported,
}

/// Why an event produced no action; exactly one decode counter per reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// No row matches the shape.
    Unknown,
    /// A row matches, the engine does not implement it.
    Unsupported,
    /// A row matches, the sequence is parsed and ignored on purpose.
    Ignored,
    /// A row matches, the parameters are out of its grammar.
    Malformed,
}

/// The result of decoding one event.
pub type Decoded<'a> = Result<Action<'a>, Skip>;

/// One sequence: its key, its place in the standards, its documentation and its own test vector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqDef {
    /// Short stable name: `CUU`, `DECRQM`, `OSC52`.
    pub id: &'static str,
    /// The event kind.
    pub kind: SeqKind,
    /// The CSI private marker byte (`<`, `=`, `>`, `?`), if the key has one.
    pub leader: Option<u8>,
    /// The intermediates of the key, at most two.
    pub intermediates: &'static [u8],
    /// The final byte (C0, ESC, CSI, DCS), the OSC number, or the APC selector byte.
    pub final_or_number: u16,
    /// Fewest and most parameters the decoder accepts; more or fewer is malformed.
    pub arity: (u8, u8),
    /// Where the sequence is defined.
    pub spec: Spec,
    /// What the engine does with it.
    pub support: Support,
    /// Terminfo capabilities that emit it.
    pub caps: &'static [&'static str],
    /// One line of documentation.
    pub doc: &'static str,
    /// One valid sequence.
    pub sample: &'static [u8],
    /// What the sample must decode to (`None` for rows without an action).
    pub expect: Option<Action<'static>>,
    /// How the parser frames the string, for OSC, DCS and APC rows.
    pub handling: Option<Handling>,
}

/// Applies a row's support level and arity, then its decode body.
#[inline(always)]
pub(crate) fn run<'a>(
    support: Support,
    arity: (u8, u8),
    params: usize,
    body: impl FnOnce() -> Decoded<'a>,
) -> Decoded<'a> {
    match support {
        Support::Unsupported => Err(Skip::Unsupported),
        Support::ParsedIgnored(_) => Err(Skip::Ignored),
        Support::Supported => {
            if params < usize::from(arity.0) || params > usize::from(arity.1) {
                Err(Skip::Malformed)
            } else {
                body()
            }
        }
    }
}

/// The first two intermediates as a key, 0 where absent (real intermediates are 0x20 to 0x2F).
#[inline(always)]
pub(crate) fn pair(intermediates: &[u8]) -> (u8, u8) {
    (
        intermediates.first().copied().unwrap_or(0),
        intermediates.get(1).copied().unwrap_or(0),
    )
}
