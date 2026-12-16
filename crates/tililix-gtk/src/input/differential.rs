//! The engine path against the libghostty path it replaces, on the same GDK events and the same
//! libghostty terminals. Every difference must be a reviewed one, and every reviewed one must fire.

use std::collections::BTreeSet;
use std::fmt::Debug;

use gtk4::gdk;
use proptest::prelude::*;
use tililix_vt::{ffi, Terminal};

use super::reference::{self, ReferenceInput};
use super::reviewed::{self, Delivered, KeyInputs, Reviewed, Verdict};
use super::*;

fn terminal_with(sequence: &[u8]) -> Terminal {
    let mut terminal = Terminal::without_scrollback(24, 80).expect("terminal");
    terminal.feed(sequence);
    terminal
}

/// Terminals covering every branch of the key encoders: the boolean modes, modifyOtherKeys
/// states and every non-empty Kitty flag set.
fn key_terminals() -> Vec<(String, Terminal)> {
    let mut sequences: Vec<(String, Vec<u8>)> = [
        ("default", ""),
        ("decckm", "\x1b[?1h"),
        ("keypad-application", "\x1b[?66h"),
        ("keypad-application-numlock-off", "\x1b[?66h\x1b[?1035l"),
        ("backarrow-bs", "\x1b[?67h"),
        ("alt-prefix-off", "\x1b[?1036l"),
        ("modify-other-keys-2", "\x1b[>4;2m"),
        ("modify-other-keys-1", "\x1b[>4;1m"),
        ("modify-other-keys-2-then-off", "\x1b[>4;2m\x1b[>4;0m"),
        (
            "everything-legacy",
            "\x1b[?1h\x1b[?66h\x1b[?1035l\x1b[?67h\x1b[>4;2m",
        ),
        ("kitty-31-decckm-alt-off", "\x1b[?1h\x1b[?1036l\x1b[>31u"),
    ]
    .iter()
    .map(|(name, sequence)| ((*name).to_owned(), sequence.as_bytes().to_vec()))
    .collect();
    for flags in 1..32u8 {
        sequences.push((
            format!("kitty-{flags}"),
            format!("\x1b[>{flags}u").into_bytes(),
        ));
    }
    sequences
        .into_iter()
        .map(|(name, sequence)| (name, terminal_with(&sequence)))
        .collect()
}

/// Every keyval the old mapping gives a key or an unshifted character, plus samples it leaves
/// unmapped (accented, dead, void, a far Unicode keyval).
fn mapped_keyvals() -> Vec<gdk::Key> {
    let mut keyvals: Vec<gdk::Key> = (0u32..0x1_0000)
        .map(super::keymap::raw_key)
        .filter(|&k| {
            reference::gdk_keyval_to_ghostty(k) != ffi::GHOSTTY_KEY_UNIDENTIFIED
                || reference::unshifted_codepoint(k) != 0
        })
        .collect();
    keyvals.extend([
        gdk::Key::eacute,
        gdk::Key::dead_acute,
        gdk::Key::VoidSymbol,
        super::keymap::raw_key(0x100_65e5),
    ]);
    keyvals
}

fn all_mods() -> Vec<gdk::ModifierType> {
    let flags = [
        gdk::ModifierType::SHIFT_MASK,
        gdk::ModifierType::CONTROL_MASK,
        gdk::ModifierType::ALT_MASK,
        gdk::ModifierType::SUPER_MASK,
        gdk::ModifierType::LOCK_MASK,
    ];
    (0..32u32)
        .map(|bits| {
            flags
                .iter()
                .enumerate()
                .filter(|(i, _)| bits >> i & 1 == 1)
                .fold(gdk::ModifierType::empty(), |all, (_, flag)| all | *flag)
        })
        .collect()
}

/// The running totals of one differential test.
#[derive(Default)]
struct Tally {
    fired: BTreeSet<Reviewed>,
    failures: Vec<String>,
    compared: u64,
}

