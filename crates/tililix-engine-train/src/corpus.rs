//! The training input: the shapes of everyday terminal output, not its content.
//!
//! Deterministic (a fixed seed per section, no clock, no environment), so two runs of one
//! build record the same counts. The optimiser weighs code by how often this input runs it:
//! a shape missing here is compiled as if it were rare.

/// Bytes per section; every shape weighs about the same in the profile.
const SECTION: usize = 768 << 10;

const WORDS: &[&str] = &[
    "the", "file", "row", "grid", "state", "update", "return", "error", "result", "width",
    "cursor", "line", "parser", "tests", "value", "engine", "print", "check", "before", "again",
];
const ACCENTED: &[&str] = &[
    "été",
    "déjà",
    "très",
    "après",
    "fenêtre",
    "où",
    "français",
    "garçon",
    "cœur",
    "être",
    "über",
    "müssen",
    "größer",
    "Straße",
    "schön",
    "Änderung",
    "año",
    "señal",
    "le",
    "und",
];
const EMOJI: &[&str] = &[
    "😀",
    "🚀",
    "✅",
    "❌",
    "⚠️",
    "📦",
    "👍🏽",
    "👩‍💻",
    "👨‍👩‍👧‍👦",
    "🏳️‍🌈",
    "🇫🇷",
    "🇯🇵",
    "1️⃣",
    "❤️",
    "e\u{301}",
    "a\u{308}\u{301}",
    "क्षि",
    "ที่",
    "한\u{11a8}",
];

/// SplitMix64: enough spread for text, and the same everywhere.
struct Rng(u64);

impl Rng {
    /// A number in `0..n`; `n` must not be zero.
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn pick<'a>(&mut self, pool: &[&'a str]) -> &'a str {
        pool[self.below(pool.len())]
    }

    /// Words of `pool` separated by spaces, at least `min + below(spread)` characters.
    fn text(&mut self, pool: &[&str], min: usize, spread: usize) -> String {
        let len = min + self.below(spread);
        let mut s = String::new();
        while s.chars().count() < len {
            s.push_str(self.pick(pool));
            s.push(' ');
        }
        s
    }

    /// `len` characters of `first..first + span`, all of which must be scalar values.
    fn script(&mut self, first: u32, span: usize, len: usize) -> String {
        (0..len)
            .filter_map(|_| char::from_u32(first + self.below(span) as u32))
            .collect()
    }

    /// `min + below(spread)` printable ASCII bytes.
    fn ascii(&mut self, min: usize, spread: usize) -> String {
        let len = min + self.below(spread);
        (0..len)
            .map(|_| char::from(b' ' + self.below(95) as u8))
            .collect()
    }
}

/// A generator of one shape: appends the next few lines or one frame.
type Shape = fn(&mut Rng, &mut String);

const SHAPES: &[Shape] = &[
    listing,
    source_256,
    source_rgb,
    diff,
    logs,
    long_lines,
    dense_sgr,
    positioned,
    tui,
    monitor,
    editor,
    scroll_region,
    boxes_and_trees,
    accented,
    cjk,
    clusters,
];

/// One input per shape, each meant for a terminal of its own.
pub fn sections() -> impl Iterator<Item = Vec<u8>> {
    SHAPES.iter().enumerate().map(|(seed, shape)| {
        let mut rng = Rng(seed as u64);
        let mut out = String::with_capacity(SECTION + 8192);
        while out.len() < SECTION {
            shape(&mut rng, &mut out);
        }
        out.into_bytes()
    })
}

/// `ls -l` and `eza`: many short coloured fields per line.
fn listing(r: &mut Rng, out: &mut String) {
    for c in "drwxr-xr-x".chars() {
        out.push_str(&format!("\x1b[38;5;{}m{c}\x1b[39m", 1 + r.below(7)));
    }
    let name = r.pick(WORDS);
    out.push_str(&format!(
        " \x1b[1;3{}mroot\x1b[0m {:>5}k \x1b[34m12 May {:02}:{:02}\x1b[0m \x1b[38;5;4m\x1b[1m{name}_{}\x1b[0m\r\n",
        r.below(8),
        r.below(999),
        r.below(24),
        r.below(60),
        r.below(100),
    ));
    if r.below(12) == 0 {
        out.push_str(&format!(
            "\r\n./{name}/{}:\r\ntotal {}\r\n",
            r.pick(WORDS),
            r.below(999)
        ));
    }
}

