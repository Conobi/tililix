//! Mode table, set and defaults. Key mutations: one table row with the wrong default; a number
//! shared by an ANSI and a DEC row looked up on the wrong side; `ModeSet` bit collision.

use crate::engine::cursor;
use crate::engine::modes::{
    apply_op, decrqm, FollowUp, Mode, ModeDefaults, ModeError, ModeHost, ModeSet, Modes, NoHost,
};
use crate::engine::state::{CursorDefault, Term, TermConfig};
use crate::parser::{CursorShape, CursorStyleOp, ModeOp, ModeState, ModeVerb};
use crate::storage::Size;

const FIXTURE: &str = include_str!("../../../tests/data/ghostty-modes.tsv");
const ZIG: &str = "../tililix-vt/ghostty/src/terminal/modes.zig";

fn row(m: Mode) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{:?}",
        m.ansi(),
        m.number(),
        m.default_on(),
        m.configurable(),
        m
    )
}

#[test]
fn table_equals_the_committed_fixture() {
    let have: Vec<String> = Mode::ALL.iter().map(|m| row(*m)).collect();
    let want: Vec<&str> = FIXTURE.lines().collect();
    assert_eq!(have.len(), 43);
    assert_eq!(have, want, "mutation: a changed default or number");
}

/// Parses `entries` of the Ghostty mode table: (ansi, number, default, configurable) in order.
fn parse_zig(src: &str) -> Vec<(bool, u16, bool, bool)> {
    let start = src.find("const entries: ").expect("entries table");
    let mut out = Vec::new();
    for line in src[start..].lines() {
        let t = line.trim();
        if t == "};" {
            break;
        }
        if !t.starts_with(".{ .name") {
            continue;
        }
        let value = t.split(".value = ").nth(1).expect("value");
        let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
        out.push((
            t.contains(".ansi = true"),
            digits.parse().expect("number"),
            t.contains(".default = true"),
            !t.contains(".default_configurable = false"),
        ));
    }
    out
}

#[test]
fn table_equals_libghostty_modes_zig() {
    let src = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(ZIG))
        .unwrap_or_else(|e| {
            panic!(
                "{e}: the libghostty source is missing; run `git submodule update --init --recursive`"
            )
        });
    let zig = parse_zig(&src);
    let have: Vec<_> = Mode::ALL
        .iter()
        .map(|m| (m.ansi(), m.number(), m.default_on(), m.configurable()))
        .collect();
    assert_eq!(have, zig);
}

#[test]
fn from_number_round_trips_and_keeps_the_ansi_and_dec_spaces_apart() {
    for m in Mode::ALL {
        assert_eq!(Mode::from_number(m.ansi(), m.number()), Some(*m));
    }
    assert_eq!(Mode::from_number(true, 12), Some(Mode::SendReceive));
    assert_eq!(Mode::from_number(false, 12), Some(Mode::CursorBlinking));
    assert_eq!(Mode::from_number(true, 7), None);
    assert_eq!(Mode::from_number(false, 9999), None);
    assert_eq!(Mode::from_number(false, 0), None);
}

#[test]
fn every_mode_has_its_own_bit_and_the_defaults_match_the_table() {
    let mut seen = 0u64;
    for m in Mode::ALL {
        let bit = ModeSet::EMPTY.with(*m, true).bits();
        assert_eq!(bit.count_ones(), 1, "{m:?}");
        assert_eq!(seen & bit, 0, "{m:?} collides");
        seen |= bit;
    }
    for m in Mode::ALL {
        assert_eq!(ModeSet::DEFAULT.get(*m), m.default_on(), "{m:?}");
    }
    const { assert!(Mode::COUNT <= 64) };
}

#[test]
fn defaults_accept_configurable_modes_and_refuse_the_rest() {
    let d = ModeDefaults::new()
        .with(Mode::GraphemeCluster, true)
        .expect("configurable");
    assert!(d.set().get(Mode::GraphemeCluster));
    assert_eq!(
        ModeDefaults::new().with(Mode::Origin, true),
        Err(ModeError::NotConfigurable(Mode::Origin))
    );
}

#[test]
fn save_and_restore_use_a_validity_mask() {
    let mut m = Modes::new(ModeDefaults::new());
    assert_eq!(m.restore(Mode::Wraparound), None, "never saved: no-op");
    m.save(Mode::Wraparound);
    m.set(Mode::Wraparound, false);
    assert_eq!(m.restore(Mode::Wraparound), Some(true));
    assert_eq!(
        m.restore(Mode::Wraparound),
        Some(true),
        "single slot stays valid"
    );
}

#[test]
fn reset_to_defaults_uses_the_configured_defaults() {
    let d = ModeDefaults::new()
        .with(Mode::GraphemeCluster, true)
        .expect("ok");
    let mut m = Modes::new(d);
    m.set(Mode::Wraparound, false);
    m.set(Mode::Insert, true);
    m.reset_to_defaults();
    assert!(m.get(Mode::Wraparound) && !m.get(Mode::Insert) && m.get(Mode::GraphemeCluster));
}