impl Tally {
    fn judge(
        &mut self,
        label: impl FnOnce() -> String,
        inputs: &KeyInputs,
        old: &Delivered,
        new: &Delivered,
    ) {
        self.compared += 1;
        match reviewed::judge(inputs, old, new) {
            Verdict::Same => {}
            Verdict::Reviewed(difference) => {
                self.fired.insert(difference);
            }
            Verdict::Mismatch => {
                if self.failures.len() < 20 {
                    self.failures
                        .push(format!("{}: engine {new:?}, libghostty {old:?}", label()));
                }
            }
        }
    }

    fn same<T: PartialEq + Debug>(&mut self, label: impl FnOnce() -> String, new: &T, old: &T) {
        self.compared += 1;
        if new != old && self.failures.len() < 20 {
            self.failures
                .push(format!("{}: engine {new:?}, libghostty {old:?}", label()));
        }
    }

    fn assert_clean(&self) {
        assert!(self.compared > 0, "nothing was compared");
        assert!(
            self.failures.is_empty(),
            "{} events, first failures:\n{:#?}",
            self.compared,
            self.failures
        );
    }
}

/// One key event for both paths.
struct KeyCase<'a> {
    keyval: gdk::Key,
    keycode: u32,
    state: gdk::ModifierType,
    commit: &'a str,
    composing: bool,
}

/// Events the grid can build but no keyboard can send, where the new path legitimately differs:
/// - a modifier key (named by its keyval or by a side keycode such as 62) with text or a commit:
///   a modifier key has none, and where the encoder sends nothing or no text for it the old path
///   typed or framed the keyval's text (the engine never gives a modifier key a text);
/// - Ctrl held with a commit over the encoder's limit: the old path ignored the text for a
///   control byte, the new one types the long text (an input method sends no commit with Ctrl).
fn reachable_from_a_keyboard(
    keyval: gdk::Key,
    keycode: u32,
    state: gdk::ModifierType,
    commit: &str,
) -> bool {
    use tililix_engine::input::Key;
    let key = super::keymap::key_from_gdk(keyval, keycode);
    let modifier_key = matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::MetaLeft
            | Key::MetaRight
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
    );
    if modifier_key && (super::keymap::keyval_text(keyval).is_some() || !commit.is_empty()) {
        return false;
    }
    let long = commit.len() > tililix_engine::input::MAX_KEY_TEXT;
    !(long && state.contains(gdk::ModifierType::CONTROL_MASK))
}

/// Press, repeat and release of one case on both paths, judged.
fn check_key(
    new: &mut GhosttyInput,
    old: &mut ReferenceInput,
    t: &Terminal,
    config: &str,
    case: &KeyCase<'_>,
    tally: &mut Tally,
) {
    let KeyCase {
        keyval,
        keycode,
        state,
        commit,
        composing,
    } = *case;
    if !reachable_from_a_keyboard(keyval, keycode, state, commit) {
        return;
    }
    let inputs = KeyInputs::new(keyval, keycode, state, commit, composing, false, t);
    for round in ["press", "repeat"] {
        let outcome = new.encode_key_press(keyval, keycode, state, commit, composing, t);
        let reference = old.encode_key_press(keyval, keycode, state, commit, composing, t);
        tally.judge(
            || {
                format!(
                    "{config} {round} {:?}/{keycode} {state:?} {commit:?} composing={composing}",
                    keyval.name()
                )
            },
            &inputs,
            &reviewed::delivered_old(reference, commit),
            &reviewed::delivered_new(&outcome, commit),
        );
    }
    let released = new.encode_key_release(keyval, keycode, state, composing, t);
    let reference = old.encode_key_release(keyval, keycode, state, composing, t);
    tally.same(
        || format!("{config} release {:?}/{keycode} {state:?}", keyval.name()),
        &released,
        &reference,
    );
}

#[test]
fn every_key_on_the_grid_matches_the_reference() {
    let _guard = super::keymap::unicode_name_guard();
    let keyvals = mapped_keyvals();
    let mods = all_mods();
    let mut tally = Tally::default();
    for (config, t) in key_terminals() {
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        for &keyval in &keyvals {
            for &state in &mods {
                let case = KeyCase {
                    keyval,
                    keycode: 0,
                    state,
                    commit: "",
                    composing: false,
                };
                check_key(&mut new, &mut old, &t, &config, &case, &mut tally);
            }
        }
    }
    tally.assert_clean();
}

