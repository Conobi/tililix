//! The byte-stream state machine, the action registry and the sequence decoders (CSI, SGR, DCS, OSC).

mod action;
mod csi;
mod decode;
mod event;
mod kinds;
mod limits;
mod machine;
mod osc;
mod protocol;
#[cfg(any(test, kani))]
mod reference;
mod registry;
mod stats;
mod string;
mod table;
mod text;

#[cfg(kani)]
#[path = "../../kani/parser.rs"]
mod kani_proofs;
#[cfg(test)]
mod tests;

pub use action::*;
pub use decode::{DecodeStats, Decoder};
pub use event::{
    AbortReason, Csi, Dcs, Esc, Event, Flow, Leader, Osc, SepSet, Sink, StreamEvent, StreamKind,
    Terminator,
};
pub use kinds::{Handling as StringHandling, StrKind, STR_KINDS};
pub use limits::{
    DcsBudgets, Limits, LimitsError, OscBudgets, StreamBudgets, ValidatedLimits, MAX_INTERMEDIATES,
    MAX_PARAMS, PARSER_MAX_BYTES, STRING_BUFFER_MAX,
};
pub use machine::{Parser, ParserN};
pub use protocol::*;
pub use registry::{
    apc_handling, dcs_handling, osc_handling, Decoded, SeqDef, SeqKind, Skip, Spec, Support,
    REGISTRY,
};
pub use stats::ParserStats;
