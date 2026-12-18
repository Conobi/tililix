//! Input generators shared by the fuzz targets and the readers digest, so the digest runs what the targets run.
#![allow(dead_code)] // each test binary uses the generators of its own target only

pub const PRINTER_PIECES: &[&str] = &[
    "a",
    "hello",
    "世",
    "e\u{301}",
    "\u{2764}\u{FE0F}",
    "\u{1F468}\u{200D}\u{1F469}",
    "\r\n",
    "\x08",
    "\t",
    "\x1b[@",
    "\x1b[3@",
    "\x1b[P",
    "\x1b[65535P",
    "\x1b[X",
    "\x1b[65535X",
    "\x1b[K",
    "\x1b[1K",
    "\x1b[2K",
    "\x1b[J",
    "\x1b[1J",
    "\x1b[2J",
    "\x1b[L",
    "\x1b[65535L",
    "\x1b[M",
    "\x1b[S",
    "\x1b[65535T",
    "\x1b[b",
    "\x1b[65535b",
    "\x1b[4h",
    "\x1b[4l",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b[7m",
    "\x1b[44m",
    "\x1b[0m",
    "\x1b[3;5r",
    "\x1b[?69h",
    "\x1b[?69l",
    "\x1b[2;6s",
    "\x1b[2;3H",
    "\x1b[H",
    "\x1b[3A",
    "\x1b[3B",
    "\x1b[3C",
    "\x1b[3D",
    "\x1b[1\"q",
    "\x1b[0\"q",
    "\x1b[?2K",
    "\x1b[2'}",
    "\x1b[3'~",
    "\x1bM",
    "\x1bE",
    "\x1b6",
    "\x1b9",
    "\x1b(0",
    "\x1b(B",
    "\x0e",
    "\x0f",
    "\x1b7",
    "\x1b8",
    "\x1b[!p",
    "\x1b#8",
    "\x1b[?2027h",
];

/// Rows, columns and bytes of one printer fuzz input.
pub fn printer_input(data: &[u8]) -> (u16, u16, Vec<u8>) {
    let (rows, cols) = match data {
        [r, c, ..] => (1 + u16::from(*r % 8), 1 + u16::from(*c % 12)),
        _ => (2, 4),
    };
    let mut bytes = Vec::new();
    for pair in data.get(2..).unwrap_or_default().chunks(1) {
        let i = usize::from(pair[0]) % (PRINTER_PIECES.len() + 8);
        match PRINTER_PIECES.get(i) {
            Some(p) => bytes.extend_from_slice(p.as_bytes()),
            None => bytes.push(pair[0]),
        }
    }
    (rows, cols, bytes)
}

pub const SCREENS_PIECES: &[&str] = &[
    "a",
    "hello",
    "\r\n",
    "\t",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
    "\x1b[?1047h",
    "\x1b[?1047l",
    "\x1b7",
    "\x1b8",
    "\x1b[c",
    "\x1b[>c",
    "\x1b[=c",
    "\x1b[5n",
    "\x1b[6n",
    "\x1b[?6n",
    "\x1b[?25$p",
    "\x1b[4$p",
    "\x1bP$qm\x1b\\",
    "\x1bP$qr\x1b\\",
    "\x1bP$q q\x1b\\",
    "\x1bP$qs\x1b\\",
    "\x1bP+q544E\x1b\\",
    "\x1bP+q4142;4344\x1b\\",
    "\x1b[>0q",
    "\x05",
    "\x1b[18t",
    "\x1b[19t",
    "\x1b[14t",
    "\x1b[?u",
    "\x1b[>3u",
    "\x1b[<u",
    "\x1b[=1;2u",
    "\x1b[?996n",
    "\x1b[?998n",
    "\x1b[?2031h",
    "\x1b[?2033h",
    "\x1b[?2048h",
    "\x1b[?2048l",
    "\x1b[?40h",
    "\x1b[?3h",
    "\x1b[?3l",
    "\x1b]4;1;?\x07",
    "\x1b]4;2;rgb:1/2/3\x07",
    "\x1b]10;?\x07",
    "\x1b]11;rgb:01/02/03\x1b\\",
    "\x1b]12;?\x07",
    "\x1b]104\x07",
    "\x1b]110\x07",
    "\x1b]2;title\x07",
    "\x1b[22;0t",
    "\x1b[23;0t",
    "\x1b]7;file:///a\x07",
    "\x1b]8;;https://x.example/\x1b\\",
    "\x1b]8;;\x1b\\",
    "\x1b]133;A;redraw=1\x07",
    "\x1b]133;A;k=c\x07",
    "\x1b]133;B\x07",
    "\x1b]133;C\x07",
    "\x1b]133;D;0\x07",
    "\x1b]133;L\x07",
    "\x1bc",
    "\x1b[!p",
    "\x1b[2J",
    "\x1b[3;5r",
    "\x1b[?69h",
    "\x1b[2;6s",
    "\x1b[3g",
    "\x1bH",
];

/// Splits the input into a program and a resize schedule: every byte whose high bit is set becomes a resize.
pub fn screens_input(data: &[u8]) -> (u16, u16, Vec<Step>) {
    let (rows, cols) = match data {
        [r, c, ..] => (1 + u16::from(*r % 8), 1 + u16::from(*c % 12)),
        _ => (2, 4),
    };
    let mut steps = Vec::new();
    let mut iter = data.get(2..).unwrap_or_default().iter();
    while let Some(&b) = iter.next() {
        if b & 0x80 != 0 {
            let r = 1 + u16::from(iter.next().copied().unwrap_or(2) % 9);
            let c = 1 + u16::from(iter.next().copied().unwrap_or(4) % 14);
            steps.push(Step::Resize(r, c));
        } else if let Some(p) = SCREENS_PIECES.get(usize::from(b) % (SCREENS_PIECES.len() + 4)) {
            steps.push(Step::Bytes(p.as_bytes().to_vec()));
        }
    }
    (rows, cols, steps)
}

/// One step of a screens fuzz program.
pub enum Step {
    Bytes(Vec<u8>),
    Resize(u16, u16),
}

/// One token: a kind byte and a payload that shapes it.
pub type Token = (u8, Vec<u8>);

/// Tokens to bytes: text, CSI (final from a small set), OSC with the interesting numbers, OSC 52
/// reads and writes, DCS, APC, mode 2026, RIS, interrupts (CAN, SUB, ESC, a C1 scalar) and raw bytes.
pub fn bytes_of(tokens: &[Token]) -> Vec<u8> {
    const FINALS: &[u8] = b"mHJKcnhltqrsu@ABCDLMPSTX";
    const OSCS: &[&str] = &[
        "0", "2", "4", "7", "8", "9", "10", "11", "12", "52", "104", "133", "777", "1337", "5522",
    ];
    let mut out = Vec::new();
    for (kind, p) in tokens {
        let tail = |n: usize| {
            p.iter()
                .skip(n)
                .copied()
                .filter(|b| *b != 0x1b)
                .collect::<Vec<u8>>()
        };
        let first = usize::from(p.first().copied().unwrap_or(0));
        match kind % 12 {
            0 => out.extend(tail(0).into_iter().filter(|b| (0x20..0x7f).contains(b))),
            1 => {
                out.extend_from_slice(b"\x1b[");
                for b in tail(1).iter().take(24) {
                    out.push(b"0123456789;:?>"[usize::from(*b) % 14]);
                }
                out.push(FINALS[first % FINALS.len()]);
            }
            2 => {
                out.extend_from_slice(b"\x1b]");
                out.extend_from_slice(OSCS[first % OSCS.len()].as_bytes());
                out.push(b';');
                out.extend(tail(1).into_iter().take(64));
                out.extend_from_slice(if p.len() % 2 == 0 { b"\x07" } else { b"\x1b\\" });
            }
            3 => out.extend_from_slice(b"\x1b]52;c;?\x07"),
            4 => out.extend_from_slice(b"\x1b]52;c;aGk=\x07"),
            5 => {
                out.extend_from_slice(b"\x1bP$q");
                out.extend(tail(0).into_iter().take(8));
                out.extend_from_slice(b"\x1b\\");
            }
            6 => {
                out.extend_from_slice(b"\x1b_Ga=q,i=1;");
                out.extend(tail(0).into_iter().take(64));
                out.extend_from_slice(b"\x1b\\");
            }
            7 => out.extend_from_slice(if first % 2 == 0 {
                b"\x1b[?2026h"
            } else {
                b"\x1b[?2026l"
            }),
            8 => out.extend_from_slice(b"\x1bc"),
            9 => out.extend_from_slice(
                [&b"\x18"[..], b"\x1a", b"\x1b", b"\xC2\x9B", b"\x9B"][first % 5],
            ),
            10 => out.extend_from_slice(b"\x1b[c"),
            _ => out.extend(&tail(0)),
        }
    }
    out
}