#[test]
fn numpad_and_side_keycodes_match_the_reference() {
    let keyvals = [
        gdk::Key::KP_1,
        gdk::Key::KP_Enter,
        gdk::Key::Shift_R,
        gdk::Key::Control_L,
        gdk::Key::Alt_R,
        gdk::Key::Super_L,
        gdk::Key::Home,
        gdk::Key::a,
        gdk::Key::Return,
    ];
    let keycodes = [38, 62, 63, 79, 83, 87, 88, 104, 105, 106, 108, 125, 134];
    let none = gdk::ModifierType::empty();
    let states = [
        none,
        gdk::ModifierType::SHIFT_MASK,
        gdk::ModifierType::CONTROL_MASK,
        gdk::ModifierType::ALT_MASK | gdk::ModifierType::LOCK_MASK,
    ];
    let mut tally = Tally::default();
    for (config, t) in key_terminals() {
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        for &keyval in &keyvals {
            for &keycode in &keycodes {
                for &state in &states {
                    let case = KeyCase {
                        keyval,
                        keycode,
                        state,
                        commit: "",
                        composing: false,
                    };
                    check_key(&mut new, &mut old, &t, &config, &case, &mut tally);
                }
            }
        }
    }
    tally.assert_clean();
}

/// Commits of every kind on a spread of keys, every modifier set and every terminal. Also the
/// run that must see every reviewed key difference fire.
#[test]
fn commits_match_or_are_reviewed() {
    let commits = [
        "",
        "é",
        "ab",
        "語語語",
        "e\u{301}",
        "a\x1bb",
        "\x7f",
        "\u{85}x",
        "a\nb",
        "a\r",
        "a\tb",
        "a\n\x1b[201~",
        "\x1b",
    ];
    let long_ascii = "x".repeat(200);
    let long_cjk = "語".repeat(60);
    let keyvals = [
        gdk::Key::a,
        gdk::Key::e,
        gdk::Key::space,
        gdk::Key::Up,
        gdk::Key::Return,
        gdk::Key::BackSpace,
        gdk::Key::F5,
        gdk::Key::eacute,
        gdk::Key::dead_acute,
    ];
    let mods = all_mods();
    let mut tally = Tally::default();
    for (config, t) in key_terminals() {
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        for &keyval in &keyvals {
            for &state in &mods {
                for commit in commits
                    .iter()
                    .copied()
                    .chain([long_ascii.as_str(), long_cjk.as_str()])
                {
                    for composing in [false, true] {
                        let case = KeyCase {
                            keyval,
                            keycode: 40,
                            state,
                            commit,
                            composing,
                        };
                        check_key(&mut new, &mut old, &t, &config, &case, &mut tally);
                    }
                }
            }
        }
    }
    tally.assert_clean();
    let stale: Vec<_> = reviewed::ALL
        .iter()
        .filter(|r| !tally.fired.contains(r))
        .collect();
    assert!(
        stale.is_empty(),
        "reviewed differences that never fired (stale entries): {stale:?}"
    );
}

