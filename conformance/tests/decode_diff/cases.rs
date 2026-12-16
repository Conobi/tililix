//! The case tables of the decode differential: each case is the bytes to feed and the id of the
//! divergence entry it must produce (`None` = both sides must be equal).

/// One input and what it must classify as.
pub struct Case {
    pub name: String,
    pub bytes: Vec<u8>,
    pub entry: Option<&'static str>,
}

fn sgr(params: &str, entry: Option<&'static str>) -> Case {
    Case {
        name: format!("CSI {params} m"),
        bytes: format!("\x1b[{params}mx").into_bytes(),
        entry,
    }
}

/// Every SGR shape the differential pins, with the entry each difference must fire.
pub fn sgr_cases() -> Vec<Case> {
    let mut out = Vec::new();
    // every single code, 0 to 109, and a few above
    for n in (0..=109).chain([150, 255, 256, 65535]) {
        out.push(sgr(&format!("{n}"), None));
    }
    // underline styles and colon forms that agree
    for n in 0..=9 {
        out.push(sgr(&format!("4:{n}"), None));
    }
    // 256-colour and direct colour, both separators, all three targets
    for t in [38, 48, 58] {
        for i in [0, 1, 7, 8, 15, 16, 231, 232, 255] {
            out.push(sgr(&format!("{t};5;{i}"), None));
            out.push(sgr(&format!("{t}:5:{i}"), None));
        }
        for (r, g, b) in [(0, 0, 0), (1, 2, 3), (255, 255, 255), (256, 300, 65535)] {
            out.push(sgr(&format!("{t};2;{r};{g};{b}"), None));
            out.push(sgr(&format!("{t}:2::{r}:{g}:{b}"), None));
            out.push(sgr(&format!("{t}:2:{r}:{g}:{b}"), None));
        }
    }
    // the divergences (the entry each must fire)
    for t in ["38", "48", "58"] {
        out.push(sgr(
            &format!("{t}:5:1:2"),
            Some("sgr-colon-colour-extra-member"),
        ));
    }
    for s in ["38;2;1;2", "38;7;1;3", "38:2", "48:7", "58:4"] {
        out.push(sgr(s, Some("sgr-cut-colour-forms")));
    }
    // The cut `38;5`, `48;5` and `38:5` read the `5` as blink in libghostty: the dump has no blink
    // field, so no difference is visible. Likewise a trailing empty parameter after a bare zero
    // (`;`, `1;;`) or an empty colon member after `4` (`4:`) resets or sets what the other side does.
    for s in ["38;5", "48;5", "38:5", ";", "4:", "1;;"] {
        out.push(sgr(s, None));
    }
    out.push(sgr("1;", Some("csi-trailing-empty-param")));
    // parity pins (equal on both sides)
    for s in [
        "0:5",
        "4:3:1",
        "4:9",
        "4:255",
        "38:2;1;2;3",
        "1:2:3",
        "0;1;4:3;38;5;196;48;2;1;2;3",
    ] {
        out.push(sgr(s, None));
    }
    out
}

/// `n` seeded SGR parameter lists over a small alphabet (xorshift64: a failure reproduces from the seed).
///
/// An extended colour (`38`, `48`, `58`) is drawn only as the first parameter or as a complete
/// form, because a divergence trigger matches by position from the first parameter.
pub fn sgr_random(n: usize, seed: u64) -> Vec<Vec<u8>> {
    const CODES: &[&str] = &[
        "0", "1", "2", "3", "4", "5", "7", "8", "9", "21", "22", "24", "30", "37", "39", "40",
        "49", "53", "59", "90", "97", "100", "107", "256", "65535", "", "01",
    ];
    let mut rng = Xorshift(seed | 1);
    (0..n)
        .map(|_| {
            let mut s = String::from("\x1b[");
            // Items are plain codes or complete extended-colour forms. A colon joins two plain
            // codes only: a colon after a colour form would add an extra member to its group.
            let items = 1 + rng.below(6);
            let mut previous_plain = false;
            // At most 6 items of at most 5 parameters; libghostty keeps 24 (`csi-params-32`).
            for k in 0..items.min(4) {
                let colour = rng.below(8) == 0;
                if k > 0 {
                    let colon = previous_plain && !colour && rng.below(3) == 0;
                    s.push(if colon { ':' } else { ';' });
                }
                if colour {
                    let target = ["38", "48", "58"][rng.below(3)];
                    let value = rng.below(300);
                    match (rng.below(2) == 0, rng.below(2)) {
                        (false, 0) => s.push_str(&format!("{target};5;{value}")),
                        (false, _) => s.push_str(&format!(
                            "{target};2;{};{};{}",
                            rng.below(300),
                            rng.below(300),
                            rng.below(300)
                        )),
                        (true, 0) => s.push_str(&format!("{target}:5:{value}")),
                        (true, _) => s.push_str(&format!(
                            "{target}:2::{}:{}:{}",
                            rng.below(300),
                            rng.below(300),
                            rng.below(300)
                        )),
                    }
                } else {
                    s.push_str(CODES[rng.below(CODES.len())]);
                }
                previous_plain = !colour;
            }
            s.push_str("mx");
            s.into_bytes()
        })
        .collect()
}

