//! State construction, invariants, colours and the title ring. Key mutations: an invariant arm
//! deleted (each `violation_*` test names its arm); default palette cube level off by one;
//! ring `pop` returning an overwritten slot.

use crate::engine::modes::Mode;
use crate::engine::state::{
    default_palette, DefaultColours, RingState, Term, TermConfig, TitleStack, Violation,
    MAX_TITLE_STACK,
};
use crate::parser::Rgb;
use crate::storage::{ScreenKey, ScreenSet, Size, TableBudgets};

fn fresh() -> (Term, ScreenSet) {
    let size = Size { rows: 5, cols: 10 };
    let cfg = TermConfig::new(size);
    let screens = ScreenSet::new(size, TableBudgets::default(), 1).expect("screens");
    (Term::new(&cfg), screens)
}

#[test]
fn a_new_term_satisfies_every_invariant() {
    let (t, s) = fresh();
    assert_eq!(t.invariants(&s), Ok(()));
    assert!(t.modes.get(Mode::Wraparound) && t.modes.get(Mode::CursorVisible));
    assert_eq!(
        (t.region.top, t.region.bottom, t.region.left, t.region.right),
        (0, 4, 0, 9)
    );
}

#[test]
fn violation_cursor_outside_is_caught_on_both_screens() {
    let (mut t, s) = fresh();
    t.primary.cursor.col = 10;
    assert_eq!(
        t.invariants(&s),
        Err(Violation::CursorOutside(ScreenKey::Primary))
    );
    t.primary.cursor.col = 0;
    t.alternate.cursor.row = 5;
    assert_eq!(
        t.invariants(&s),
        Err(Violation::CursorOutside(ScreenKey::Alternate))
    );
}

#[test]
fn violation_pending_wrap_off_the_limit_is_caught() {
    let (mut t, s) = fresh();
    t.primary.cursor.pending_wrap = true;
    assert_eq!(
        t.invariants(&s),
        Err(Violation::PendingWrapOffLimit(ScreenKey::Primary))
    );
    t.primary.cursor.col = 9;
    assert_eq!(t.invariants(&s), Ok(()));
}

#[test]
fn violation_region_and_margins_without_mode_69_are_caught() {
    let (mut t, s) = fresh();
    t.region.bottom = 5;
    assert_eq!(t.invariants(&s), Err(Violation::RegionOutside));
    t.region.bottom = 4;
    t.region.left = 2;
    assert_eq!(t.invariants(&s), Err(Violation::MarginsWithoutMode69));
    t.modes.set(Mode::LeftRightMargins, true);
    assert_eq!(t.invariants(&s), Ok(()));
    t.region.top = 3;
    t.region.bottom = 2;
    assert_eq!(t.invariants(&s), Err(Violation::RegionOutside));
}

#[test]
fn violation_size_active_key_and_tabs_are_caught() {
    let (mut t, s) = fresh();
    t.size = Size { rows: 5, cols: 11 };
    assert_eq!(t.invariants(&s), Err(Violation::SizeMismatch));
    t.size = Size { rows: 5, cols: 10 };
    t.active = ScreenKey::Alternate;
    assert_eq!(t.invariants(&s), Err(Violation::ActiveKey));
    t.active = ScreenKey::Primary;
    t.tabs.resize(80);
    assert_eq!(t.invariants(&s), Err(Violation::TabsSize));
}

#[test]
fn the_default_palette_is_the_xterm_cube_and_grey_ramp() {
    let ansi = DefaultColours::default().ansi;
    let p = default_palette(&ansi);
    assert_eq!(p[16], Rgb { r: 0, g: 0, b: 0 });
    assert_eq!(p[17], Rgb { r: 0, g: 0, b: 95 }, "mutation: level 1 is 95");
    assert_eq!(p[21], Rgb { r: 0, g: 0, b: 255 });
    assert_eq!(p[196], Rgb { r: 255, g: 0, b: 0 });
    assert_eq!(
        p[231],
        Rgb {
            r: 255,
            g: 255,
            b: 255
        }
    );
    assert_eq!(p[232], Rgb { r: 8, g: 8, b: 8 });
    assert_eq!(
        p[255],
        Rgb {
            r: 238,
            g: 238,
            b: 238
        }
    );
    assert_eq!(p[3], ansi[3]);
}

