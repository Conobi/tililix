//! The write-time rule for the `SIMPLE` row flag (spec 2.1 invariant 6, 2.6).

use super::types::CellAttrs;
use crate::storage::style::StyleId;

/// The `text_style` a `SIMPLE` row has after `put_ascii` of `style` at `col`, or `None` if the
/// flag does not survive the write. Only `put_ascii` with default attributes can keep it: a blank
/// row (`extent == 0`) adopts `style`; otherwise the style must equal `text_style`; and the write
/// must leave no gap, unless the text style is the default (default-style blanks freeze as spaces).
pub(super) fn keeps_simple(
    was_simple: bool,
    extent: u16,
    text_style: StyleId,
    col: u16,
    style: StyleId,
    attrs: CellAttrs,
) -> Option<StyleId> {
    if !was_simple || !attrs.is_default() {
        return None;
    }
    let adopted = if extent == 0 { style } else { text_style };
    if style != adopted {
        return None;
    }
    (col <= extent || adopted == StyleId::DEFAULT).then_some(adopted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::Semantic;

    const D: StyleId = StyleId::DEFAULT;
    fn s(n: u16) -> StyleId {
        StyleId::from_raw(n)
    }
    const NONE: CellAttrs = CellAttrs::NONE;

    #[test]
    fn the_rule_table() {
        // (was_simple, extent, text_style, col, style, attrs) -> kept text style
        assert_eq!(
            keeps_simple(true, 0, D, 0, D, NONE),
            Some(D),
            "blank row, default"
        );
        assert_eq!(
            keeps_simple(true, 0, D, 0, s(3), NONE),
            Some(s(3)),
            "blank row adopts"
        );
        assert_eq!(
            keeps_simple(true, 0, D, 4, s(3), NONE),
            None,
            "adopting across a gap"
        );
        assert_eq!(
            keeps_simple(true, 0, D, 4, D, NONE),
            Some(D),
            "default gap on a blank row"
        );
        assert_eq!(
            keeps_simple(true, 5, s(3), 5, s(3), NONE),
            Some(s(3)),
            "append"
        );
        assert_eq!(
            keeps_simple(true, 5, s(3), 2, s(3), NONE),
            Some(s(3)),
            "overwrite inside"
        );
        assert_eq!(
            keeps_simple(true, 5, s(3), 6, s(3), NONE),
            None,
            "gap with a text style"
        );
        assert_eq!(
            keeps_simple(true, 5, D, 9, D, NONE),
            Some(D),
            "gap with the default style"
        );
        assert_eq!(
            keeps_simple(true, 5, s(3), 5, s(4), NONE),
            None,
            "other style"
        );
        assert_eq!(
            keeps_simple(true, 5, s(3), 5, D, NONE),
            None,
            "default over styled"
        );
        assert_eq!(
            keeps_simple(false, 0, D, 0, D, NONE),
            None,
            "never set by a write"
        );
        let prot = CellAttrs {
            protected: true,
            semantic: Semantic::None,
        };
        let mark = CellAttrs {
            protected: false,
            semantic: Semantic::Input,
        };
        assert_eq!(keeps_simple(true, 0, D, 0, D, prot), None);
        assert_eq!(keeps_simple(true, 0, D, 0, D, mark), None);
    }
}