/// `n` seeded OSC strings: a number from the decoded set, a payload over colour, link and URL
/// characters, ended by BEL or ST.
pub fn osc_random(n: usize, seed: u64) -> Vec<Vec<u8>> {
    const NUMBERS: &[&str] = &[
        "0", "2", "4", "7", "8", "9", "10", "11", "12", "104", "110", "111", "112", "133", "777",
    ];
    const ALPHABET: &[&str] = &[
        "0",
        "1",
        "4",
        "9",
        ";",
        ":",
        "/",
        "#",
        "r",
        "g",
        "b",
        "?",
        "=",
        "a",
        "f",
        "e",
        "rgb:",
        "red",
        "+",
        "-",
        " ",
        "\u{e9}",
        "\u{20ac}",
        "https://a/b",
        "notify",
        "id=",
        "k=s",
        "ff",
    ];
    let mut rng = Xorshift(seed | 1);
    (0..n)
        .map(|_| {
            let mut s = String::from("\x1b]");
            s.push_str(NUMBERS[rng.below(NUMBERS.len())]);
            s.push(';');
            for _ in 0..rng.below(14) {
                s.push_str(ALPHABET[rng.below(ALPHABET.len())]);
            }
            s.push_str(if rng.below(2) == 0 { "\x07" } else { "\x1b\\" });
            s.push('x');
            s.into_bytes()
        })
        .collect()
}

struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).unwrap_or(1)).unwrap_or(0)
    }
}

/// An OSC with a payload, ended by BEL or by ST, then `x` (the cell that carries a link).
fn osc_both(payload: &[u8], entry: Option<&'static str>, out: &mut Vec<Case>) {
    for (end, label) in [(&b"\x07"[..], "BEL"), (&b"\x1b\\"[..], "ST")] {
        let mut bytes = b"\x1b]".to_vec();
        bytes.extend_from_slice(payload);
        bytes.extend_from_slice(end);
        bytes.push(b'x');
        let shown = String::from_utf8_lossy(&payload[..payload.len().min(40)]).into_owned();
        out.push(Case {
            name: format!("OSC {shown} ({} bytes) {label}", payload.len()),
            bytes,
            entry,
        });
    }
}

fn many(payloads: &[&str], entry: Option<&'static str>, out: &mut Vec<Case>) {
    for p in payloads {
        osc_both(p.as_bytes(), entry, out);
    }
}

/// `prefix` followed by `n` bytes of `fill`.
fn long(prefix: &str, n: usize, fill: u8) -> Vec<u8> {
    let mut v = prefix.as_bytes().to_vec();
    v.extend(std::iter::repeat_n(fill, n));
    v
}

