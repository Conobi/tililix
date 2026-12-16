//! The Kitty key encoder against libghostty: the engine's bytes equal the oracle's for every
//! valid input the sweeps reach, under every non-empty flag set. No input is left out; the
//! engine's types cannot hold the inputs the oracle accepts and the engine refuses (control
//! text, control `unshifted`, text over 128 bytes), which `input_kitty_adversarial.rs` covers.

use tililix_engine::input::{
    encode_key, Key, KeyAction, KeyEvent, KeyModes, KeyText, KittyFlags, Mods,
};
use tililix_vt::{
    Key as OracleKey, KeyAction as OracleAction, KeyEncoder, KeyEvent as OracleEvent, Terminal,
};

/// The mode vectors of sweeps A to C: all off, all on, only the Kitty-irrelevant pair of
/// application cursor and keypad, and mode 1036 alone.
const VECTORS: [u8; 4] = [0b000000, 0b111111, 0b000011, 0b010000];

fn modes_from(bits: u8, flags: u8) -> KeyModes {
    KeyModes {
        cursor_keys_application: bits & 1 != 0,
        keypad_application: bits & 2 != 0,
        backarrow_sends_bs: bits & 4 != 0,
        ignore_keypad_with_numlock: bits & 8 != 0,
        alt_sends_escape_prefix: bits & 16 != 0,
        modify_other_keys_2: bits & 32 != 0,
        kitty: KittyFlags::from_bits_truncate(flags),
    }
}

