//! String kinds: one budget slot each, and the hand table that maps numbers and headers to kinds.
//!
//! The three functions below are the only coupling to the decoder. The registry plan replaces their bodies
//! with a `const fn` generated from its rows and keeps the signatures.

use super::event::StreamKind;

/// Number of budget slots.
pub const STR_KINDS: usize = 14;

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
    /// Progress reports.
    OscProgress,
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
        StrKind::OscProgress,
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
            StrKind::OscProgress => "osc.progress",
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
pub(crate) enum Handling {
    /// Buffered once, delivered whole at the terminator.
    Small(StrKind),
    /// Delivered as borrowed slices, never buffered.
    Stream(StrKind),
    /// Consumed without buffering or events.
    Skip,
}

/// Kind of an OSC from its canonical number.
pub(crate) const fn osc_kind(number: u16) -> Handling {
    match number {
        0..=2 => Handling::Small(StrKind::OscTitle),
        7 => Handling::Small(StrKind::OscPwd),
        4 | 5 | 104 | 105 => Handling::Small(StrKind::OscPalette),
        10..=19 | 110..=119 => Handling::Small(StrKind::OscDynamicColour),
        8 => Handling::Small(StrKind::OscHyperlink),
        9 | 777 => Handling::Small(StrKind::OscNotify),
        133 => Handling::Small(StrKind::OscPrompt),
        52 => Handling::Stream(StrKind::Osc52),
        5522 => Handling::Stream(StrKind::Osc5522),
        1337 => Handling::Stream(StrKind::Osc1337),
        _ => Handling::Skip,
    }
}

/// Kind of a DCS from its header intermediates and final byte.
pub(crate) const fn dcs_kind(intermediates: &[u8], final_byte: u8) -> Handling {
    match (intermediates, final_byte) {
        ([b'$'], b'q') => Handling::Small(StrKind::DcsDecrqss),
        ([b'+'], b'q') => Handling::Small(StrKind::DcsXtgettcap),
        _ => Handling::Skip,
    }
}

/// Kind of an APC from its first payload byte.
pub(crate) const fn apc_kind(first: u8) -> Handling {
    if first == b'G' {
        Handling::Stream(StrKind::ApcKitty)
    } else {
        Handling::Skip
    }
}
