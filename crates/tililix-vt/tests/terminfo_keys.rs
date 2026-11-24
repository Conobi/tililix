//! The shipped terminfo entry's key, mouse and focus capabilities equal what
//! the encoders send. The entry's own `smkx` is fed to the terminal first, so
//! the application-mode strings (`kcuu1`, `khome`, `kent`) are checked in the
//! mode a ncurses program puts the terminal in.

#![deny(unsafe_code)]

use std::collections::BTreeMap;

use tililix_vt::{
    ffi, Key, KeyAction, KeyEncoder, Modifiers, MouseAction, MouseButton, MouseEncoder, Terminal,
};

const ENTRY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packaging/terminfo/xterm-tililix-256color.terminfo"
);

/// Capabilities that are not keys: checked by `mouse_and_focus_capabilities_match_the_reports`.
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

/// xterm's modifier parameter (2 = shift, 3 = alt, 5 = ctrl, …) as modifiers.
fn xterm_mods(param: u32) -> Modifiers {
    let bits = param - 1;
    Modifiers {
        shift: bits & 1 != 0,
        alt: bits & 2 != 0,
        ctrl: bits & 4 != 0,
        super_key: false,
    }
}

/// The key and modifiers a `k*` capability names, or `None` for one this test does not know.
fn classify(cap: &str) -> Option<(i32, Modifiers)> {
    let plain = Modifiers::default();
    let fixed = match cap {
        "kcuu1" => Some((ffi::GHOSTTY_KEY_ARROW_UP, plain)),
        "kcud1" => Some((ffi::GHOSTTY_KEY_ARROW_DOWN, plain)),
        "kcub1" => Some((ffi::GHOSTTY_KEY_ARROW_LEFT, plain)),
        "kcuf1" => Some((ffi::GHOSTTY_KEY_ARROW_RIGHT, plain)),
        "khome" => Some((ffi::GHOSTTY_KEY_HOME, plain)),
        "kend" => Some((ffi::GHOSTTY_KEY_END, plain)),
        "kich1" => Some((ffi::GHOSTTY_KEY_INSERT, plain)),
        "kdch1" => Some((ffi::GHOSTTY_KEY_DELETE, plain)),
        "knp" => Some((ffi::GHOSTTY_KEY_PAGE_DOWN, plain)),
        "kpp" => Some((ffi::GHOSTTY_KEY_PAGE_UP, plain)),
        "kbs" => Some((ffi::GHOSTTY_KEY_BACKSPACE, plain)),
        "kent" => Some((ffi::GHOSTTY_KEY_NUMPAD_ENTER, plain)),
        "kcbt" => Some((ffi::GHOSTTY_KEY_TAB, xterm_mods(2))),
        "kind" => Some((ffi::GHOSTTY_KEY_ARROW_DOWN, xterm_mods(2))),
        "kri" => Some((ffi::GHOSTTY_KEY_ARROW_UP, xterm_mods(2))),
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
        return Some((ffi::GHOSTTY_KEY_F1 + ((n - 1) % 12) as i32, mods));
    }
    // kUP, kUP3..kUP7 and the like: shift (no digit) or xterm modifier 3..=7.
    const MODIFIED: [(&str, i32); 10] = [
        ("kUP", ffi::GHOSTTY_KEY_ARROW_UP),
        ("kDN", ffi::GHOSTTY_KEY_ARROW_DOWN),
        ("kLFT", ffi::GHOSTTY_KEY_ARROW_LEFT),
        ("kRIT", ffi::GHOSTTY_KEY_ARROW_RIGHT),
        ("kHOM", ffi::GHOSTTY_KEY_HOME),
        ("kEND", ffi::GHOSTTY_KEY_END),
        ("kIC", ffi::GHOSTTY_KEY_INSERT),
        ("kDC", ffi::GHOSTTY_KEY_DELETE),
        ("kNXT", ffi::GHOSTTY_KEY_PAGE_DOWN),
        ("kPRV", ffi::GHOSTTY_KEY_PAGE_UP),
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
fn every_key_capability_equals_the_encoders_output() {
    let caps = string_caps();
    let mut terminal = Terminal::new(24, 80, 0).expect("terminal");
    terminal.feed(&unescape(&caps["smkx"]));
    let mut encoder = KeyEncoder::new().expect("key encoder");
    encoder.sync_from_terminal(&terminal);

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
        let got = encoder
            .encode(Key::Raw(key), KeyAction::Press, mods, None)
            .expect("encode");
        let want = unescape(raw);
        checked += 1;
        if got != want {
            problems.push(format!(
                "{cap}: entry `{raw}`, encoder `{}` (KEY_OVERRIDES value)",
                terminfo_form(&got)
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
fn mouse_and_focus_capabilities_match_the_reports() {
    let caps = string_caps();
    let mut terminal = Terminal::new(24, 80, 0).expect("terminal");
    terminal.feed(b"\x1b[?1000h\x1b[?1006h");
    let mut mouse = MouseEncoder::new().expect("mouse encoder");
    mouse.sync_from_terminal(&terminal);
    mouse.set_size(640, 384, 8, 16);
    let press = mouse
        .encode(
            MouseAction::Press,
            Some(MouseButton::Left),
            4.0,
            4.0,
            Modifiers::default(),
        )
        .expect("encode");
    assert!(
        press.starts_with(&unescape(&caps["kmous"])),
        "kmous {:?} is not the prefix of the SGR report {press:?}",
        caps["kmous"]
    );

    terminal.feed(&unescape(&caps["fe"]));
    let _ = terminal.set_focused(false);
    assert_eq!(terminal.set_focused(true), Some(unescape(&caps["kxIN"])));
    assert_eq!(terminal.set_focused(false), Some(unescape(&caps["kxOUT"])));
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