/// Every OSC shape the differential pins, with the entry each difference must fire.
pub fn osc_cases() -> Vec<Case> {
    let mut out = Vec::new();
    // titles
    many(
        &["0;t", "2;t", "0;", "2;", "0;caf\u{e9} \u{20ac}"],
        None,
        &mut out,
    );
    many(&["0", "2"], Some("osc-title-without-separator"), &mut out);
    // libghostty refuses an OSC string over its 2 KiB buffer while the engine's budgets are larger
    // (title 2048, pwd 4096, palette 6144, link 8192): those cases are a parser-level difference
    // (`string-budgets-refuse`) that the full-engine gate owns, so every length here stays under it.
    for n in [1024, 1025, 2047] {
        osc_both(&long("2;", n, b'a'), None, &mut out);
    }
    // a two-byte scalar straddling the 1024-byte cut: libghostty cuts the byte string and the
    // product's lossy conversion ends it in U+FFFD; the engine cuts at the scalar boundary
    let mut straddle = long("2;", 1023, b'a');
    straddle.extend_from_slice("\u{e9}tail".as_bytes());
    osc_both(&straddle, Some("osc-title-cut-inside-scalar"), &mut out);
    osc_both(b"2;a\x01b\x02c", None, &mut out);
    // pwd
    many(&["7;file:///tmp/a", "7;", "9;9;/tmp"], None, &mut out);
    osc_both(&long("7;", 2000, b'a'), None, &mut out);
    // notifications and progress
    many(
        &["9;hello", "9;a;b", "777;notify;T;B", "777;notify;;B"],
        None,
        &mut out,
    );
    many(
        &["9;", "777;notify;;"],
        Some("osc-notification-and-progress-refusals"),
        &mut out,
    );
    // `9;12` and `9;4;1;+5` are refused by the engine and shown by libghostty's own parser, but the
    // product's notification filter and progress reader drop them before the oracle subject, so no
    // difference is visible there.
    many(&["9;12", "9;4;1;+5"], None, &mut out);
    osc_both(
        &long("9;4;1;", 70, b'1'),
        Some("osc-notification-and-progress-refusals"),
        &mut out,
    );
    many(
        &[
            "9;4;1;x", "9;4;0", "9;4;1;50", "9;4;2;", "9;4;3", "9;4;4;10",
        ],
        None,
        &mut out,
    );
    // colours
    many(
        &[
            "4;1;rgb:ff/00/00",
            "4;1;#f00",
            "4;1;red",
            "4;300;red",
            "4;261;red",
            "104",
            "104;1",
            "104;300",
            "10;rgb:11/22/33",
            "11;#ffffff",
            "12;rgb:1/2/3",
            "110",
            "111",
            "112",
            "10;?",
            "10;rgb:1/2/3;rgb:4/5/6",
            "4;1;Dark Slate Gray",
            "4;1;gray50",
            "4;1;LightGoldenrod1",
            "4;1;nosuchcolour",
        ],
        None,
        &mut out,
    );
    let mut palette = b"4;".to_vec();
    while palette.len() < 2000 {
        palette.extend_from_slice(b"1;red;");
    }
    palette.truncate(2000);
    osc_both(&palette, None, &mut out);
    // A sign in a hex channel or an index is refused by the engine and, at this version, by
    // libghostty too: equal.
    many(
        &["4;1;rgb:+f/0/0", "4;+1;red", "10;rgb:+f/0/0"],
        None,
        &mut out,
    );
    // hyperlinks
    many(
        &[
            "8;;https://a/b",
            "8;id=1;https://a/b",
            "8;;",
            "8;a=b:id=2;uri",
            "8;id=7;",
        ],
        None,
        &mut out,
    );
    osc_both(&long("8;;https://", 2000, b'a'), None, &mut out);
    osc_both(
        &long("8;", 512, b'a')
            .iter()
            .copied()
            .chain(*b";u")
            .collect::<Vec<u8>>(),
        None,
        &mut out,
    );
    osc_both(
        &long("8;", 513, b'a')
            .iter()
            .copied()
            .chain(*b";u")
            .collect::<Vec<u8>>(),
        Some("osc-8-parameters-over-512"),
        &mut out,
    );
    osc_both(b"8;;https://a/\xff\xfe", None, &mut out);
    // prompts: no dump field, pinned for "no panic, no unexplained difference"
    many(
        &[
            "133;A",
            "133;A;k=s;redraw=0",
            "133;D;0",
            "133;D;x",
            "133;Z",
            "133;A;cl=line",
        ],
        None,
        &mut out,
    );
    // unknown and unsupported numbers
    many(
        &[
            "21;x",
            "22;x",
            "66;x",
            "99;x",
            "1337;File=x",
            "5;x",
            "105;x",
        ],
        None,
        &mut out,
    );
    out
}

/// Inputs from the Ghostty, Contour and vte parser tests whose result lies in the compared fields
/// (titles, pwd, colours, styles, links, events). Cases that depend on a parser-level difference
/// change cell contents or the cursor, which the overlay does not model: they wait for the
/// full-engine gate.
pub fn ported_cases() -> Vec<Case> {
    let mut out = Vec::new();
    let inputs: &[&[u8]] = &[
        // Ghostty Parser.zig: SGR with colons, semicolons and mixes
        b"\x1b[38:2:1:2:3mx",
        b"\x1b[38:2::1:2:3mx",
        b"\x1b[38;2;1;2;3mx",
        b"\x1b[48:5:9mx",
        b"\x1b[4:3mx",
        b"\x1b[4:0mx",
        b"\x1b[58:2::1:2:3;4:3mx",
        b"\x1b[1;4:3;38;5;196mx",
        // 24 parameters fit both parsers; libghostty's cap is 24 and the engine's 32
        // (`csi-params-32`, a parser-level difference for the full-engine gate).
        b"\x1b[1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24mx",
        // titles ended by BEL and by ST, split by a CAN
        b"\x1b]0;title\x07x",
        b"\x1b]2;title\x1b\\x",
        b"\x1b]2;cut\x18x",
        b"\x1b]2;cut\x1ax",
        // OSC colour edge cases
        b"\x1b]112\x07x",
        b"\x1b]104\x07x",
        b"\x1b]105\x07x",
        b"\x1b]4;0;rgb:00/00/00;1;rgb:ff/ff/ff\x07x",
        // hyperlinks
        b"\x1b]8;;http://example.com\x1b\\x\x1b]8;;\x1b\\",
        b"\x1b]8;id=a;http://example.com\x07x",
        // A string cut by CSI is a parser-level difference (`strings-end-only-with-st-or-bel`,
        // libghostty ends the string at the ESC): it waits for the full-engine gate.
        // C1 scalar inside a title
        b"\x1b]2;a\xc2\x9cb\x07x",
        // UTF-8 title and split scalars
        b"\x1b]2;\xe2\x82\xac\x07x",
    ];
    for bytes in inputs {
        out.push(Case {
            name: format!("ported {:?}", String::from_utf8_lossy(bytes)),
            bytes: bytes.to_vec(),
            entry: None,
        });
    }
    out
}
