//! The per-row flag word.

const WRAP: u16 = 0x0001;
const WRAP_CONTINUATION: u16 = 0x0002;
const GRAPHEME: u16 = 0x0004;
const STYLED: u16 = 0x0008;
const PROMPT_MASK: u16 = 0x0030;
const PROMPT_SHIFT: u32 = 4;
const KITTY_PLACEHOLDER: u16 = 0x0040;
const NO_REFLOW: u16 = 0x0080;
const SIMPLE: u16 = 0x0100;
const LEGACY_WIDTH: u16 = 0x0200;
const HAS_SPACER_HEAD: u16 = 0x0400;
const HAS_WIDE: u16 = 0x0800;
const PLAIN_TEXT: u16 = 0x1000;
const ENGINE_OWNED: u16 = GRAPHEME | STYLED | SIMPLE | HAS_SPACER_HEAD | HAS_WIDE | PLAIN_TEXT;
const KNOWN: u16 = WRAP
    | WRAP_CONTINUATION
    | GRAPHEME
    | STYLED
    | PROMPT_MASK
    | KITTY_PLACEHOLDER
    | NO_REFLOW
    | SIMPLE
    | LEGACY_WIDTH
    | HAS_SPACER_HEAD
    | HAS_WIDE
    | PLAIN_TEXT;

/// The OSC 133 mark of a row.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RowPrompt {
    /// Not a prompt row.
    None,
    /// First row of a prompt.
    Prompt,
    /// A later row of a multi-line prompt.
    Continuation,
}

macro_rules! row_bits {
    ($($vis:vis $get:ident, $with:ident, $bit:expr, $what:literal;)*) => {$(
        #[doc = concat!("Whether the ", $what, " flag is set.")]
        pub const fn $get(self) -> bool {
            self.0 & $bit != 0
        }

        #[doc = concat!("The flags with the ", $what, " flag set or cleared.")]
        #[must_use]
        $vis const fn $with(self, on: bool) -> RowFlags {
            RowFlags(if on { self.0 | $bit } else { self.0 & !$bit })
        }
    )*};
}

/// The per-row flag word. `GRAPHEME`, `STYLED`, `HAS_SPACER_HEAD`, `HAS_WIDE`, `SIMPLE` and
/// `PLAIN_TEXT` belong to the engine: the host cannot set or clear them. The first four are
/// supersets (never clear on a row that qualifies); the last two are certain (never set on a row
/// that does not qualify).
///
/// `PLAIN_TEXT` rule: no cluster; every non-blank cell has style `text_style` (which may carry a hyperlink:
/// the encoder looks that link up once per row) and default attributes. A blank cell inside the extent counts
/// as plain only when `text_style` is the default style, so a writer that blanks a cell in a styled row, or
/// writes a spacer head into one, clears the bit.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct RowFlags(u16);

impl RowFlags {
    /// No flag set.
    pub const EMPTY: RowFlags = RowFlags(0);

    row_bits! {
        pub wrap, with_wrap, WRAP, "soft-wrap (the row continues on the next one)";
        pub wrap_continuation, with_wrap_continuation, WRAP_CONTINUATION, "wrap-continuation (the row continues the one above)";
        pub kitty_placeholder, with_kitty_placeholder, KITTY_PLACEHOLDER, "Kitty placeholder";
        pub no_reflow, with_no_reflow, NO_REFLOW, "no-reflow";
        pub legacy_width, with_legacy_width, LEGACY_WIDTH, "legacy-width";
        pub(crate) grapheme, with_grapheme, GRAPHEME, "cluster hint (some cell may hold a cluster)";
        pub(crate) styled, with_styled, STYLED, "styled hint (some cell may have a non-default style)";
        pub(crate) simple, with_simple, SIMPLE, "simple-row";
        pub(crate) has_spacer_head, with_has_spacer_head, HAS_SPACER_HEAD, "spacer-head hint (a spacer head may be on the row)";
        pub(crate) has_wide, with_has_wide, HAS_WIDE, "wide hint (a wide or tail cell may be on the row)";
        pub(crate) plain_text, with_plain_text, PLAIN_TEXT, "plain-text (no cluster; every non-blank cell in `text_style` with default attributes)";
    }

    /// The raw bits.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// The flags for raw bits, or `None` if a reserved bit is set.
    pub const fn from_bits(bits: u16) -> Option<RowFlags> {
        if bits & !KNOWN != 0 {
            None
        } else {
            Some(RowFlags(bits))
        }
    }

    /// The OSC 133 mark; the reserved fourth value reads as `None`.
    pub fn semantic_prompt(self) -> RowPrompt {
        match (self.0 & PROMPT_MASK).wrapping_shr(PROMPT_SHIFT) {
            1 => RowPrompt::Prompt,
            2 => RowPrompt::Continuation,
            _ => RowPrompt::None,
        }
    }

    /// The flags with the OSC 133 mark replaced.
    #[must_use]
    pub fn with_semantic_prompt(self, prompt: RowPrompt) -> RowFlags {
        let value = match prompt {
            RowPrompt::None => 0_u16,
            RowPrompt::Prompt => 1,
            RowPrompt::Continuation => 2,
        };
        RowFlags((self.0 & !PROMPT_MASK) | value.wrapping_shl(PROMPT_SHIFT))
    }