/// An oracle encoder whose terminal has the mode vector set and the Kitty flags pushed.
fn oracle_encoder(bits: u8, flags: u8) -> KeyEncoder {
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
    terminal.feed(format!("\x1b[>{flags}u").as_bytes());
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

struct Run {
    /// Indexed `[flags - 1][vector index]` (sweeps A to C) or by the full vector (sweep E).
    encoders: Vec<Vec<KeyEncoder>>,
    event: OracleEvent,
    total: u64,
    bad: u64,
    first: Vec<String>,
}

impl Run {
    /// One oracle encoder per flag set and per entry of `vectors`.
    fn new(vectors: &[u8]) -> Run {
        Run {
            encoders: (1..=31u8)
                .map(|flags| vectors.iter().map(|v| oracle_encoder(*v, flags)).collect())
                .collect(),
            event: OracleEvent::new().expect("oracle event"),
            total: 0,
            bad: 0,
            first: Vec::new(),
        }
    }

    fn compare(&mut self, flags: u8, slot: usize, bits: u8, event: &KeyEvent<'_>) {
        apply(&mut self.event, event);
        let mut buf = [0u8; 1024];
        let want = self.encoders[usize::from(flags - 1)][slot]
            .encode_into(&self.event, &mut buf)
            .map(|n| buf[..n].to_vec());
        let got = encode_key(event, &modes_from(bits, flags)).expect("text within the limit");
        self.total += 1;
        match want {
            Ok(want) if want == got.as_slice() => {}
            other => {
                self.bad += 1;
                if self.first.len() < 20 {
                    self.first.push(format!(
                        "{event:?} flags {flags:#07b} modes {bits:#08b}: engine {:?}, libghostty {other:?}",
                        got.as_slice()
                    ));
                }
            }
        }
    }

    fn finish(&self, least: u64) {
        println!("compared {} events, {} differences", self.total, self.bad);
        assert_eq!(self.bad, 0, "first differences:\n{}", self.first.join("\n"));
        assert!(self.total > least, "only {} events", self.total);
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
    "", "a", "A", "é", "日", "😀", " ", "ab", "e\u{301}", "1", "0", "9", "Z", "@", "/", "_", "-",
    "[", "]", "\\", "?", "~", "^", "`", "#", "+",
];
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

const ACTIONS: [KeyAction; 3] = [KeyAction::Press, KeyAction::Repeat, KeyAction::Release];

#[test]
fn the_oracle_really_is_in_kitty_mode() {
    let mut run = Run::new(&VECTORS);
    let event = KeyEvent {
        mods: Mods::CTRL,
        unshifted: Some('a'),
        ..KeyEvent::new(Key::KeyA)
    };
    let mut oracle = OracleEvent::new().expect("oracle event");
    apply(&mut oracle, &event);
    let mut buf = [0u8; 64];
    let n = run.encoders[0][0]
        .encode_into(&oracle, &mut buf)
        .expect("encode");
    assert_eq!(&buf[..n], b"\x1b[97;5u", "flags 1: disambiguate");
    let legacy = encode_key(&event, &modes_from(0, 0)).expect("short");
    assert_eq!(
        legacy.as_slice(),
        b"\x01",
        "the engine is in legacy mode with flags 0"
    );
}

#[test]
fn kitty_key_encoding_equals_libghostty() {
    let mut run = Run::new(&VECTORS);

    // Sweep A: every key x 31 flag sets x 16 binding sets x 4 lock sets x 3 actions x 3
    // unshifted values, no text; the mode vector rotates with the key and the set.
    let unshifted = [None, Some('a'), Some('é')];
    for (k, key) in Key::ALL.iter().enumerate() {
        for flags in 1..=31u8 {
            for set in 0..16u16 {
                let slot = (k + usize::from(set)) % VECTORS.len();
                for locks in [0u16, 0x10, 0x20, 0x30] {
                    for action in ACTIONS {
                        for u in unshifted {
                            let event = KeyEvent {
                                action,
                                mods: Mods::from_bits_truncate(set | locks),
                                unshifted: u,
                                ..KeyEvent::new(*key)
                            };
                            run.compare(flags, slot, VECTORS[slot], &event);
                        }
                    }
                }
            }
        }
    }

    // Sweep B: three million seeded events with text, unshifted, consumed modifiers, every
    // action, composing, side and lock bits. Half the keys are the printable ones, whose
    // codepoint feeds the base-layout alternate; flags lean to alternates and report-all.
    let printable: Vec<Key> = Key::ALL
        .iter()
        .copied()
        .filter(|k| k.codepoint().is_some())
        .collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..3_000_000 {
        let key = if rng.below(2) == 0 {
            rng.pick(&printable)
        } else {
            Key::ALL[rng.below(Key::ALL.len())]
        };
        let flags = match rng.below(4) {
            0 => 1 + rng.below(31) as u8,
            1 => 4 | (1 + rng.below(31) as u8),
            2 => 8 | (1 + rng.below(31) as u8),
            _ => 31,
        };
        let slot = rng.below(VECTORS.len());
        let consumed = if rng.below(3) == 0 {
            Mods::from_bits_truncate(rng.below(16) as u16)
        } else {
            Mods::from_bits_truncate(0)
        };
        let event = KeyEvent {
            key,
            action: rng.pick(&[
                KeyAction::Press,
                KeyAction::Press,
                KeyAction::Press,
                KeyAction::Repeat,
                KeyAction::Release,
            ]),
            mods: Mods::from_bits_truncate(rng.below(1024) as u16),
            consumed_mods: consumed,
            text: KeyText::new(rng.pick(&TEXTS)).expect("no control scalar"),
            unshifted: rng.pick(&UNSHIFTED),
            composing: rng.below(10) == 0,
        };
        run.compare(flags, slot, VECTORS[slot], &event);
    }
    run.finish(3_000_000);
}

#[test]
fn kitty_long_texts_equal_libghostty() {
    let mut run = Run::new(&VECTORS);
    let mut texts: Vec<String> = (1..=128).map(|n| "z".repeat(n)).collect();
    for scalar in ["é", "日", "😀"] {
        let width = scalar.len();
        for n in 1..=(128 / width) {
            texts.push(scalar.repeat(n));
        }
    }
    let mods = [
        Mods::from_bits_truncate(0),
        Mods::SHIFT,
        Mods::CTRL,
        Mods::ALT | Mods::SUPER,
    ];
    let keys = [
        Key::KeyA,
        Key::Unidentified,
        Key::Enter,
        Key::ArrowUp,
        Key::F5,
    ];
    for text in &texts {
        let text = KeyText::new(text).expect("no control scalar");
        for flags in 1..=31u8 {
            for (m, mods) in mods.iter().enumerate() {
                for key in keys {
                    for action in ACTIONS {
                        let slot = (m + usize::from(flags)) % VECTORS.len();
                        let event = KeyEvent {
                            action,
                            mods: *mods,
                            text,
                            unshifted: Some('a'),
                            ..KeyEvent::new(key)
                        };
                        run.compare(flags, slot, VECTORS[slot], &event);
                    }
                }
            }
        }
    }
    run.finish(300_000);
}

#[test]
fn the_boolean_modes_do_not_change_the_kitty_path() {
    let all: Vec<u8> = (0..64u8).collect();
    let mut run = Run::new(&all);
    let events = [
        KeyEvent::new(Key::ArrowUp),
        KeyEvent::new(Key::Enter),
        KeyEvent::new(Key::Backspace),
        KeyEvent::new(Key::NumpadEnter),
        KeyEvent::new(Key::Numpad5),
        KeyEvent {
            mods: Mods::ALT,
            text: KeyText::new("é").expect("no control scalar"),
            unshifted: Some('e'),
            ..KeyEvent::new(Key::KeyE)
        },
        KeyEvent {
            mods: Mods::ALT,
            text: KeyText::new("ab").expect("no control scalar"),
            ..KeyEvent::new(Key::Unidentified)
        },
        KeyEvent {
            mods: Mods::CTRL | Mods::NUM_LOCK,
            unshifted: Some('c'),
            ..KeyEvent::new(Key::KeyC)
        },
        KeyEvent {
            action: KeyAction::Release,
            ..KeyEvent::new(Key::Escape)
        },
        KeyEvent {
            composing: true,
            ..KeyEvent::new(Key::ShiftLeft)
        },
        KeyEvent {
            mods: Mods::SHIFT,
            text: KeyText::new("A").expect("no control scalar"),
            unshifted: Some('a'),
            ..KeyEvent::new(Key::KeyA)
        },
        KeyEvent::new(Key::F5),
    ];
    for flags in 1..=31u8 {
        for bits in 0..64u8 {
            for event in &events {
                run.compare(flags, usize::from(bits), bits, event);
            }
        }
    }
    run.finish(20_000);
}
