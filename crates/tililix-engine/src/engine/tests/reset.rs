//! Resets. Key mutations: RIS leaving the alternate screen active; DECSTR moving the cursor;
//! DECSTR clearing the alternate screen's saved cursor; DECALN honouring protection; a new `Term`
//! field not named in a reset list (compile error by exhaustive destructuring).

use crate::engine::cursor;
use crate::engine::modes::Mode;
use crate::engine::reset::{decaln, decstr, ris};
use crate::engine::state::{ProtectedMode, Term, TermConfig};
use crate::parser::{CharsetId, CharsetOp, CursorShape, GSlot, Rgb, StatusDisplay};
use crate::storage::{CellAttrs, Color, ScreenKey, ScreenSet, Size, StyleId, TableBudgets};

fn setup() -> (Term, ScreenSet, TermConfig) {
    let size = Size { rows: 5, cols: 10 };
    let cfg = TermConfig::new(size);
    (
        Term::new(&cfg),
        ScreenSet::new(size, TableBudgets::default(), 1).expect("screens"),
        cfg,
    )
}

fn dirty(t: &mut Term) {
    t.active = ScreenKey::Alternate;
    cursor::set(t, 3, 3);
    t.modes.set(Mode::Insert, true);
    t.modes.set(Mode::BracketedPaste, true);
    t.region.top = 1;
    t.region.bottom = 3;
    t.tabs.clear_all();
    t.title.push_str("title");
    t.title_stack.push("t");
    t.pwd.extend_from_slice(b"/tmp");
    t.status_display = StatusDisplay::StatusLine;
    t.modify_other_keys_2 = true;
    t.previous_char = Some('x');
    t.progress_shown = true;
    t.colours.set_palette(1, Rgb { r: 9, g: 9, b: 9 });
    t.cursor_style.shape = CursorShape::Bar;
    t.cursor_style.is_default = false;
    t.primary.saved = None;
    cursor::save(t);
}

#[test]
fn ris_equals_a_fresh_engine_except_the_budgeted_fields() {
    let (mut t, _s, cfg) = setup();
    dirty(&mut t);
    let report = ris(&mut t, &cfg);
    assert!(report.title_cleared);
    assert!(report.progress_removed);
    let fresh = Term::new(&cfg);
    let mut a = format!("{t:?}");
    let mut b = format!("{fresh:?}");
    // The only budgeted difference: the colour generation moves when a colour was set.
    assert!(
        t.colours.colours_gen > fresh.colours.colours_gen,
        "RIS reports the colour change to the renderer"
    );
    a = a.replace(
        &format!("colours_gen: {}", t.colours.colours_gen),
        "colours_gen: G",
    );
    b = b.replace(
        &format!("colours_gen: {}", fresh.colours.colours_gen),
        "colours_gen: G",
    );
    assert_eq!(a, b, "mutation: a field survives RIS");
    assert_eq!(t.active, ScreenKey::Primary);
}

#[test]
fn ris_reports_a_sync_mode_that_was_on() {
    let (mut t, _s, cfg) = setup();
    t.modes.set(Mode::SyncOutput, true);
    assert!(ris(&mut t, &cfg).sync_changed);
    assert!(!ris(&mut t, &cfg).sync_changed);
}

#[test]
fn decstr_resets_exactly_its_list_and_leaves_the_rest() {
    let (mut t, _s, _cfg) = setup();
    dirty(&mut t);
    t.active = ScreenKey::Primary;
    cursor::set(&mut t, 2, 4);
    t.modes.set(Mode::Origin, true);
    t.modes.set(Mode::Wraparound, false);
    t.modes.set(Mode::CursorVisible, false);
    t.modes.set(Mode::CursorKeys, true);
    t.region.top = 1;
    t.screen_state_mut().pen.protected = true;
    t.screen_state_mut().protected_mode = ProtectedMode::Dec;
    t.colours.set_palette(2, Rgb { r: 7, g: 7, b: 7 });
    t.colours.set_foreground(Some(Rgb { r: 8, g: 8, b: 8 }));
    t.screen_state_mut().charsets.apply(CharsetOp::Designate {
        slot: GSlot::G0,
        set: CharsetId::British,
    });
    cursor::save(&mut t);
    decstr(&mut t);
    assert!(t.modes.get(Mode::Wraparound) && t.modes.get(Mode::CursorVisible));
    assert!(
        !t.modes.get(Mode::Origin) && !t.modes.get(Mode::Insert) && !t.modes.get(Mode::CursorKeys)
    );
    assert_eq!(
        (t.region.top, t.region.bottom, t.region.left, t.region.right),
        (0, 4, 0, 9)
    );
    assert!(
        !t.screen_state().pen.protected && t.screen_state().protected_mode == ProtectedMode::Off
    );
    assert_eq!(
        t.colours.palette_set, [0; 4],
        "the palette returns to the theme"
    );
    assert_eq!(
        t.colours.fg,
        Rgb { r: 8, g: 8, b: 8 },
        "mutation: DECSTR resets the dynamic colours too (only the palette is reset)"
    );
    assert!(t.screen_state().saved.is_none());
    assert_eq!(t.status_display, StatusDisplay::Main);
    assert!(!t.modify_other_keys_2);
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (2, 4),
        "mutation: cursor moved"
    );
    assert!(t.modes.get(Mode::BracketedPaste), "not in the list");
    assert_eq!(t.title, "title");
    assert!(!t.tabs.get(8), "tab stops are not in the DECSTR list");
    assert_eq!(
        t.screen_state_mut().charsets.resolve_for_print(),
        CharsetId::Ascii
    );
}