/// A highlighted source line whose every token sets and resets `colour`.
fn source(r: &mut Rng, out: &mut String, colour: fn(&mut Rng) -> String) {
    let mut col = 4 * r.below(4);
    out.push_str(&format!(
        "\x1b[38;5;238m{:>4} \x1b[0m{:col$}",
        r.below(2000),
        ""
    ));
    while col < 30 + r.below(60) {
        let token = match r.below(4) {
            0 => r.pick(&["(", ")", "::", ";", ",", "=", "->", "{", "}", "&"]),
            _ => r.pick(WORDS),
        };
        out.push_str(&format!("\x1b[{}m{token}\x1b[0m ", colour(r)));
        col += token.len() + 1;
    }
    out.push_str("\r\n");
}

fn source_256(r: &mut Rng, out: &mut String) {
    source(r, out, |r| format!("38;5;{}", r.below(256)));
}

fn source_rgb(r: &mut Rng, out: &mut String) {
    source(r, out, |r| {
        format!(
            "38;2;{};{};{}",
            r.below(8) * 36,
            r.below(8) * 36,
            r.below(256)
        )
    });
}

/// `git log -p` through a pager: mostly plain text, a colour per changed line.
fn diff(r: &mut Rng, out: &mut String) {
    out.push_str(&format!(
        "\x1b[33mcommit {:016x}\x1b[m\r\n\r\n",
        r.below(usize::MAX)
    ));
    for _ in 0..r.below(4) {
        out.push_str(&format!("    {}\r\n", r.text(WORDS, 40, 30)));
    }
    out.push_str(&format!(
        "\x1b[1mdiff --git a/{0}.rs b/{0}.rs\x1b[m\r\n\x1b[36m@@ -1,9 +1,9 @@\x1b[m\r\n",
        r.pick(WORDS)
    ));
    for _ in 0..6 + r.below(30) {
        let text = r.text(WORDS, 0, 70);
        match r.below(5) {
            0 => out.push_str(&format!("\x1b[32m+\t{text}\x1b[m\r\n")),
            1 => out.push_str(&format!("\x1b[31m-\t{text}\x1b[m\r\n")),
            _ => out.push_str(&format!(" \t{text}\r\n")),
        }
    }
}

/// Test runners and service logs: plain ASCII with the odd coloured verdict.
fn logs(r: &mut Rng, out: &mut String) {
    let (a, b) = (r.pick(WORDS), r.pick(WORDS));
    match r.below(4) {
        0 => out.push_str(&format!(
            "test {a}::{b}::{} ... \x1b[32mok\x1b[0m\r\n",
            r.text(WORDS, 20, 1).replace(' ', "_")
        )),
        1 => out.push_str(&format!(
            "2026-01-01T12:00:{:02}Z INFO {a}: {}\r\n",
            r.below(60),
            r.text(WORDS, 30, 40)
        )),
        2 => out.push_str(&format!(
            "\x1b[1m\x1b[32m   Compiling\x1b[0m {a}-{b} v0.{}.{}\r\n",
            r.below(30),
            r.below(30)
        )),
        _ => out.push_str(&format!("note: {}\r\n\r\n", r.text(WORDS, 10, 60))),
    }
}

/// Lines far wider than the screen: minified files, encoded blobs.
fn long_lines(r: &mut Rng, out: &mut String) {
    let line = if r.below(2) == 0 {
        r.ascii(80, 1500)
    } else {
        r.text(WORDS, 80, 1500)
    };
    out.push_str(&line);
    out.push_str("\r\n");
}

