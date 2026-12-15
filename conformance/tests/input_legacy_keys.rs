//! The legacy key encoder against libghostty: the engine's bytes equal the oracle's for
//! every valid input the sweeps reach.
//!
//! Left out, each a reviewed difference of the input spec: Alt with mode 1036 and a
//! multi-scalar text (`alt-prefix-needs-a-single-scalar`: the oracle prefixes the whole
//! text); texts over 128 bytes (`key-text-too-long-is-an-error`); control text and a control
//! or invalid unshifted character (`typed-text-controls-dropped`,
//! `key-api-values-out-of-range`: the engine's types cannot hold them).

use tililix_engine::input::{
    encode_key, Key, KeyAction, KeyEvent, KeyModes, KeyText, KittyFlags, Mods,
};
use tililix_vt::{
    ffi, Key as OracleKey, KeyAction as OracleAction, KeyEncoder, KeyEvent as OracleEvent, Terminal,
};

/// One of the 64 vectors of the six boolean modes: bit 0 DECCKM, 1 keypad application,
/// 2 DECBKM, 3 mode 1035, 4 mode 1036, 5 modifyOtherKeys state 2.
fn modes_from(bits: u8) -> KeyModes {
    KeyModes {
        cursor_keys_application: bits & 1 != 0,
        keypad_application: bits & 2 != 0,
        backarrow_sends_bs: bits & 4 != 0,
        ignore_keypad_with_numlock: bits & 8 != 0,
        alt_sends_escape_prefix: bits & 16 != 0,
        modify_other_keys_2: bits & 32 != 0,
        kitty: KittyFlags::DISABLED,
    }
}

/// An oracle encoder whose terminal was fed the switches of one mode vector.
fn oracle_encoder(bits: u8) -> KeyEncoder {
    let mut terminal = Terminal::new(24, 80, 0).expect("terminal");
    let on = |bit: u8| bits & bit != 0;
    let switch = |number: &str, set: bool| format!("\x1b[?{number}{}", if set { 'h' } else { 'l' });
    terminal.feed(switch("1", on(1)).as_bytes());
    terminal.feed(switch("66", on(2)).as_bytes());
    terminal.feed(switch("67", on(4)).as_bytes());
    terminal.feed(switch("1035", on(8)).as_bytes());
    terminal.feed(switch("1036", on(16)).as_bytes());
    if on(32) {
        terminal.feed(b"\x1b[>4;2m");
    }
    let mut encoder = KeyEncoder::new().expect("key encoder");
    encoder.sync_from_terminal(&terminal);
    encoder
}

fn apply(oracle: &mut OracleEvent, event: &KeyEvent<'_>) {
    oracle.set_key(OracleKey::Raw(i32::from(event.key as u16)));
    oracle.set_action(match event.action {
        KeyAction::Press => OracleAction::Press,
        KeyAction::Repeat => OracleAction::Repeat,
        KeyAction::Release => OracleAction::Release,
    });
    oracle.set_mods(event.mods.bits());
    oracle.set_consumed_mods(event.consumed_mods.bits());
    oracle.set_unshifted_codepoint(event.unshifted.map_or(0, u32::from));
    oracle.set_composing(event.composing);
    oracle.set_utf8(event.text.as_str());
}

/// Inputs outside the comparison (see the module docs).
fn excluded(event: &KeyEvent<'_>, bits: u8) -> bool {
    let multi_scalar = event.text.as_str().chars().count() >= 2;
    multi_scalar && bits & 16 != 0 && event.mods.contains(Mods::ALT)
}

struct Run {
    encoders: Vec<KeyEncoder>,
    event: OracleEvent,
    total: u64,
    bad: u64,
    first: Vec<String>,
}

impl Run {
    fn new() -> Run {
        Run {
            encoders: (0..64u8).map(oracle_encoder).collect(),
            event: OracleEvent::new().expect("oracle event"),
            total: 0,
            bad: 0,
            first: Vec::new(),
        }
    }

    fn compare(&mut self, bits: u8, event: &KeyEvent<'_>) {
        if excluded(event, bits) {
            return;
        }
        apply(&mut self.event, event);
        let mut buf = [0u8; 1024];
        let want = self.encoders[usize::from(bits)]
            .encode_into(&self.event, &mut buf)
            .map(|n| buf[..n].to_vec());
        let got = encode_key(event, &modes_from(bits)).expect("short text");
        self.total += 1;
        match want {
            Ok(want) if want == got.as_slice() => {}
            other => {
                self.bad += 1;
                if self.first.len() < 20 {
                    self.first.push(format!(
                        "{event:?} modes {bits:#08b}: engine {:?}, libghostty {other:?}",
                        got.as_slice()
                    ));
                }
            }
        }
    }
}