/// The whole cross product; minutes in release.
#[test]
#[ignore = "full cross product; run once with cargo test --release -- --ignored"]
fn the_full_key_cross_product_matches_the_reference() {
    let _guard = super::keymap::unicode_name_guard();
    let keyvals = mapped_keyvals();
    let mods = all_mods();
    let keycodes = [0, 38, 62, 87, 104, 105, 108, 125, 134];
    let commits = ["", "é", "ab", "a\nb"];
    let mut tally = Tally::default();
    for (config, t) in key_terminals() {
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        for &keyval in &keyvals {
            for &keycode in &keycodes {
                for &state in &mods {
                    for commit in commits {
                        let case = KeyCase {
                            keyval,
                            keycode,
                            state,
                            commit,
                            composing: false,
                        };
                        check_key(&mut new, &mut old, &t, &config, &case, &mut tally);
                    }
                }
            }
        }
    }
    tally.assert_clean();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn random_key_sequences_match_the_reference(
        config in 0usize..43,
        steps in proptest::collection::vec(
            (0usize..400, 0u32..32, prop::sample::select(vec!["", "", "", "é", "ab", "語", "x\u{301}"]), any::<bool>(), 0u32..14),
            1..12,
        ),
    ) {
        let _guard = super::keymap::unicode_name_guard();
        let keyvals = mapped_keyvals_cached();
        let mods = all_mods();
        let mut terminals = key_terminals();
        let (name, t) = terminals.swap_remove(config % terminals.len());
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        let mut tally = Tally::default();
        let keycodes = [0, 38, 62, 87, 104, 105, 108, 125, 134, 22, 23, 24, 25, 26];
        for (index, bits, commit, composing, code) in steps {
            let case = KeyCase {
                keyval: keyvals[index % keyvals.len()],
                keycode: keycodes[usize::try_from(code).unwrap_or(0) % keycodes.len()],
                state: mods[usize::try_from(bits).unwrap_or(0) % mods.len()],
                commit,
                composing,
            };
            check_key(&mut new, &mut old, &t, &name, &case, &mut tally);
        }
        prop_assert!(tally.failures.is_empty(), "{:#?}", tally.failures);
    }
}

fn mapped_keyvals_cached() -> &'static [gdk::Key] {
    static CACHE: std::sync::OnceLock<Vec<gdk::Key>> = std::sync::OnceLock::new();
    CACHE.get_or_init(mapped_keyvals)
}

// ---------------------------------------------------------------------------------------------
// Mouse, wheel, alternate scroll
// ---------------------------------------------------------------------------------------------

/// Tracking modes crossed with formats, plus the orders libghostty's single-value rule makes
/// different from the mode bits.
fn mouse_terminals() -> Vec<(String, Terminal)> {
    let tracking = [
        ("none", ""),
        ("x10", "\x1b[?9h"),
        ("normal", "\x1b[?1000h"),
        ("button", "\x1b[?1002h"),
        ("any", "\x1b[?1003h"),
    ];
    let format = [
        ("x10", ""),
        ("utf8", "\x1b[?1005h"),
        ("sgr", "\x1b[?1006h"),
        ("urxvt", "\x1b[?1015h"),
        ("pixels", "\x1b[?1016h"),
    ];
    let mut out = Vec::new();
    for (t_name, t_seq) in tracking {
        for (f_name, f_seq) in format {
            out.push((
                format!("{t_name}+{f_name}"),
                terminal_with(format!("{t_seq}{f_seq}").as_bytes()),
            ));
        }
    }
    for (name, sequence) in [
        (
            "normal-any-then-any-off",
            "\x1b[?1000h\x1b[?1003h\x1b[?1003l",
        ),
        ("any-then-normal", "\x1b[?1003h\x1b[?1000h"),
        ("sgr-then-urxvt", "\x1b[?1000h\x1b[?1006h\x1b[?1015h"),
        ("sgr-then-off", "\x1b[?1000h\x1b[?1006h\x1b[?1006l"),
        (
            "button-then-normal-off",
            "\x1b[?1002h\x1b[?1000h\x1b[?1000l",
        ),
    ] {
        out.push((name.to_owned(), terminal_with(sequence.as_bytes())));
    }
    out
}

/// Screen and cell sizes in device px: a normal pane and a very wide one (500 columns, past
/// the X10 limit of 223).
const GEOMETRIES: [((u32, u32), (u32, u32)); 2] = [((640, 384), (8, 16)), ((4000, 384), (8, 16))];

const POSITIONS: [(f64, f64); 12] = [
    (0.0, 0.0),
    (7.9, 15.9),
    (8.0, 16.0),
    (12.0, 20.0),
    (639.9, 383.9),
    (640.0, 384.0),
    (640.5, 100.0),
    (-1.0, 5.0),
    (5.0, -0.5),
    (700.0, 400.0),
    (3999.0, 10.0),
    (1.0e6, 1.0e6),
];