fn term() -> Term {
    Term::new(&TermConfig::new(Size { rows: 10, cols: 20 }))
}

#[derive(Default)]
struct Rec(Vec<FollowUp>);
impl ModeHost for Rec {
    fn follow_up(&mut self, _term: &mut Term, up: FollowUp) {
        self.0.push(up);
    }
}

fn op(verb: ModeVerb, ansi: bool, modes: &[u16]) -> ModeOp<'_> {
    ModeOp {
        op: verb,
        ansi,
        modes,
    }
}

#[test]
fn a_list_applies_in_order_and_skips_unknown_numbers() {
    let mut t = term();
    apply_op(
        &mut t,
        op(ModeVerb::Set, false, &[2004, 9999, 1004]),
        &mut NoHost,
    );
    assert!(t.modes.get(Mode::BracketedPaste) && t.modes.get(Mode::FocusEvents));
    apply_op(&mut t, op(ModeVerb::Reset, false, &[7]), &mut NoHost);
    assert!(!t.modes.get(Mode::Wraparound));
    apply_op(&mut t, op(ModeVerb::Set, true, &[4]), &mut NoHost);
    assert!(
        t.modes.get(Mode::Insert),
        "ANSI 4 is IRM, DEC 4 is slow scroll"
    );
    assert!(!t.modes.get(Mode::SlowScroll));
}

#[test]
fn repeated_set_reruns_origin_home_but_marks_sync_once() {
    let mut t = term();
    apply_op(&mut t, op(ModeVerb::Set, false, &[6]), &mut NoHost);
    cursor::set(&mut t, 4, 4);
    apply_op(&mut t, op(ModeVerb::Set, false, &[6]), &mut NoHost);
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (0, 0),
        "mutation: skipped on no change"
    );
    let mut host = Rec::default();
    apply_op(&mut t, op(ModeVerb::Set, false, &[2026, 2026]), &mut host);
    assert_eq!(host.0, vec![FollowUp::SyncChanged(true)]);
}

#[test]
fn origin_mode_homes_into_the_region_both_ways() {
    let mut t = term();
    t.region.top = 3;
    t.region.bottom = 8;
    apply_op(&mut t, op(ModeVerb::Set, false, &[6]), &mut NoHost);
    assert_eq!(t.screen_state().cursor.row, 3);
    apply_op(&mut t, op(ModeVerb::Reset, false, &[6]), &mut NoHost);
    assert_eq!(t.screen_state().cursor.row, 0);
}

#[test]
fn mode_69_reset_resets_the_margins_and_revalidates() {
    let mut t = term();
    apply_op(&mut t, op(ModeVerb::Set, false, &[69]), &mut NoHost);
    t.region.left = 4;
    t.region.right = 9;
    apply_op(&mut t, op(ModeVerb::Reset, false, &[69]), &mut NoHost);
    assert_eq!((t.region.left, t.region.right), (0, 19));
}

#[test]
fn mode_1048_saves_and_restores_the_cursor() {
    let mut t = term();
    cursor::set(&mut t, 5, 6);
    apply_op(&mut t, op(ModeVerb::Set, false, &[1048]), &mut NoHost);
    cursor::set(&mut t, 0, 0);
    apply_op(&mut t, op(ModeVerb::Reset, false, &[1048]), &mut NoHost);
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (5, 6)
    );
}

#[test]
fn setting_mode_1048_again_saves_the_cursor_again() {
    let mut t = term();
    cursor::set(&mut t, 5, 6);
    apply_op(&mut t, op(ModeVerb::Set, false, &[1048]), &mut NoHost);
    cursor::set(&mut t, 2, 3);
    apply_op(&mut t, op(ModeVerb::Set, false, &[1048]), &mut NoHost);
    cursor::set(&mut t, 0, 0);
    apply_op(&mut t, op(ModeVerb::Reset, false, &[1048]), &mut NoHost);
    assert_eq!(
        (t.screen_state().cursor.row, t.screen_state().cursor.col),
        (2, 3),
        "mutation: a repeated set does not save"
    );
}

#[test]
fn screen_and_size_modes_are_reported_to_the_host() {
    let mut t = term();
    let mut host = Rec::default();
    apply_op(
        &mut t,
        op(ModeVerb::Set, false, &[1049, 3, 2048]),
        &mut host,
    );
    assert_eq!(
        host.0,
        vec![
            FollowUp::AltScreen {
                mode: Mode::AltScreenSaveCursor,
                on: true
            },
            FollowUp::Column132(true),
            FollowUp::SizeReports(true),
        ]
    );
}

