//! Generic L2 probes. Everything is asked through the reply path (DECRQM, DECRQSS, CPR, `CSI ? u`)
//! or read back as cells, so the same code probes the oracle and the engine.

use crate::dump::{ModeProbe, ProbeDump, ScreenProbe};
use crate::subject::Subject;
use crate::types::Level;

/// The 43 modes libghostty-vt knows, `(number, ansi)`: 4 ANSI then 39 DEC.
pub const MODES: [(u16, bool); 43] = [
    (2, true),
    (4, true),
    (12, true),
    (20, true),
    (1, false),
    (3, false),
    (4, false),
    (5, false),
    (6, false),
    (7, false),
    (8, false),
    (9, false),
    (12, false),
    (25, false),
    (40, false),
    (45, false),
    (47, false),
    (66, false),
    (67, false),
    (69, false),
    (1000, false),
    (1002, false),
    (1003, false),
    (1004, false),
    (1005, false),
    (1006, false),
    (1007, false),
    (1015, false),
    (1016, false),
    (1035, false),
    (1036, false),
    (1039, false),
    (1045, false),
    (1047, false),
    (1048, false),
    (1049, false),
    (2004, false),
    (2026, false),
    (2027, false),
    (2031, false),
    (2033, false),
    (2048, false),
    (5522, false),
];

/// Feeds `query` and returns the replies it produced.
fn ask<S: Subject>(s: &mut S, query: &[u8]) -> Vec<Vec<u8>> {
    let _ = s.replies();
    s.feed(query);
    s.replies()
}

/// The first number list of a reply shaped `prefix  n;n;... suffix`.
fn numbers(reply: &[u8], prefix: &[u8], suffix: &[u8]) -> Option<Vec<u32>> {
    let body = reply.strip_prefix(prefix)?.strip_suffix(suffix)?;
    std::str::from_utf8(body)
        .ok()?
        .split(';')
        .map(|n| n.parse().ok())
        .collect()
}

fn decrqm<S: Subject>(s: &mut S, number: u16, ansi: bool) -> Option<u8> {
    let (query, prefix) = if ansi {
        (format!("\x1b[{number}$p"), format!("\x1b[{number};"))
    } else {
        (format!("\x1b[?{number}$p"), format!("\x1b[?{number};"))
    };
    let replies = ask(s, query.as_bytes());
    replies.iter().find_map(|r| {
        let ps = r.strip_prefix(prefix.as_bytes())?.strip_suffix(b"$y")?;
        std::str::from_utf8(ps).ok()?.parse().ok()
    })
}

/// The raw reply to DECRQSS for `setting` (`r`, `s`, `m`, ` q`).
fn decrqss<S: Subject>(s: &mut S, setting: &[u8]) -> Option<Vec<u8>> {
    let mut query = b"\x1bP$q".to_vec();
    query.extend_from_slice(setting);
    query.extend_from_slice(b"\x1b\\");
    ask(s, &query).into_iter().find(|r| r.starts_with(b"\x1bP"))
}

/// The cursor as a 0-based `(row, col)` from a CPR.
fn cpr<S: Subject>(s: &mut S) -> Option<(u16, u16)> {
    let replies = ask(s, b"\x1b[6n");
    replies.iter().find_map(|r| {
        let n = numbers(r, b"\x1b[", b"R")?;
        let [row, col] = n[..] else { return None };
        Some((
            u16::try_from(row).ok()?.saturating_sub(1),
            u16::try_from(col).ok()?.saturating_sub(1),
        ))
    })
}

fn kitty_flags<S: Subject>(s: &mut S) -> Option<u32> {
    ask(s, b"\x1b[?u")
        .iter()
        .find_map(|r| numbers(r, b"\x1b[?", b"u")?.first().copied())
}

fn reset_origin<S: Subject>(s: &mut S) {
    s.feed(b"\x1b[?6l\x1b[?69l");
}

/// What `q` prints through the current GL, then G0, G1, G2 and G3.
fn charsets<S: Subject>(s: &mut S) -> String {
    reset_origin(s);
    s.feed(b"\x1b[2J\x1b[H");
    let mut out = String::new();
    for select in [&b""[..], b"\x0f", b"\x0e", b"\x1bn", b"\x1bo"] {
        s.feed(select);
        s.feed(b"\x1b[Hq");
        let row = s
            .read_state(Level::L0)
            .screen
            .first()
            .map(|r| r.text.clone())
            .unwrap_or_default();
        out.push(row.chars().next().unwrap_or('?'));
    }
    out
}

fn screen_probe<S: Subject>(s: &mut S) -> ScreenProbe {
    let pen = decrqss(s, b"m");
    let kitty = kitty_flags(s);
    let charsets = charsets(s);
    s.feed(b"\x1b8");
    let saved_cursor = cpr(s);
    ScreenProbe {
        pen,
        saved_cursor,
        charsets,
        kitty_flags: kitty,
        cells: Vec::new(),
    }
}

/// Tab stops: 0-based columns, the last column excluded (a stop there looks like none).
fn tabs<S: Subject>(s: &mut S) -> Vec<u16> {
    reset_origin(s);
    s.feed(b"\x1b[1G");
    let last = s.size().cols.saturating_sub(1);
    let (mut previous, mut out) = (0u16, Vec::new());
    loop {
        s.feed(b"\t");
        let Some((_, col)) = cpr(s) else { break };
        if col <= previous || col >= last {
            break;
        }
        out.push(col);
        previous = col;
    }
    out
}

/// Reads every probe from `s`, which must be a disposable instance replayed to the checkpoint.
pub fn run<S: Subject>(s: &mut S) -> ProbeDump {
    let modes = MODES
        .iter()
        .map(|&(number, ansi)| ModeProbe {
            number,
            ansi,
            state: decrqm(s, number, ansi),
        })
        .collect();
    let top_bottom = decrqss(s, b"r");
    let left_right = decrqss(s, b"s");
    let cursor_style = decrqss(s, b" q");
    let active = screen_probe(s);
    let tabs = tabs(s);
    let on_alternate = s.read_state(Level::L0).screen_key == "Alternate";
    s.feed(if on_alternate {
        b"\x1b[?47l"
    } else {
        b"\x1b[?47h"
    });
    let cells = s.read_state(Level::L1).screen;
    let mut inactive = screen_probe(s);
    inactive.cells = cells;
    ProbeDump {
        modes,
        top_bottom,
        left_right,
        cursor_style,
        tabs,
        active,
        inactive,
    }
}
