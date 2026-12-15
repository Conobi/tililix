//! The shipped terminfo entry's key capabilities equal what the engine encodes. The entry's
//! own `smkx` is applied first, so the application-mode strings (`kcuu1`, `khome`, `kent`)
//! are checked in the mode a ncurses program puts the terminal in.
//!
//! This is the engine copy of the key half of `tililix-vt`'s `terminfo_keys`; the mouse
//! and focus halves live with their own encoders. It stays until the terminfo entry stops
//! being generated from the Ghostty fork.

use std::collections::BTreeMap;

use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, Mods};

const ENTRY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packaging/terminfo/xterm-tililix-256color.terminfo"
);

/// Capabilities that are not keys: the mouse prefix and the focus reports.
const NOT_KEYS: [&str; 3] = ["kmous", "kxIN", "kxOUT"];

/// `name -> raw terminfo value` of every string capability in the entry.
fn string_caps() -> BTreeMap<String, String> {
    let source = std::fs::read_to_string(ENTRY)
        .unwrap_or_else(|e| panic!("{ENTRY}: {e} (run scripts/gen-terminfo.py)"));
    let mut caps = BTreeMap::new();
    for line in source.lines().filter(|l| l.starts_with('\t')) {
        let field = line
            .trim()
            .strip_suffix(',')
            .expect("every capability line ends in a comma");
        if let Some((name, value)) = field.split_once('=') {
            caps.insert(name.to_owned(), value.to_owned());
        }
    }
    caps
}

/// The bytes a terminfo string value stands for (the escapes the entry uses).
fn unescape(raw: &str) -> Vec<u8> {
    let b = raw.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 1;
                match b[i] {
                    b'E' | b'e' => out.push(0x1b),
                    b'n' | b'l' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b's' => out.push(b' '),
                    c @ (b'\\' | b',' | b'^' | b':') => out.push(c),
                    b'0'..=b'9' => {
                        let (mut value, mut digits) = (0u32, 0);
                        while digits < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                            value = value * 8 + u32::from(b[i] - b'0');
                            i += 1;
                            digits += 1;
                        }
                        out.push(value as u8);
                        continue;
                    }
                    other => panic!("unsupported terminfo escape \\{}", other as char),
                }
            }
            b'^' => {
                i += 1;
                out.push(if b[i] == b'?' { 0x7f } else { b[i] & 0x1f });
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// `bytes` written as a terminfo value, for a message that can be pasted into `KEY_OVERRIDES`.
fn terminfo_form(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x1b => "\\E".to_owned(),
            0x7f => "^?".to_owned(),
            0..=0x1f => format!("^{}", (b + 64) as char),
            b'\\' => "\\\\".to_owned(),
            b',' => "\\,".to_owned(),
            _ => (b as char).to_string(),
        })
        .collect()
}

/// The modes after the terminal ran `smkx`: DECCKM (`CSI ? 1 h`) and DECKPAM (`ESC =`).
fn modes_after(smkx: &[u8]) -> KeyModes {
    let mut modes = KeyModes::TERMINAL_DEFAULT;
    let mut rest = smkx;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix(b"\x1b[?1h") {
            modes.cursor_keys_application = true;
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix(b"\x1b=") {
            modes.keypad_application = true;
            rest = tail;
        } else {
            panic!("smkx holds a sequence this test does not model: {rest:?}");
        }
    }
    modes
}

/// xterm's modifier parameter (2 = shift, 3 = alt, 5 = ctrl, ...) as modifiers.
fn xterm_mods(param: u32) -> Mods {
    let bits = param - 1;
    let mut mods = Mods::from_bits_truncate(0);
    if bits & 1 != 0 {
        mods |= Mods::SHIFT;
    }
    if bits & 2 != 0 {
        mods |= Mods::ALT;
    }
    if bits & 4 != 0 {
        mods |= Mods::CTRL;
    }
    mods
}

