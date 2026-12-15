//! Counters the parser keeps instead of logging.

use super::kinds::STR_KINDS;

/// Refusal and cancel counters (chunk invariant) and path counters (chunk dependent). Saturating, `Copy` data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParserStats {
    /// CSIs refused for a 33rd parameter.
    pub csi_params_dropped: u64,
    /// CSIs refused for a third intermediate.
    pub csi_intermediates_dropped: u64,
    /// CSIs refused for a parameter or leader out of order.
    pub csi_malformed: u64,
    /// CSIs refused for a colon outside a plain `m`.
    pub csi_colon_dropped: u64,
    /// ESC sequences refused for a third intermediate.
    pub esc_intermediates_dropped: u64,
    /// DCS headers refused (any cause).
    pub dcs_header_dropped: u64,
    /// Sequences cancelled by a byte 0x80-0xFF.
    pub cancelled_by_high_byte: u64,
    /// Strings cancelled by CAN or SUB.
    pub strings_cancelled: u64,
    /// Strings cancelled by `ESC` plus a byte other than `\`.
    pub strings_cancelled_by_esc: u64,
    /// Strings refused or aborted over budget, per `StrKind::index`.
    pub strings_over_budget: [u64; STR_KINDS],
    /// U+FFFD emitted for invalid UTF-8.
    pub replacement_chars: u64,
    /// Streams the sink ended with `Flow::AbortStream` (chunk dependent).
    pub streams_aborted_by_sink: u64,
    /// Largest string buffer length seen (chunk dependent).
    pub buffer_peak: usize,
    /// CSIs taken by the whole-sequence fast path (chunk dependent).
    pub fast_csi: u64,
    /// CSIs taken by the byte-wise machine (chunk dependent).
    pub slow_csi: u64,
}

impl ParserStats {
    /// The copy with the chunk-dependent counters cleared: what a split must not change.
    pub fn chunk_invariant(mut self) -> ParserStats {
        self.streams_aborted_by_sink = 0;
        self.buffer_peak = 0;
        self.fast_csi = 0;
        self.slow_csi = 0;
        self
    }
}

/// Saturating increment.
pub(super) fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}
