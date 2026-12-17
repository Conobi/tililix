//! The collector shared by CSI sequences and DCS headers: parameters, intermediates, leader, colons.

use super::event::{Csi, Leader, SepSet};
use super::limits::MAX_INTERMEDIATES;
use super::table::State;

/// Why a header byte refuses the sequence; the machine maps it to a counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// A parameter or leader out of order, or a colon or leader in a DCS header.
    Malformed,
    /// A third intermediate.
    Intermediates,
    /// A 33rd parameter.
    Params,
}

/// Where the collector is in `leader? params* intermediates*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    /// Nothing collected yet: a leader is still allowed.
    Entry,
    /// A leader or a parameter byte was seen.
    Param,
    /// At least one intermediate was seen.
    Inter,
}

impl Phase {
    /// The phase a CSI or DCS-header state stands for.
    pub(super) const fn of(state: State) -> Phase {
        match state {
            State::CsiParam | State::DcsParam => Phase::Param,
            State::CsiIntermediate | State::DcsIntermediate => Phase::Inter,
            _ => Phase::Entry,
        }
    }

    /// The machine state for this phase.
    pub(super) const fn state(self, dcs: bool) -> State {
        match (self, dcs) {
            (Phase::Entry, false) => State::CsiEntry,
            (Phase::Param, false) => State::CsiParam,
            (Phase::Inter, false) => State::CsiIntermediate,
            (Phase::Entry, true) => State::DcsEntry,
            (Phase::Param, true) => State::DcsParam,
            (Phase::Inter, true) => State::DcsIntermediate,
        }
    }
}

/// Parameters, intermediates and flags of the sequence being collected. `P` is the parameter limit.
#[derive(Clone, Debug)]
pub(super) struct CsiBuf<const P: usize> {
    pub(super) params: [u16; P],
    pub(super) params_len: usize,
    pub(super) inter: [u8; MAX_INTERMEDIATES],
    pub(super) inter_len: usize,
    pub(super) leader: Option<Leader>,
    pub(super) colons: u32,
    pub(super) saw_colon: bool,
    /// The last parameter has no digit yet (it follows a `;` or `:`).
    pub(super) tail_empty: bool,
    pub(super) final_byte: u8,
    /// An ESC sequence passed its intermediate limit; its final byte dispatches nothing.
    pub(super) refused: bool,
}

impl<const P: usize> CsiBuf<P> {
    pub(super) const fn new() -> Self {
        CsiBuf {
            params: [0; P],
            params_len: 0,
            inter: [0; MAX_INTERMEDIATES],
            inter_len: 0,
            leader: None,
            colons: 0,
            saw_colon: false,
            tail_empty: false,
            final_byte: 0,
            refused: false,
        }
    }

    /// Forgets the sequence; parameter slots are zeroed when a parameter starts, not here.
    pub(super) fn reset(&mut self) {
        self.params_len = 0;
        self.inter_len = 0;
        self.leader = None;
        self.colons = 0;
        self.saw_colon = false;
        self.tail_empty = false;
        self.final_byte = 0;
        self.refused = false;
    }

    pub(super) fn params_slice(&self) -> &[u16] {
        self.params.get(..self.params_len).unwrap_or(&[])
    }

    pub(super) fn inter_slice(&self) -> &[u8] {
        self.inter.get(..self.inter_len).unwrap_or(&[])
    }

    /// Adds an intermediate if there is room; the caller checks the limit first.
    pub(super) fn push_inter(&mut self, b: u8) {
        if let Some(slot) = self.inter.get_mut(self.inter_len) {
            *slot = b;
            self.inter_len = self.inter_len.saturating_add(1);
        }
    }