#[test]
fn decstr_on_primary_leaves_the_alternate_saved_cursor() {
    let (mut t, _s, _cfg) = setup();
    t.active = ScreenKey::Alternate;
    cursor::save(&mut t);
    t.active = ScreenKey::Primary;
    cursor::save(&mut t);
    decstr(&mut t);
    assert!(t.primary.saved.is_none());
    assert!(t.alternate.saved.is_some(), "mutation: both cleared");
}

#[test]
fn decstr_keeps_the_hyperlink_and_drops_a_stale_pending_wrap() {
    let (mut t, _s, _cfg) = setup();
    cursor::set(&mut t, 1, 9);
    t.screen_state_mut().cursor.pending_wrap = true;
    t.screen_state_mut()
        .pen
        .style
        .set(|s| s.fg = Color::Palette(2));
    decstr(&mut t);
    assert!(
        t.screen_state().cursor.pending_wrap,
        "still on the limit: kept"
    );
    assert_eq!(t.screen_state().pen.style.style().fg, Color::Default);
}

#[test]
fn decaln_fills_every_cell_with_e_in_the_pen_style_homes_and_ignores_protection() {
    let (mut t, mut s, _cfg) = setup();
    s.get_mut(ScreenKey::Primary).grid_mut().put_ascii(
        2,
        0,
        b"xyz",
        StyleId::DEFAULT,
        CellAttrs {
            protected: true,
            ..CellAttrs::default()
        },
    );
    t.screen_state_mut().pen.style.set(|st| {
        st.fg = Color::Palette(5);
        st.attrs = Default::default();
        st.bg = Color::Palette(1);
    });
    t.region.top = 1;
    t.modes.set(Mode::Origin, true);
    cursor::set(&mut t, 3, 3);
    decaln(&mut t, &mut s);
    let (r, c) = (t.screen_state().cursor.row, t.screen_state().cursor.col);
    assert_eq!((r, c), (0, 0));
    assert_eq!((t.region.top, t.region.bottom), (0, 4));
    assert!(!t.modes.get(Mode::Origin));
    let grid = s.get(ScreenKey::Primary).grid();
    let first = grid.cell(0, 0);
    for row in 0..5 {
        for col in 0..10 {
            assert_eq!(
                grid.cell(row, col),
                first,
                "({row},{col}) mutation: protection or a gap"
            );
        }
    }
    assert_ne!(first.style(), StyleId::DEFAULT, "uses the pen style");
    assert_eq!(t.invariants(&s), Ok(()));
}

#[test]
fn decstr_clears_a_stale_pending_wrap_on_the_inactive_screen_too() {
    let (mut t, _s, _cfg) = setup();
    t.modes.set(Mode::LeftRightMargins, true);
    t.region.right = 5;
    t.primary.cursor.col = 5;
    t.primary.cursor.pending_wrap = true;
    t.active = ScreenKey::Alternate;
    decstr(&mut t);
    assert!(
        !t.primary.cursor.pending_wrap,
        "mutation: only the active screen is revalidated"
    );
}

#[test]
fn decaln_fills_rows_wider_than_a_chunk_and_homes_the_cursor() {
    let mut rig = crate::engine::rig::Rig::new(3, 300);
    rig.feed(b"\x1b[31mabc\x1b[2;3H\x1b#8");
    let full = "E".repeat(300);
    assert_eq!(rig.rows_text(), [full.clone(), full.clone(), full]);
    assert_eq!(rig.cursor(), (0, 0, false));
    assert_eq!(rig.invariants(), Ok(()));
}
