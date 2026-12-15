//! ED 22 cases shared by the engine unit test and the libghostty check. Expected values come from
//! reading libghostty's `scrollClear`; `conformance/tests/behaviour_clear_into_history.rs` runs the
//! same table against libghostty, and the oracle is the truth if the two ever disagree.

/// One case: 5 rows x 10 columns; text rows, cursor before, rows pushed, cursor after.
///
/// Axes. Varied: where the content sits (top, interior gaps, full screen, none), whether a
/// text-less styled row counts as content, and where the cursor is relative to the pushed rows
/// (below, on, none pushed). Fixed, each with its reason: primary screen with history on (the
/// alternate screen discards by construction, nothing to compare); full-screen margins (libghostty's
/// `scrollClear` works on the whole active area and ignores them; a DECSTBM case belongs to the facade
/// differential); no pending wrap and no wide cells (ED 22 clears the flag in every case, and wide
/// cells are a storage rule); 5 x 10 (small enough to read; the row scan has no width dependence).
pub struct ClearCase {
    pub name: &'static str,
    /// `(row, text)`; every other row is blank.
    pub lines: &'static [(u16, &'static str)],
    /// A styled blank (background colour, no text) at this row.
    pub styled_blank_row: Option<u16>,
    pub cursor: (u16, u16),
    /// Logical lines pushed into history, in order.
    pub history: &'static [&'static str],
    pub cursor_after: (u16, u16),
}

pub const ROWS: u16 = 5;
pub const COLS: u16 = 10;

pub const CASES: &[ClearCase] = &[
    ClearCase {
        name: "content-above-cursor-follows",
        lines: &[(0, "a"), (1, "b"), (2, "c")],
        styled_blank_row: None,
        cursor: (4, 3),
        history: &["a", "b", "c"],
        cursor_after: (1, 3),
    },
    ClearCase {
        name: "cursor-on-content-goes-home",
        lines: &[(0, "a"), (1, "b"), (2, "c")],
        styled_blank_row: None,
        cursor: (1, 0),
        history: &["a", "b", "c"],
        cursor_after: (0, 0),
    },
    ClearCase {
        name: "blank-screen-pushes-nothing",
        lines: &[],
        styled_blank_row: None,
        cursor: (2, 4),
        history: &[],
        cursor_after: (2, 4),
    },
    ClearCase {
        name: "interior-blank-rows-are-pushed",
        lines: &[(0, "a"), (3, "d")],
        styled_blank_row: None,
        cursor: (4, 0),
        history: &["a", "", "", "d"],
        cursor_after: (0, 0),
    },
    ClearCase {
        name: "full-screen-pushes-every-row",
        lines: &[(0, "a"), (1, "b"), (2, "c"), (3, "d"), (4, "e")],
        styled_blank_row: None,
        cursor: (4, 2),
        history: &["a", "b", "c", "d", "e"],
        cursor_after: (0, 0),
    },
    ClearCase {
        name: "styled-blank-row-counts-as-content",
        lines: &[(0, "a")],
        styled_blank_row: Some(2),
        cursor: (4, 1),
        history: &["a", "", ""],
        cursor_after: (1, 1),
    },
];