/// Attributes changing every few characters, in every form SGR takes.
fn dense_sgr(r: &mut Rng, out: &mut String) {
    for _ in 0..8 {
        let n = r.below(256);
        let params = match r.below(10) {
            0 => "0".to_string(),
            1 => r
                .pick(&["1", "2", "3", "4", "7", "9", "22", "24", "27", "4:3", "53"])
                .to_string(),
            2 => format!("{}", 30 + r.below(8)),
            3 => format!("{}", 90 + r.below(8)),
            4 => format!("38;5;{n}"),
            5 => format!("48;5;{n}"),
            6 => format!("48;2;{n};{};{}", r.below(256), r.below(256)),
            7 => format!("38:2::{n}:{n}:{n}"),
            8 => format!("1;3{};4{}", r.below(8), r.below(8)),
            _ => String::new(),
        };
        out.push_str(&format!("\x1b[{params}m{}", r.ascii(1, 8)));
    }
    out.push_str("\r\n");
}

/// Full-screen programs that jump about: cursor moves, erases, inserts and deletes.
fn positioned(r: &mut Rng, out: &mut String) {
    out.push_str(&format!(
        "\x1b[{};{}H{}",
        1 + r.below(24),
        1 + r.below(80),
        r.ascii(1, 4)
    ));
    let n = 1 + r.below(4);
    match r.below(24) {
        0 => out.push_str("\x1b[K"),
        1 => out.push_str(&format!("\x1b[{n}X")),
        2 => out.push_str(&format!("\x1b[{n}P")),
        3 => out.push_str(&format!("\x1b[{n}@")),
        4 => out.push_str(&format!("\x1b[{n}C\x1b[{n}D\x1b[{n}B\x1b[{n}A")),
        5 => out.push_str(&format!("\x1b[{n}G\x1b[{n}d")),
        6 => out.push_str("\x1b7\x08\x08\x1b8"),
        7 if n == 1 => out.push_str("\x1b[2J\x1b[H"),
        _ => {}
    }
}

/// An assistant or progress TUI: a block redrawn in place with line erases.
fn tui(r: &mut Rng, out: &mut String) {
    let rows = 4 + r.below(10);
    let edge = "─".repeat(76);
    out.push_str(&format!(
        "\x1b[?2026h\x1b[?25l\x1b[2K\x1b[38;5;244m╭{edge}╮\x1b[0m\r\n"
    ));
    for _ in 0..rows {
        let mark = r.pick(&["●", "•", "└─", "✻", "⠋", "⠙", "⏵⏵", "↓", "…", "✔"]);
        out.push_str(&format!("\x1b[2K\x1b[38;5;244m│\x1b[0m {mark} \x1b[1m{}\x1b[22m\x1b[79G\x1b[38;5;244m│\x1b[0m\r\n", r.text(WORDS, 20, 45)));
    }
    out.push_str(&format!(
        "\x1b[2K╰{edge}╯\r\n\x1b[2m  {} · {} tokens\x1b[0m\r\n\x1b[0J",
        r.pick(WORDS),
        r.below(9999)
    ));
    if r.below(6) != 0 {
        out.push_str(&format!("\x1b[{}A\r", rows + 3));
    }
    out.push_str("\x1b[?25h\x1b[?2026l");
}

/// A process monitor: meters and table cells rewritten by address, charset resets between.
fn monitor(r: &mut Rng, out: &mut String) {
    let row = 1 + r.below(24);
    if row < 5 {
        let bars = "|".repeat(r.below(40));
        out.push_str(&format!("\x1b[{row};3H\x1b[36mCPU\x1b[39m\x1b(B\x1b[0;1m[\x1b(B\x1b[m\x1b[32m{bars:<40}\x1b[1m\x1b[90m{:>5}.{}%\x1b[39m]\x1b(B\x1b[m", r.below(100), r.below(10)));
    } else {
        out.push_str(&format!("\x1b[{row};1H\x1b[30m\x1b[4{}m{:>7} user  20   0 \x1b[39;49m\x1b(B\x1b[m{:>6}M \x1b[36m{:>5}.{}\x1b[39m {}\x1b[K", r.below(8), r.below(99999), r.below(9999), r.below(100), r.below(10), r.text(WORDS, 0, 40)));
    }
}