/// The key and modifiers a `k*` capability names, or `None` for one this test does not know.
fn classify(cap: &str) -> Option<(Key, Mods)> {
    let plain = Mods::from_bits_truncate(0);
    let fixed = match cap {
        "kcuu1" => Some((Key::ArrowUp, plain)),
        "kcud1" => Some((Key::ArrowDown, plain)),
        "kcub1" => Some((Key::ArrowLeft, plain)),
        "kcuf1" => Some((Key::ArrowRight, plain)),
        "khome" => Some((Key::Home, plain)),
        "kend" => Some((Key::End, plain)),
        "kich1" => Some((Key::Insert, plain)),
        "kdch1" => Some((Key::Delete, plain)),
        "knp" => Some((Key::PageDown, plain)),
        "kpp" => Some((Key::PageUp, plain)),
        "kbs" => Some((Key::Backspace, plain)),
        "kent" => Some((Key::NumpadEnter, plain)),
        "kcbt" => Some((Key::Tab, xterm_mods(2))),
        "kind" => Some((Key::ArrowDown, xterm_mods(2))),
        "kri" => Some((Key::ArrowUp, xterm_mods(2))),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    if let Some(n) = cap.strip_prefix("kf").and_then(|n| n.parse::<u32>().ok()) {
        // terminfo's convention: kf1-12 plain, then twelve each for shift, ctrl,
        // ctrl+shift, alt; kf61-63 are alt+shift F1-F3.
        let mods = match (n.checked_sub(1)? / 12, n) {
            (0, 1..) => plain,
            (1, _) => xterm_mods(2),
            (2, _) => xterm_mods(5),
            (3, _) => xterm_mods(6),
            (4, _) => xterm_mods(3),
            (5, _) => xterm_mods(4),
            _ => return None,
        };
        let key = Key::ALL[Key::F1 as usize + ((n - 1) % 12) as usize];
        return Some((key, mods));
    }
    // kUP, kUP3..kUP7 and the like: shift (no digit) or xterm modifier 3..=7.
    const MODIFIED: [(&str, Key); 10] = [
        ("kUP", Key::ArrowUp),
        ("kDN", Key::ArrowDown),
        ("kLFT", Key::ArrowLeft),
        ("kRIT", Key::ArrowRight),
        ("kHOM", Key::Home),
        ("kEND", Key::End),
        ("kIC", Key::Insert),
        ("kDC", Key::Delete),
        ("kNXT", Key::PageDown),
        ("kPRV", Key::PageUp),
    ];
    for (prefix, key) in MODIFIED {
        if let Some(rest) = cap.strip_prefix(prefix) {
            return match rest {
                "" => Some((key, xterm_mods(2))),
                "3" | "4" | "5" | "6" | "7" => Some((key, xterm_mods(rest.parse().ok()?))),
                _ => None,
            };
        }
    }
    None
}

#[test]
fn every_key_capability_equals_the_engine_output() {
    let caps = string_caps();
    let modes = modes_after(&unescape(&caps["smkx"]));
    assert!(modes.cursor_keys_application && modes.keypad_application);

    let (mut checked, mut problems) = (0, Vec::new());
    for (cap, raw) in caps.iter().filter(|(c, _)| c.starts_with('k')) {
        if NOT_KEYS.contains(&cap.as_str()) {
            continue;
        }
        let Some((key, mods)) = classify(cap) else {
            problems.push(format!(
                "{cap}: no key is known for this capability; teach classify()"
            ));
            continue;
        };
        let event = KeyEvent {
            mods,
            ..KeyEvent::new(key)
        };
        let got = encode_key(&event, &modes).expect("encodes");
        let want = unescape(raw);
        checked += 1;
        if got.as_slice() != want {
            problems.push(format!(
                "{cap}: entry `{raw}`, engine `{}` (KEY_OVERRIDES value)",
                terminfo_form(got.as_slice())
            ));
        }
    }
    assert!(
        checked >= 130,
        "only {checked} key capabilities found; is the entry parsed?"
    );
    assert!(
        problems.is_empty(),
        "key capabilities:\n  {}",
        problems.join("\n  ")
    );
}

#[test]
fn the_unescaper_reads_the_forms_the_entry_uses() {
    assert_eq!(unescape(r"\E[1;2A"), b"\x1b[1;2A");
    assert_eq!(unescape("^?"), [0x7f]);
    assert_eq!(unescape("^G"), [7]);
    assert_eq!(unescape(r"\E]\E\\\Ec"), b"\x1b]\x1b\\\x1bc");
    assert_eq!(unescape(r"a\,b"), b"a,b");
    assert_eq!(unescape(r"\177"), [0x7f]);
    assert_eq!(terminfo_form(b"\x1b[3;2~"), r"\E[3;2~");
}

#[test]
fn smkx_is_the_two_sequences_the_test_models() {
    let caps = string_caps();
    assert_eq!(unescape(&caps["smkx"]), b"\x1b[?1h\x1b=");
}
