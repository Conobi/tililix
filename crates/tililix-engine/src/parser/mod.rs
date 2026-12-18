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
#[cfg(test)]
mod reference;
mod registry;
mod stats;
mod string;
mod table;
#[cfg(test)]
mod tests;
mod text;

pub use action::*;
pub(crate) use decode::count;
pub use decode::dcs::{TcapIter, TcapName, TcapRequest, TCAP_NAME_MAX};
pub(crate) use decode::sgr::simple as sgr_simple;
pub use decode::sgr::{SgrAttr, SgrColour, SgrIter, UnderlineStyle};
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
pub use osc::colour::{
    ColourRequest, DynamicItem, DynamicIter, PaletteItem, PaletteIter, PaletteReset,
    PaletteResetIter,
};
pub use protocol::*;
pub use registry::{
    apc_handling, dcs_handling, osc_handling, Decoded, SeqDef, SeqKind, Skip, Spec, Support,
    REGISTRY,
};
pub use stats::ParserStats;

/// Work counters of the current thread, for the hard bounds of the worst-case gates (feature `work-counters`).
#[cfg(feature = "work-counters")]
pub mod work {
    /// Zeroes every counter.
    pub fn reset() {
        super::text::SCANNED_BYTES.with(|c| c.set(0));
        super::machine::CSI_PARAM_STEPS.with(|c| c.set(0));
    }

    /// Bytes the ground loop's text scan examined since `reset`.
    pub fn scanned_bytes() -> u64 {
        super::text::SCANNED_BYTES.with(|c| c.get())
    }

    /// Parameter slots `CSI` bodies have written (or been refused) since `reset`.
    pub fn csi_param_steps() -> u64 {
        super::machine::CSI_PARAM_STEPS.with(|c| c.get())
    }
}