#[test]
fn every_mouse_event_on_the_grid_matches_the_reference() {
    let heavy = gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::CONTROL_MASK;
    let mut tally = Tally::default();
    for (name, t) in mouse_terminals() {
        for (screen, cell) in GEOMETRIES {
            let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
            for position in POSITIONS {
                for button in 1..=9u32 {
                    for mods in [gdk::ModifierType::empty(), heavy] {
                        for action in [MouseAction::Press, MouseAction::Release] {
                            let n = new.encode_mouse_button(
                                button, action, position, mods, &t, screen, cell,
                            );
                            let o = old.encode_mouse_button(
                                button, action, position, mods, &t, screen, cell,
                            );
                            tally.same(|| format!("{name} {screen:?} {action:?} b{button} {position:?} {mods:?}"), &n, &o);
                        }
                        // A wheel step must leave no button held: the motion after it shows it.
                        let inside = (
                            position.0.clamp(0.0, f64::from(screen.0) - 1.0),
                            position.1.clamp(0.0, f64::from(screen.1) - 1.0),
                        );
                        for dy in [-1.0, 1.0] {
                            let n = new.encode_scroll(dy, inside, mods, &t, true, screen, cell);
                            let o = old.encode_scroll(dy, inside, mods, &t, true, screen, cell);
                            tally.same(
                                || format!("{name} {screen:?} wheel {dy} {inside:?} {mods:?}"),
                                &n,
                                &o,
                            );
                        }
                        let n = new.encode_mouse_motion(position, mods, &t, screen, cell);
                        let o = old.encode_mouse_motion(position, mods, &t, screen, cell);
                        tally.same(
                            || format!("{name} {screen:?} motion {position:?} {mods:?}"),
                            &n,
                            &o,
                        );
                    }
                }
            }
        }
    }
    tally.assert_clean();
}

/// Catches: the per-event `reset()` missing, which would turn deduplication on.
#[test]
fn a_same_cell_motion_is_reported_again_as_today() {
    let t = terminal_with(b"\x1b[?1003h\x1b[?1006h");
    let mut input = GhosttyInput::new();
    let none = gdk::ModifierType::empty();
    let a = input.encode_mouse_motion((1.0, 5.0), none, &t, (640, 384), (8, 16));
    let b = input.encode_mouse_motion((2.0, 5.0), none, &t, (640, 384), (8, 16));
    assert_eq!(a.as_deref(), Some(&b"\x1b[<35;1;1M"[..]));
    assert_eq!(
        b, a,
        "the old path never deduplicated, so neither does this one"
    );
}

#[derive(Clone, Debug)]
enum Ev {
    Press(u32),
    Release(u32),
    Motion,
    Wheel(bool),
    Forget(u32),
}

/// Buttons the old path and the engine count the same: the wheel buttons (4 and 5) are left out
/// because the engine's held set counts the wheel step itself and the old path never did.
fn held_button() -> impl Strategy<Value = u32> {
    prop::sample::select(vec![1u32, 2, 3, 8, 9])
}

