//! The committed terminfo entry: parsing and the capability classes.

pub mod expand;

use std::collections::BTreeMap;

pub const ENTRY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packaging/terminfo/xterm-tililix-256color.terminfo"
);

/// Capabilities the terminal receives, not sends: each with its reason. `k*` (key strings) is
/// checked by the key tests, so the whole `k` family is input.
pub const INPUT_CAPS: &[(&str, &str)] = &[
    (
        "PS",
        "bracketed paste start, sent by the terminal to the program",
    ),
    (
        "PE",
        "bracketed paste end, sent by the terminal to the program",
    ),
    ("rv", "pattern of the secondary attributes answer"),
    ("xr", "pattern of the XTVERSION answer"),
    ("xm", "mouse report format"),
    ("u6", "cursor position report format"),
    ("u8", "primary attributes answer pattern"),
];

pub fn is_input(name: &str) -> bool {
    name.starts_with('k') || INPUT_CAPS.iter().any(|(n, _)| *n == name)
}

/// `name -> raw value` of every string capability.
pub fn string_caps() -> BTreeMap<String, Vec<u8>> {
    let source = std::fs::read_to_string(ENTRY).unwrap_or_else(|e| {
        panic!("{ENTRY}: {e} (the entry is committed; run scripts/gen-terminfo.py)")
    });
    source
        .lines()
        .filter(|l| l.starts_with('\t'))
        .filter_map(|l| {
            l.trim()
                .strip_suffix(',')?
                .split_once('=')
                .map(|(n, v)| (n.to_owned(), unescape(v)))
        })
        .collect()
}

/// terminfo escapes: `\E \e \n \l \r \t \b \f \s \\ \, \: \^ \0 \NNN` and `^X`; `%` text is kept as written.
pub fn unescape(raw: &str) -> Vec<u8> {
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
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b's' => out.push(b' '),
                    b'0'..=b'7' => {
                        let digits: String = b[i..]
                            .iter()
                            .take(3)
                            .take_while(|c| (b'0'..=b'7').contains(c))
                            .map(|c| *c as char)
                            .collect();
                        out.push(u8::from_str_radix(&digits, 8).expect("octal"));
                        i += digits.len() - 1;
                    }
                    other => out.push(other),
                }
            }
            b'^' if i + 1 < b.len() && b[i + 1].is_ascii_alphabetic() => {
                out.push(b[i + 1].to_ascii_uppercase() - b'@');
                i += 1;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}