    /// Feeds one byte of `0x20..=0x3F`; returns the next phase or why the sequence is refused.
    ///
    /// In a DCS header (`dcs`) a colon or a leader refuses the sequence. Other bytes are ignored.
    pub(super) fn push(&mut self, b: u8, phase: Phase, dcs: bool) -> Result<Phase, Refusal> {
        match b {
            0x20..=0x2F => {
                if self.inter_len >= MAX_INTERMEDIATES {
                    return Err(Refusal::Intermediates);
                }
                self.push_inter(b);
                Ok(Phase::Inter)
            }
            0x30..=0x3B => {
                if phase == Phase::Inter || (dcs && b == b':') {
                    return Err(Refusal::Malformed);
                }
                self.param_byte(b)?;
                Ok(Phase::Param)
            }
            0x3C..=0x3F => {
                if phase != Phase::Entry || dcs {
                    return Err(Refusal::Malformed);
                }
                self.leader = Leader::from_byte(b);
                Ok(Phase::Param)
            }
            _ => Ok(phase),
        }
    }

    /// A digit, `;` or `:`: the 33rd parameter is refused at the byte that starts it.
    fn param_byte(&mut self, b: u8) -> Result<(), Refusal> {
        if self.params_len == 0 {
            self.start_param()?;
        }
        let last = self.params_len.saturating_sub(1);
        if b.is_ascii_digit() {
            self.tail_empty = false;
            if let Some(slot) = self.params.get_mut(last) {
                let value = u32::from(*slot)
                    .saturating_mul(10)
                    .saturating_add(u32::from(b.wrapping_sub(b'0')));
                *slot = u16::try_from(value.min(u32::from(u16::MAX))).unwrap_or(u16::MAX);
            }
            return Ok(());
        }
        if b == b':' {
            self.saw_colon = true;
            let bit = u32::try_from(last)
                .ok()
                .and_then(|n| 1u32.checked_shl(n))
                .unwrap_or(0);
            self.colons |= bit;
        }
        self.start_param()
    }

    fn start_param(&mut self) -> Result<(), Refusal> {
        let Some(slot) = self.params.get_mut(self.params_len) else {
            return Err(Refusal::Params);
        };
        *slot = 0;
        self.params_len = self.params_len.saturating_add(1);
        self.tail_empty = true;
        Ok(())
    }

    /// Colons are legal only before a final `m`, whatever the leader or intermediates (as in
    /// libghostty's `Parser.zig`, which looks at the final byte alone); decided at the final byte.
    pub(super) fn colon_ok(&self, final_byte: u8) -> bool {
        !self.saw_colon || final_byte == b'm'
    }

    /// The finished sequence as an event payload.
    ///
    /// A trailing empty parameter of the Kitty keyboard forms of `u` is dropped, as libghostty does: `=5;u` reads like `=5u`.
    pub(super) fn csi(&self, final_byte: u8) -> Csi<'_> {
        let params = self.params_slice();
        let params = match params.split_last() {
            Some((_, rest)) if drops_empty_tail(self.leader, final_byte) && self.tail_empty => rest,
            _ => params,
        };
        Csi {
            leader: self.leader,
            params,
            colons: SepSet(self.colons),
            intermediates: self.inter_slice(),
            final_byte,
        }
    }

    /// Whether the collector is in its freshly reset state.
    #[cfg(any(test, feature = "harness"))]
    pub(super) fn is_idle(&self) -> bool {
        self.params_len == 0
            && self.inter_len == 0
            && self.leader.is_none()
            && self.colons == 0
            && !self.saw_colon
            && !self.tail_empty
            && self.final_byte == 0
            && !self.refused
    }

    /// Whether two collectors describe the same sequence in progress (stale slots ignored).
    pub(super) fn live_eq(&self, other: &Self) -> bool {
        self.params_slice() == other.params_slice()
            && self.inter_slice() == other.inter_slice()
            && self.leader == other.leader
            && self.colons == other.colons
            && self.saw_colon == other.saw_colon
            && self.final_byte == other.final_byte
            && self.refused == other.refused
    }

    /// Test helper: a collector whose first parameter already holds `value`.
    #[cfg(test)]
    pub(super) fn set_first_param(&mut self, value: u16) {
        self.params[0] = value;
        self.params_len = 1;
    }
}

/// Whether a trailing empty parameter is dropped: only the Kitty keyboard set, push and pop forms
/// `CSI = … u`, `CSI > … u` and `CSI < … u`.
pub(super) fn drops_empty_tail(leader: Option<Leader>, final_byte: u8) -> bool {
    matches!(leader, Some(Leader::Eq | Leader::Gt | Leader::Lt)) && final_byte == b'u'
}