/// An editor on the alternate screen: line numbers, scrolling by region, a status line.
fn editor(r: &mut Rng, out: &mut String) {
    out.push_str(&format!("\x1b[?1049h\x1b]0;{}.rs\x07\x1b[H", r.pick(WORDS)));
    for row in 1..24 {
        out.push_str(&format!(
            "\x1b[{row};1H\x1b[93m{:>4} \x1b[m\x1b[38;5;224m{}\x1b[m \x1b[1m\x1b[96m{}\x1b[m\x1b[K",
            row + r.below(500),
            r.text(WORDS, 0, 60),
            r.pick(WORDS)
        ));
    }
    for _ in 0..r.below(12) {
        let op = r.pick(&["\x1b[S", "\x1b[T", "\x1b[2;1H\x1b[L", "\x1b[2;1H\x1b[M"]);
        out.push_str(&format!(
            "\x1b[1;23r{op}\x1b[r\x1b[{};1H{}\x1b[K\x1b[24;1H\x1b[7m {} \x1b[0m",
            1 + r.below(23),
            r.text(WORDS, 0, 70),
            r.pick(WORDS)
        ));
    }
    out.push_str("\x1b[?1049l");
}

/// A scroll region driven from inside: package managers, multiplexer panes.
fn scroll_region(r: &mut Rng, out: &mut String) {
    let top = 1 + r.below(10);
    let bottom = top + 3 + r.below(10);
    out.push_str(&format!("\x1b[{top};{bottom}r\x1b[{bottom};1H"));
    for _ in 0..r.below(30) {
        match r.below(12) {
            0 => out.push_str("\x1b[3S"),
            1 => out.push_str(&format!("\x1b[{top};1H\x1bM\x1bM\x1b[{bottom};1H")),
            2 => out.push_str("\x1bD"),
            _ => out.push_str(&format!("\r\n{}", r.text(WORDS, 0, 70))),
        }
    }
    out.push_str("\x1b[r");
}

/// `tree`, tables and box drawing that scrolls into history.
fn boxes_and_trees(r: &mut Rng, out: &mut String) {
    let depth = r.below(5);
    out.push_str(&"│\u{a0}\u{a0} ".repeat(depth));
    out.push_str(r.pick(&["├── ", "└── "]));
    out.push_str(&format!("\x1b[01;34m{}\x1b[0m\r\n", r.pick(WORDS)));
    if r.below(10) == 0 {
        let w = 10 + r.below(60);
        out.push_str(&format!(
            "┌{0}┬{0}┐\r\n│ {1}\t│\r\n└{0}┴{0}┘\r\n",
            "─".repeat(w / 2),
            r.pick(WORDS)
        ));
        out.push_str(&format!("{}{}\r\n", "█".repeat(w), "░▒▓".repeat(3)));
    }
}

/// Prose in Latin scripts beyond ASCII.
fn accented(r: &mut Rng, out: &mut String) {
    out.push_str(&r.text(ACCENTED, 40, 38));
    out.push_str("\r\n");
}

/// Japanese, Chinese and Korean, alone and mixed with ASCII as in message catalogues.
fn cjk(r: &mut Rng, out: &mut String) {
    let (first, span) = [(0x3041, 83), (0x30a1, 86), (0x4e00, 3000), (0xac00, 2000)][r.below(4)];
    if r.below(2) == 0 {
        out.push_str("msgstr \"     -l,--list           ");
    }
    for _ in 0..1 + r.below(6) {
        let len = 1 + r.below(12);
        out.push_str(&r.script(first, span, len));
        out.push_str(r.pick(&["、", "。", " ", "（", "）", " %s ", "", ""]));
    }
    out.push_str("\r\n");
}

/// Emoji, joined and modified sequences, and combining marks.
fn clusters(r: &mut Rng, out: &mut String) {
    for _ in 0..1 + r.below(20) {
        out.push_str(r.pick(EMOJI));
        if r.below(2) == 0 {
            out.push(' ');
            out.push_str(r.pick(WORDS));
        }
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_runs_generate_the_same_bytes_and_every_shape_fills_its_section() {
        let first: Vec<_> = sections().collect();
        assert_eq!(first.len(), SHAPES.len());
        assert!(first.iter().all(|s| s.len() >= SECTION));
        assert!(first == sections().collect::<Vec<_>>());
    }
}