    /// What a reader may see: every engine-owned hint cleared, every host bit as stored.
    #[must_use]
    pub const fn host_view(self) -> RowFlags {
        RowFlags(self.0 & !ENGINE_OWNED)
    }

    /// `self`'s engine-owned bits with the host-settable bits of `other`.
    #[must_use]
    pub(crate) const fn with_settable_from(self, other: RowFlags) -> RowFlags {
        RowFlags((self.0 & ENGINE_OWNED) | (other.0 & KNOWN & !ENGINE_OWNED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_host_settable_flag_round_trips_alone() {
        type Case = (fn(RowFlags) -> bool, fn(RowFlags, bool) -> RowFlags);
        let cases: [Case; 5] = [
            (RowFlags::wrap, RowFlags::with_wrap),
            (
                RowFlags::wrap_continuation,
                RowFlags::with_wrap_continuation,
            ),
            (
                RowFlags::kitty_placeholder,
                RowFlags::with_kitty_placeholder,
            ),
            (RowFlags::no_reflow, RowFlags::with_no_reflow),
            (RowFlags::legacy_width, RowFlags::with_legacy_width),
        ];
        for (n, (get, with)) in cases.iter().enumerate() {
            let on = with(RowFlags::EMPTY, true);
            assert!(get(on), "flag {n} set");
            for (m, (other, _)) in cases.iter().enumerate() {
                assert_eq!(other(on), n == m, "flag {n} leaks into {m}");
            }
            assert_eq!(with(on, false), RowFlags::EMPTY, "flag {n} clears");
        }
    }

    #[test]
    fn the_prompt_mark_has_three_values_and_a_reserved_fourth_reads_as_none() {
        for prompt in [RowPrompt::None, RowPrompt::Prompt, RowPrompt::Continuation] {
            assert_eq!(
                RowFlags::EMPTY
                    .with_semantic_prompt(prompt)
                    .semantic_prompt(),
                prompt
            );
        }
        assert_eq!(
            RowFlags::from_bits(0x0030).map(RowFlags::semantic_prompt),
            Some(RowPrompt::None)
        );
        let marked = RowFlags::EMPTY
            .with_wrap(true)
            .with_semantic_prompt(RowPrompt::Continuation);
        assert!(marked.wrap());
        assert_eq!(marked.with_semantic_prompt(RowPrompt::None).bits(), 0x0001);
    }

    #[test]
    fn reserved_bits_are_rejected() {
        for bit in 13..16 {
            assert_eq!(RowFlags::from_bits(1 << bit), None, "bit {bit}");
        }
        assert!(RowFlags::from_bits(0x1FFF).is_some());
    }

    #[test]
    fn host_view_clears_every_engine_owned_bit_and_keeps_every_host_bit() {
        // Key mutation: a new engine bit is left out of ENGINE_OWNED (and so out of the mask).
        assert_eq!(ENGINE_OWNED, 0x1D0C, "the six hints");
        let all = RowFlags::from_bits(KNOWN).expect("every known bit is valid");
        let view = all.host_view();
        assert_eq!(view.bits() & ENGINE_OWNED, 0);
        assert_eq!(view.bits(), KNOWN & !ENGINE_OWNED);
        let host = WRAP
            | WRAP_CONTINUATION
            | (1 << PROMPT_SHIFT)
            | KITTY_PLACEHOLDER
            | NO_REFLOW
            | LEGACY_WIDTH;
        let marked = RowFlags::from_bits(host).expect("host bits are valid");
        assert_eq!(marked.host_view(), marked, "host bits pass through");
    }

    #[test]
    fn the_row_hints_are_engine_owned_and_known() {
        // Key mutation: a new bit is left out of ENGINE_OWNED.
        let hints = RowFlags::EMPTY
            .with_has_spacer_head(true)
            .with_has_wide(true)
            .with_plain_text(true);
        assert_eq!(hints.bits(), 0x1C00);
        assert!(RowFlags::from_bits(0x1C00).is_some());
        assert_eq!(
            RowFlags::EMPTY.with_settable_from(hints),
            RowFlags::EMPTY,
            "a host cannot set them"
        );
        assert_eq!(
            hints.with_settable_from(RowFlags::EMPTY),
            hints,
            "a host cannot clear them"
        );
    }

    #[test]
    fn the_host_cannot_change_the_engine_owned_bits() {
        let engine = RowFlags::EMPTY
            .with_simple(true)
            .with_styled(true)
            .with_grapheme(true);
        let host = RowFlags::EMPTY.with_wrap(true).with_no_reflow(true);
        let merged = engine.with_settable_from(host);
        assert!(
            merged.simple() && merged.styled() && merged.grapheme(),
            "engine bits kept"
        );
        assert!(merged.wrap() && merged.no_reflow(), "host bits taken");
        let hostile = RowFlags::EMPTY
            .with_simple(true)
            .with_styled(true)
            .with_grapheme(true);
        let cleared = RowFlags::EMPTY.with_settable_from(hostile);
        assert_eq!(
            cleared,
            RowFlags::EMPTY,
            "a host cannot set SIMPLE, STYLED or GRAPHEME"
        );
    }
}