#[test]
fn xtsave_xtrestore_round_trip_and_a_never_saved_restore_is_a_noop() {
    let mut t = term();
    apply_op(&mut t, op(ModeVerb::Restore, false, &[2004]), &mut NoHost);
    assert!(!t.modes.get(Mode::BracketedPaste));
    apply_op(&mut t, op(ModeVerb::Set, false, &[2004]), &mut NoHost);
    apply_op(&mut t, op(ModeVerb::Save, false, &[2004]), &mut NoHost);
    apply_op(&mut t, op(ModeVerb::Reset, false, &[2004]), &mut NoHost);
    apply_op(&mut t, op(ModeVerb::Restore, false, &[2004]), &mut NoHost);
    assert!(t.modes.get(Mode::BracketedPaste));
}

#[test]
fn mode_12_is_ignored_while_the_host_fixed_the_blink() {
    let mut cfg = TermConfig::new(Size { rows: 5, cols: 5 });
    cfg.cursor = CursorDefault {
        shape: CursorShape::Bar,
        blink: Some(false),
    };
    let mut t = Term::new(&cfg);
    assert!(!t.modes.get(Mode::CursorBlinking));
    apply_op(&mut t, op(ModeVerb::Set, false, &[12]), &mut NoHost);
    assert!(
        !t.modes.get(Mode::CursorBlinking),
        "mutation: guard missing"
    );
    let mut free = term();
    apply_op(&mut free, op(ModeVerb::Reset, false, &[12]), &mut NoHost);
    assert!(!free.modes.get(Mode::CursorBlinking));
}

#[test]
fn decscusr_sets_shape_and_blink_and_zero_returns_to_the_host_default() {
    let mut t = term();
    cursor::apply_cursor_style(
        &mut t,
        CursorStyleOp::Set {
            shape: CursorShape::Underline,
            blink: false,
        },
    );
    assert_eq!(t.cursor_style.shape, CursorShape::Underline);
    assert!(!t.cursor_style.is_default && !t.modes.get(Mode::CursorBlinking));
    cursor::apply_cursor_style(&mut t, CursorStyleOp::Default);
    assert_eq!(t.cursor_style.shape, CursorShape::Block);
    assert!(
        t.cursor_style.is_default && t.modes.get(Mode::CursorBlinking),
        "no host blink: blinks"
    );
}

#[test]
fn the_cursor_view_reports_position_shape_visibility_blink_and_colour() {
    use crate::engine::state::CursorView;
    use crate::parser::Rgb;
    let mut t = term();
    cursor::set(&mut t, 3, 19);
    t.screen_state_mut().cursor.pending_wrap = true;
    assert_eq!(
        cursor::view(&t),
        CursorView {
            row: 3,
            col: 19,
            pending_wrap: true,
            shape: CursorShape::Block,
            visible: true,
            blinking: true,
            colour: None,
        },
        "defaults: a visible blinking block (no host blink fixed)"
    );
    apply_op(&mut t, op(ModeVerb::Reset, false, &[25]), &mut NoHost);
    let hidden = cursor::view(&t);
    assert!(
        !hidden.visible && hidden.blinking,
        "mutation: visible read from the blink mode"
    );
    apply_op(&mut t, op(ModeVerb::Set, false, &[25]), &mut NoHost);
    cursor::apply_cursor_style(
        &mut t,
        CursorStyleOp::Set {
            shape: CursorShape::Bar,
            blink: false,
        },
    );
    apply_op(&mut t, op(ModeVerb::Reset, false, &[25]), &mut NoHost);
    t.colours.set_cursor(Some(Rgb { r: 1, g: 2, b: 3 }));
    let v = cursor::view(&t);
    assert_eq!(
        (v.shape, v.blinking, v.visible),
        (CursorShape::Bar, false, false),
        "mutation: shape, blink or visible read from the wrong source"
    );
    assert_eq!(v.colour, Some(Rgb { r: 1, g: 2, b: 3 }));
    t.alternate.cursor.row = 7;
    assert_eq!(
        cursor::view(&t).row,
        3,
        "the view follows the active screen only"
    );
    t.active = crate::storage::ScreenKey::Alternate;
    assert_eq!(cursor::view(&t).row, 7);
}

#[test]
fn decrqm_reports_set_reset_unknown_and_derives_column_132_from_the_size() {
    let mut t = term();
    assert_eq!(decrqm(&t, false, 7), ModeState::Set);
    assert_eq!(decrqm(&t, false, 4), ModeState::Reset);
    assert_eq!(decrqm(&t, false, 9999), ModeState::NotRecognised);
    assert_eq!(decrqm(&t, true, 8), ModeState::NotRecognised);
    assert_eq!(decrqm(&t, false, 3), ModeState::Reset);
    assert_eq!(decrqm(&t, false, 117), ModeState::PermReset);
    assert_eq!(decrqm(&t, true, 117), ModeState::NotRecognised);
    for n in [1u16, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
        assert_eq!(decrqm(&t, true, n), ModeState::PermReset, "ANSI {n}");
    }
    t.size = Size {
        rows: 10,
        cols: 132,
    };
    assert_eq!(decrqm(&t, false, 3), ModeState::Set);
}