/// xorshift64: deterministic, so a failure reproduces.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

const TEXTS: [&str; 26] = [
    "", "a", "A", "é", "日", "😀", " ", "ab", "e\u{301}", "1", "0", "9", "Z", "@", "/", "_", "-", "[",
    "]", "\\", "?", "~", "^", "`", "#", "+",
];
// Uppercase, punctuation and a digit, so text and unshifted disagree (Ctrl+Shift+`_`
// with unshifted `-`).
const UNSHIFTED: [Option<char>; 11] = [
    None,
    Some('a'),
    Some('é'),
    Some(' '),
    Some('A'),
    Some('-'),
    Some('/'),
    Some('['),
    Some('1'),
    Some('2'),
    Some('='),
];

#[test]
fn legacy_key_encoding_equals_libghostty() {
    let mut run = Run::new();

    // Sweep A: every key x 16 binding sets x lock bits x 64 mode vectors, no text.
    for key in Key::ALL {
        for bits in 0..64u8 {
            for set in 0..16u16 {
                for locks in [0u16, 0x30] {
                    let event = KeyEvent {
                        mods: Mods::from_bits_truncate(set | locks),
                        ..KeyEvent::new(key)
                    };
                    run.compare(bits, &event);
                }
            }
        }
    }

    // Sweep B: three million seeded events with text, unshifted, consumed mods, repeat,
    // release and composing, side and lock bits included.
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..3_000_000 {
        let key = Key::ALL[rng.below(Key::ALL.len())];
        let bits = rng.below(64) as u8;
        let action = rng.pick(&[
            KeyAction::Press,
            KeyAction::Press,
            KeyAction::Press,
            KeyAction::Repeat,
            KeyAction::Release,
        ]);
        let consumed = if rng.below(3) == 0 {
            Mods::from_bits_truncate(rng.below(16) as u16)
        } else {
            Mods::from_bits_truncate(0)
        };
        let event = KeyEvent {
            key,
            action,
            mods: Mods::from_bits_truncate(rng.below(1024) as u16),
            consumed_mods: consumed,
            text: KeyText::new(rng.pick(&TEXTS)).expect("no control scalar"),
            unshifted: rng.pick(&UNSHIFTED),
            composing: rng.below(10) == 0,
        };
        run.compare(bits, &event);
    }

    println!("compared {} events, {} differences", run.total, run.bad);
    assert_eq!(run.bad, 0, "first differences:\n{}", run.first.join("\n"));
    assert!(run.total > 3_000_000);
}

#[test]
fn key_discriminants_equal_the_c_codes() {
    let pairs = [
        (Key::Unidentified, ffi::GHOSTTY_KEY_UNIDENTIFIED),
        (Key::Backquote, ffi::GHOSTTY_KEY_BACKQUOTE),
        (Key::KeyA, ffi::GHOSTTY_KEY_A),
        (Key::Backspace, ffi::GHOSTTY_KEY_BACKSPACE),
        (Key::Enter, ffi::GHOSTTY_KEY_ENTER),
        (Key::Space, ffi::GHOSTTY_KEY_SPACE),
        (Key::Tab, ffi::GHOSTTY_KEY_TAB),
        (Key::Delete, ffi::GHOSTTY_KEY_DELETE),
        (Key::End, ffi::GHOSTTY_KEY_END),
        (Key::Home, ffi::GHOSTTY_KEY_HOME),
        (Key::Insert, ffi::GHOSTTY_KEY_INSERT),
        (Key::PageDown, ffi::GHOSTTY_KEY_PAGE_DOWN),
        (Key::PageUp, ffi::GHOSTTY_KEY_PAGE_UP),
        (Key::ArrowDown, ffi::GHOSTTY_KEY_ARROW_DOWN),
        (Key::ArrowLeft, ffi::GHOSTTY_KEY_ARROW_LEFT),
        (Key::ArrowRight, ffi::GHOSTTY_KEY_ARROW_RIGHT),
        (Key::ArrowUp, ffi::GHOSTTY_KEY_ARROW_UP),
        (Key::NumpadEnter, ffi::GHOSTTY_KEY_NUMPAD_ENTER),
        (Key::Escape, ffi::GHOSTTY_KEY_ESCAPE),
        (Key::F1, ffi::GHOSTTY_KEY_F1),
        (Key::Fn, ffi::GHOSTTY_KEY_FN),
        (Key::Paste, ffi::GHOSTTY_KEY_LAST),
    ];
    for (key, code) in pairs {
        assert_eq!(i32::from(key as u16), code, "{key:?}");
    }
    assert_eq!(Key::ALL.len() as i32, ffi::GHOSTTY_KEY_LAST + 1);
}
