//! String kinds: one budget slot each, and the framing of every string the parser sees.
//!
//! The three functions below delegate to the `const fn`s the registry generates from its rows, so the
//! framer and the decoder read one table.

use super::event::StreamKind;
use super::registry::{apc_handling, dcs_handling, osc_handling};

/// Number of budget slots.
pub const STR_KINDS: usize = 13;

/// Every string the parser buffers or streams; the index addresses `ParserStats::strings_over_budget`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrKind {
    /// OSC 0, 1, 2.
    OscTitle,
    /// OSC 7.
    OscPwd,
    /// OSC 4, 5, 104, 105.
    OscPalette,
    /// OSC 10-19, 110-119.
    OscDynamicColour,
    /// OSC 8.
    OscHyperlink,
    /// OSC 9, 777.
    OscNotify,
    /// OSC 133.
    OscPrompt,
    /// `DCS $ q`.
    DcsDecrqss,
    /// `DCS + q`.
    DcsXtgettcap,
    /// OSC 52.
    Osc52,
    /// OSC 5522.
    Osc5522,
    /// OSC 1337.
    Osc1337,
    /// APC `G`.
    ApcKitty,
}

impl StrKind {
    /// All kinds in index order.
    pub const ALL: [StrKind; STR_KINDS] = [
        StrKind::OscTitle,
        StrKind::OscPwd,
        StrKind::OscPalette,
        StrKind::OscDynamicColour,
        StrKind::OscHyperlink,
        StrKind::OscNotify,
        StrKind::OscPrompt,
        StrKind::DcsDecrqss,
        StrKind::DcsXtgettcap,
        StrKind::Osc52,
        StrKind::Osc5522,
        StrKind::Osc1337,
        StrKind::ApcKitty,
    ];

    /// Position in `ALL`.
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Whether the kind is delivered as `Begin`, `Data`, `End`.
    pub const fn is_stream(self) -> bool {
        matches!(
            self,
            StrKind::Osc52 | StrKind::Osc5522 | StrKind::Osc1337 | StrKind::ApcKitty
        )
    }

    /// The stream kind the consumers see.
    pub const fn stream(self) -> Option<StreamKind> {
        match self {
            StrKind::Osc52 => Some(StreamKind::Osc52),
            StrKind::Osc5522 => Some(StreamKind::Osc5522),
            StrKind::Osc1337 => Some(StreamKind::Osc1337),
            StrKind::ApcKitty => Some(StreamKind::ApcKitty),
            _ => None,
        }
    }

    /// Stable name for error values and test messages.
    pub const fn name(self) -> &'static str {
        match self {
            StrKind::OscTitle => "osc.title",
            StrKind::OscPwd => "osc.pwd",
            StrKind::OscPalette => "osc.palette",
            StrKind::OscDynamicColour => "osc.dynamic_colour",
            StrKind::OscHyperlink => "osc.hyperlink",
            StrKind::OscNotify => "osc.notify",
            StrKind::OscPrompt => "osc.prompt",
            StrKind::DcsDecrqss => "dcs.decrqss",
            StrKind::DcsXtgettcap => "dcs.xtgettcap",
            StrKind::Osc52 => "stream.osc52",
            StrKind::Osc5522 => "stream.osc5522",
            StrKind::Osc1337 => "stream.osc1337",
            StrKind::ApcKitty => "stream.apc_kitty",
        }
    }
}

/// How the framer treats a string once its kind is decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handling {
    /// Buffered once, delivered whole at the terminator.
    Small(StrKind),
    /// Delivered as borrowed slices, never buffered.
    Stream(StrKind),
    /// Consumed without buffering or events.
    Skip,
}

/// Kind of an OSC from its canonical number.
pub(crate) const fn osc_kind(number: u16) -> Handling {
    osc_handling(number)
}

/// Kind of a DCS from its header intermediates and final byte.
pub(crate) const fn dcs_kind(intermediates: &[u8], final_byte: u8) -> Handling {
    dcs_handling(intermediates, final_byte)
}

/// Kind of an APC from its first payload byte.
pub(crate) const fn apc_kind(first: u8) -> Handling {
    apc_handling(first)
}