// The strategy is a proptest `prop_oneof!`, which expands to a boxed-union type clippy's
// `disallowed_types` lint rejects in this workspace.
#[allow(clippy::disallowed_types)]
fn ev() -> impl Strategy<Value = Ev> {
    prop_oneof![
        held_button().prop_map(Ev::Press),
        held_button().prop_map(Ev::Release),
        Just(Ev::Motion),
        any::<bool>().prop_map(Ev::Wheel),
        held_button().prop_map(Ev::Forget),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn random_mouse_sequences_match_the_reference(
        config in 0usize..30,
        wide in any::<bool>(),
        steps in proptest::collection::vec((ev(), -20.0f64..700.0, -20.0f64..420.0, 0u32..8), 1..24),
    ) {
        let mut terminals = mouse_terminals();
        let (name, t) = terminals.swap_remove(config % terminals.len());
        let (screen, cell) = GEOMETRIES[usize::from(wide)];
        let (mut new, mut old) = (GhosttyInput::new(), ReferenceInput::new());
        let mut tally = Tally::default();
        for (event, x, y, mods) in steps {
            let mut state = gdk::ModifierType::empty();
            for (bit, flag) in [gdk::ModifierType::SHIFT_MASK, gdk::ModifierType::ALT_MASK, gdk::ModifierType::CONTROL_MASK].into_iter().enumerate() {
                if mods >> bit & 1 == 1 {
                    state |= flag;
                }
            }
            let position = (x, y);
            match event {
                Ev::Press(b) | Ev::Release(b) => {
                    let action = if matches!(event, Ev::Press(_)) { MouseAction::Press } else { MouseAction::Release };
                    let n = new.encode_mouse_button(b, action, position, state, &t, screen, cell);
                    let o = old.encode_mouse_button(b, action, position, state, &t, screen, cell);
                    tally.same(|| format!("{name} {event:?} {position:?}"), &n, &o);
                }
                Ev::Motion => {
                    let n = new.encode_mouse_motion(position, state, &t, screen, cell);
                    let o = old.encode_mouse_motion(position, state, &t, screen, cell);
                    tally.same(|| format!("{name} motion {position:?}"), &n, &o);
                }
                Ev::Wheel(up) => {
                    // The widget drops a wheel step outside the surface before encoding it.
                    let position = (
                        position.0.clamp(0.0, f64::from(screen.0) - 1.0),
                        position.1.clamp(0.0, f64::from(screen.1) - 1.0),
                    );
                    let dy = if up { -1.0 } else { 1.0 };
                    let n = new.encode_scroll(dy, position, state, &t, true, screen, cell);
                    let o = old.encode_scroll(dy, position, state, &t, true, screen, cell);
                    tally.same(|| format!("{name} wheel {up} {position:?}"), &n, &o);
                }
                Ev::Forget(b) => {
                    new.forget_button(b);
                    old.forget_button(b);
                }
            }
        }
        prop_assert!(tally.failures.is_empty(), "{:#?}", tally.failures);
    }
}

#[test]
fn alternate_scroll_matches_the_terminal() {
    let sequences = [
        "",
        "\x1b[?1049h",
        "\x1b[?1049h\x1b[?1007l",
        "\x1b[?1049h\x1b[?1h",
        "\x1b[?1049h\x1b[?1000h",
        "\x1b[?1h",
    ];
    for sequence in sequences {
        let t = terminal_with(sequence.as_bytes());
        let mut input = GhosttyInput::new();
        for lines in [-100isize, -65, -64, -3, -1, 0, 1, 2, 3, 64, 65, 100] {
            let new = input.alternate_scroll_keys(lines, &t);
            let old = t.alternate_scroll_keys(lines);
            if lines.unsigned_abs() <= 64 {
                assert_eq!(new, old, "{sequence:?} {lines}");
            } else {
                assert_eq!(new.is_some(), old.is_some(), "{sequence:?} {lines}");
                if let (Some(new), Some(old)) = (new, old) {
                    assert_eq!(
                        new,
                        old[..64 * 3],
                        "capped at 64 keys: {sequence:?} {lines}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Paste
// ---------------------------------------------------------------------------------------------

proptest! {
    /// Same bytes as the old paste encoder on text without C1 scalars (the engine replaces C1 scalars with a space).
    #[test]
    fn paste_encoding_matches_the_old_one_on_c1_free_text(
        parts in proptest::collection::vec(
            prop::sample::select(vec![
                "a", "é", "語", "\n", "\r", "\t", "\x1b", "[", "2", "0", "1", "~", "\x00", "\x03", "\x08",
                "\x7f", "\x0f", "\x1c", "\x1b[201~", "\x1b[200~", " ", "\r\n",
            ]),
            0..40,
        ),
    ) {
        let text = parts.concat();
        for bracketed in [false, true] {
            prop_assert_eq!(
                tililix_engine::input::paste::encode(&text, bracketed),
                tililix_vt::paste::encode(&text, bracketed),
                "{:?} bracketed={}", text, bracketed
            );
        }
        prop_assert_eq!(tililix_engine::input::paste::is_safe(&text), tililix_vt::paste::is_safe(&text), "{:?}", text);
        prop_assert_eq!(
            tililix_engine::input::paste::has_end_marker(&text),
            tililix_vt::paste::has_end_marker(&text),
            "{:?}", text
        );
    }
}

#[test]
fn a_c1_scalar_in_a_paste_becomes_a_space() {
    assert_eq!(
        tililix_engine::input::paste::encode("a\u{9b}31m", false),
        b"a 31m"
    );
}
