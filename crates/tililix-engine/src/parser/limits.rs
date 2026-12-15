//! Shape constants and the per-kind string budgets.

use super::kinds::StrKind;

/// Most parameters a CSI or DCS header keeps; the next one refuses the sequence.
pub const MAX_PARAMS: usize = 32;
/// Most intermediates an ESC, CSI or DCS header keeps; the next one refuses the sequence.
pub const MAX_INTERMEDIATES: usize = 2;
/// Capacity of the one string buffer, allocated once. Small under Kani so the symbolic buffer stays tractable.
#[cfg(not(kani))]
pub const STRING_BUFFER_MAX: usize = 9 * 1024;
/// Capacity of the one string buffer, allocated once. Small under Kani so the symbolic buffer stays tractable.
#[cfg(kani)]
pub const STRING_BUFFER_MAX: usize = 16;
/// Parser memory: the string buffer plus the state.
pub const PARSER_MAX_BYTES: usize = 10 * 1024;

const BUDGET_CEILING: u32 = 1 << 30;

/// Payload budgets of the small OSC kinds, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OscBudgets {
    /// OSC 0, 1, 2.
    pub title: u32,
    /// OSC 7.
    pub pwd: u32,
    /// OSC 4, 5, 104, 105.
    pub palette: u32,
    /// OSC 10-19, 110-119.
    pub dynamic_colour: u32,
    /// OSC 8.
    pub hyperlink: u32,
    /// OSC 9, 777.
    pub notify: u32,
    /// Progress reports.
    pub progress: u32,
    /// OSC 133.
    pub prompt: u32,
}

/// Payload budgets of the small DCS kinds, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DcsBudgets {
    /// `DCS $ q`.
    pub decrqss: u32,
    /// `DCS + q`.
    pub xtgettcap: u32,
}

/// Payload budgets of the streamed kinds, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamBudgets {
    /// OSC 52.
    pub osc52: u32,
    /// OSC 5522.
    pub osc5522: u32,
    /// OSC 1337.
    pub osc1337: u32,
    /// APC `G`.
    pub apc_kitty: u32,
}

/// Plain budget data; `validated` is the only way to feed it to a parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Small OSC kinds.
    pub osc: OscBudgets,
    /// Small DCS kinds.
    pub dcs: DcsBudgets,
    /// Streamed kinds.
    pub stream: StreamBudgets,
}

impl Limits {
    /// The defaults of the spec's budget table.
    pub const DEFAULT: Limits = Limits {
        osc: OscBudgets {
            title: 2048,
            pwd: 4096,
            palette: 6144,
            dynamic_colour: 2048,
            hyperlink: 8704,
            notify: 4096,
            progress: 64,
            prompt: 1024,
        },
        dcs: DcsBudgets {
            decrqss: 256,
            xtgettcap: 4096,
        },
        stream: StreamBudgets {
            osc52: 8_388_608,
            osc5522: 8_388_608,
            osc1337: 8_388_608,
            apc_kitty: 68_157_440,
        },
    };

    /// The budget of one kind.
    pub(crate) const fn budget(&self, kind: StrKind) -> u32 {
        match kind {
            StrKind::OscTitle => self.osc.title,
            StrKind::OscPwd => self.osc.pwd,
            StrKind::OscPalette => self.osc.palette,
            StrKind::OscDynamicColour => self.osc.dynamic_colour,
            StrKind::OscHyperlink => self.osc.hyperlink,
            StrKind::OscNotify => self.osc.notify,
            StrKind::OscProgress => self.osc.progress,
            StrKind::OscPrompt => self.osc.prompt,
            StrKind::DcsDecrqss => self.dcs.decrqss,
            StrKind::DcsXtgettcap => self.dcs.xtgettcap,
            StrKind::Osc52 => self.stream.osc52,
            StrKind::Osc5522 => self.stream.osc5522,
            StrKind::Osc1337 => self.stream.osc1337,
            StrKind::ApcKitty => self.stream.apc_kitty,
        }
    }

    /// A copy with one budget replaced (tests and proofs).
    #[cfg(any(test, kani))]
    pub(crate) fn with_budget(mut self, kind: StrKind, value: u32) -> Limits {
        let slot = match kind {
            StrKind::OscTitle => &mut self.osc.title,
            StrKind::OscPwd => &mut self.osc.pwd,
            StrKind::OscPalette => &mut self.osc.palette,
            StrKind::OscDynamicColour => &mut self.osc.dynamic_colour,
            StrKind::OscHyperlink => &mut self.osc.hyperlink,
            StrKind::OscNotify => &mut self.osc.notify,
            StrKind::OscProgress => &mut self.osc.progress,
            StrKind::OscPrompt => &mut self.osc.prompt,
            StrKind::DcsDecrqss => &mut self.dcs.decrqss,
            StrKind::DcsXtgettcap => &mut self.dcs.xtgettcap,
            StrKind::Osc52 => &mut self.stream.osc52,
            StrKind::Osc5522 => &mut self.stream.osc5522,
            StrKind::Osc1337 => &mut self.stream.osc1337,
            StrKind::ApcKitty => &mut self.stream.apc_kitty,
        };
        *slot = value;
        self
    }

    /// Rejects a zero budget, a small budget above the buffer and any budget above 1 GiB.
    pub fn validated(self) -> Result<ValidatedLimits, LimitsError> {
        for kind in StrKind::ALL {
            let value = self.budget(kind);
            if value == 0 {
                return Err(LimitsError::ZeroBudget(kind.name()));
            }
            if value > BUDGET_CEILING {
                return Err(LimitsError::Absurd(kind.name()));
            }
            let fits = usize::try_from(value).is_ok_and(|v| v <= STRING_BUFFER_MAX);
            if !kind.is_stream() && !fits {
                return Err(LimitsError::SmallAboveBuffer(kind.name()));
            }
        }
        Ok(ValidatedLimits(self))
    }
}

/// Limits that passed `Limits::validated`: the private field is what makes the parser's memory bound hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedLimits(Limits);

impl ValidatedLimits {
    /// The spec's defaults (checked by a test to validate).
    pub const DEFAULT: ValidatedLimits = ValidatedLimits(Limits::DEFAULT);

    /// The validated data.
    pub const fn get(&self) -> &Limits {
        &self.0
    }

    /// Every budget two bytes, so every boundary is reachable in a few bytes.
    #[cfg(any(test, kani))]
    pub(crate) fn tiny() -> ValidatedLimits {
        let mut limits = Limits::DEFAULT;
        for kind in StrKind::ALL {
            limits = limits.with_budget(kind, 2);
        }
        limits.validated().expect("two bytes is a valid budget")
    }
}

/// Why `Limits::validated` refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitsError {
    /// A supported kind with budget 0.
    ZeroBudget(&'static str),
    /// A buffered kind above `STRING_BUFFER_MAX`.
    SmallAboveBuffer(&'static str),
    /// A budget above 1 GiB.
    Absurd(&'static str),
}