#[test]
fn colours_reset_restores_defaults_and_bumps_the_generation_only_when_something_changed() {
    let (mut t, _s) = fresh();
    let g0 = t.colours.colours_gen;
    t.colours.reset_all();
    assert_eq!(
        t.colours.colours_gen, g0,
        "nothing was set: mutation: unconditional bump"
    );
    t.colours.set_palette(7, Rgb { r: 1, g: 2, b: 3 });
    t.colours.set_foreground(Some(Rgb { r: 9, g: 9, b: 9 }));
    assert!(t.colours.colours_gen > g0);
    assert_eq!(t.colours.palette_set, [1 << 7, 0, 0, 0], "bit 7 of word 0");
    assert!(t.colours.fg_set && !t.colours.bg_set);
    let g1 = t.colours.colours_gen;
    t.colours.reset_all();
    assert!(t.colours.colours_gen > g1);
    assert_eq!(
        t.colours.palette_entry(7),
        DefaultColours::default().ansi[7]
    );
    assert_eq!(t.colours.fg, DefaultColours::default().foreground);
    assert_eq!(t.colours.palette_set, [0; 4]);
    assert!(!t.colours.fg_set);
}

#[test]
fn palette_bits_land_in_the_right_word_for_every_index() {
    let (mut t, _s) = fresh();
    t.colours.set_palette(64, Rgb { r: 1, g: 1, b: 1 });
    t.colours.set_palette(255, Rgb { r: 2, g: 2, b: 2 });
    assert_eq!(
        t.colours.palette_set,
        [0, 1, 0, 1 << 63],
        "mutation: index / 64 or index % 64 wrong"
    );
}

#[test]
fn new_defaults_in_a_reset_count_as_a_change() {
    let (mut t, _s) = fresh();
    let g0 = t.colours.colours_gen;
    let other = DefaultColours {
        foreground: Rgb { r: 1, g: 2, b: 3 },
        ..DefaultColours::default()
    };
    t.colours.reset_to(other);
    assert_eq!(t.colours.fg, other.foreground);
    assert!(
        t.colours.colours_gen > g0,
        "the renderer must see a new theme"
    );
}

#[test]
fn violation_title_pwd_and_stack_limits_are_caught() {
    let (mut t, s) = fresh();
    t.title = "x".repeat(1025);
    assert_eq!(t.invariants(&s), Err(Violation::TitleTooLong));
    t.title.clear();
    t.pwd = vec![b'a'; 4097];
    assert_eq!(t.invariants(&s), Err(Violation::PwdTooLong));
    t.pwd.clear();
    assert_eq!(t.invariants(&s), Ok(()));
}

#[test]
fn the_ring_overwrites_the_oldest_and_pops_the_newest() {
    let mut r = RingState::default();
    let slots: Vec<u8> = (0..6).map(|_| r.push(4)).collect();
    assert_eq!(slots, vec![0, 1, 2, 3, 0, 1]);
    assert_eq!(r.len(), 4);
    assert_eq!(r.pop(4), Some(1), "mutation: returns the stale slot");
    assert_eq!(r.pop(4), Some(0));
    assert_eq!(r.pop(4), Some(3));
    assert_eq!(r.pop(4), Some(2));
    assert_eq!(r.pop(4), None);
}

#[test]
fn the_title_stack_floods_without_growing() {
    let mut s = TitleStack::new(MAX_TITLE_STACK);
    for i in 0..100_000 {
        s.push(&format!("t{i}"));
    }
    assert_eq!(s.depth(), 10, "depth ten: mutation: depth 4 or unbounded");
    assert_eq!(s.pop().as_deref(), Some("t99999"));
    for _ in 0..9 {
        assert!(s.pop().is_some());
    }
    assert_eq!(s.pop(), None, "pop on empty is a no-op");
    s.push("x");
    s.clear();
    assert_eq!(s.depth(), 0);
}

#[test]
fn arithmetic_allows_are_a_committed_list() {
    // Only the files of this layer: later layers add files with their own reviewed islands and
    // keep their own list, so this test must not see them.
    const OWNED: [&str; 9] = [
        "coord", "modes", "state", "tabs", "charset", "cursor", "region", "clear", "reset",
    ];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/engine");
    let mut found = Vec::new();
    for name in OWNED {
        let text =
            std::fs::read_to_string(dir.join(format!("{name}.rs"))).expect("owned engine file");
        let n = text
            .matches("allow(clippy::arithmetic_side_effects)")
            .count();
        if n > 0 {
            found.push((name, n));
        }
    }
    assert_eq!(
        found,
        vec![("state", 1)],
        "add a reviewed island here on purpose only"
    );
}
