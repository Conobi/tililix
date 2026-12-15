//! The byte-stream state machine, the action registry and the sequence decoders (CSI, SGR, DCS, OSC).

mod csi;
mod event;
mod kinds;
mod limits;
mod machine;
#[cfg(any(test, kani))]
mod reference;
mod stats;
mod string;
mod table;
mod text;

#[cfg(kani)]
#[path = "../../kani/parser.rs"]
mod kani_proofs;
#[cfg(test)]
mod tests;

pub use event::{
    AbortReason, Csi, Dcs, Esc, Event, Flow, Leader, Osc, SepSet, Sink, StreamEvent, StreamKind,
    Terminator,
};
pub use kinds::{StrKind, STR_KINDS};
pub use limits::{
    DcsBudgets, Limits, LimitsError, OscBudgets, StreamBudgets, ValidatedLimits, MAX_INTERMEDIATES,
    MAX_PARAMS, PARSER_MAX_BYTES, STRING_BUFFER_MAX,
};
pub use machine::{Parser, ParserN};
pub use stats::ParserStats;
