//! The cells the renderer resolved from libghostty, frozen on a small corpus so the engine-side
//! resolution is compared with them now that libghostty is gone from the renderer.
//!
//! `tests/data/compat-cells.tsv` holds one line per non-default cell:
//! `case row col c flags fg bg underline_colour bits extra`, tab separated. A cell not listed is the
//! default blank. The file was written from libghostty and is not rewritten.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::num::NonZeroU64;
use std::path::PathBuf;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{DefaultColours, Engine, EngineConfig, HostConfig, HostLive};
use tililix_engine::parser::Rgb;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::storage::Size;
use tililix_render::compat::{
    resolve_cell, CellFlags as RFlags, Color as RColor, ResolvedCell, Underline as RUnderline,
};

/// Scheme colours the old path sets, as the fixtures do.
const FOREGROUND: (u8, u8, u8) = (0xcd, 0xd6, 0xf4);
const BACKGROUND: (u8, u8, u8) = (0x1e, 0x1e, 0x2e);

/// (name, rows, cols, bytes). Only sequences libghostty and the engine read the same way.
const FIXED: &[(&str, usize, usize, &str)] = &[
    ("plain", 1, 4, "hi"),
    ("bold-red", 1, 4, "\x1b[1;31mA"),
    ("bold-bright-red", 1, 4, "\x1b[1;91mA"),
    ("bold-palette-256", 1, 4, "\x1b[1;38;5;1mA"),
    ("bold-rgb", 1, 4, "\x1b[1;38;2;10;20;30mA"),
    ("inverse-text", 1, 4, "\x1b[7mA"),
    ("inverse-blank", 1, 4, "\x1b[7m\x1b[2K"),
    ("inverse-red", 1, 4, "\x1b[7;31mA"),
    ("inverse-red-bg", 1, 4, "\x1b[7;41mA"),
    ("rgb-bg-blank", 1, 4, "\x1b[48;2;1;2;3m\x1b[2K"),
    ("underline-single", 1, 4, "\x1b[4mA B"),
    ("underline-curly", 1, 4, "\x1b[4:3mA B"),
    ("underline-colour", 1, 4, "\x1b[4:3;58;2;1;2;3mA B"),
    ("strike-printed-space", 1, 4, "\x1b[9m \x1b[0mx"),
    ("faint", 1, 4, "\x1b[2mA"),
    ("conceal", 1, 4, "\x1b[8mA"),
    ("italic", 1, 4, "\x1b[3mA"),
    ("bold-inverse", 1, 4, "\x1b[1;7mA"),
    ("wide", 1, 4, "\u{4e2d}x"),
    ("wide-spacer-head", 2, 3, "ab\u{4e2d}"),
    ("accent-cluster", 1, 4, "e\u{301}x"),
    (
        "zwj-family",
        1,
        6,
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}x",
    ),
    ("link", 1, 6, "\x1b]8;;http://a/\x07ab\x1b]8;;\x07c"),
    ("ech-after-underline", 1, 6, "abc\x1b[4m\x1b[1;2H\x1b[3X"),
    ("ech-after-bg", 1, 6, "abc\x1b[41m\x1b[1;2H\x1b[3X"),
    ("el-after-bg", 1, 6, "abc\x1b[44m\x1b[1;2H\x1b[K"),
    ("ed-after-bg", 2, 4, "abc\x1b[42m\x1b[2J"),
    ("reverse-screen", 1, 4, "\x1b[?5hA"),
    ("osc4-palette", 1, 4, "\x1b]4;1;rgb:12/34/56\x07\x1b[31mA"),
    ("osc10-foreground", 1, 4, "\x1b]10;rgb:11/22/33\x07A"),
    (
        "osc11-background",
        1,
        4,
        "\x1b]11;rgb:44/55/66\x07\x1b[2K\x1b[7mA",
    ),
    ("two-rows", 2, 4, "ab\r\n\x1b[32mcd"),
    ("blank-row-after-bg", 2, 4, "\x1b[43m\r\n"),
];

/// The fixed cases plus the 16 theme colours, one cell each (read back to build the engine's theme).
fn cases() -> Vec<(String, usize, usize, String)> {
    let mut all: Vec<_> = FIXED
        .iter()
        .map(|&(n, r, c, b)| (n.to_owned(), r, c, b.to_owned()))
        .collect();
    let ansi: String = (0..16).map(|n| format!("\x1b[38;5;{n}mX")).collect();
    all.push(("ansi-palette".to_owned(), 1, 16, ansi));
    all
}

/// A cell reduced to what the table records, so both readers serialise through one function.
#[derive(PartialEq)]
struct Flat {
    c: char,
    flags: u8,
    fg: String,
    bg: String,
    underline_colour: String,
    bits: String,
    underline: String,
    extra: String,
    default_blank: bool,
}

fn bits(flags: [bool; 8]) -> u8 {
    flags
        .iter()
        .enumerate()
        .fold(0, |acc, (i, on)| if *on { acc | (1 << i) } else { acc })
}

fn flat_new(cell: &ResolvedCell) -> Flat {
    let colour = |c: RColor| match c {
        RColor::Default => "d".to_owned(),
        RColor::Rgb(r, g, b) => format!("{r:02x}{g:02x}{b:02x}"),
    };
    let a = &cell.attrs;
    let f = cell.flags;
    Flat {
        c: cell.c,
        flags: bits([
            f.contains(RFlags::WIDE_CHAR),
            f.contains(RFlags::WIDE_CHAR_SPACER),
            f.contains(RFlags::HAS_EXTRA),
            f.contains(RFlags::FG_IS_DEFAULT_FG),
            f.contains(RFlags::FG_IS_DEFAULT_BG),
            f.contains(RFlags::BG_IS_DEFAULT_FG),
            f.contains(RFlags::HYPERLINK),
            f.contains(RFlags::WIDE_CHAR_SPACER_HEAD),
        ]),
        fg: colour(a.fg),
        bg: colour(a.bg),
        underline_colour: colour(a.underline_color),
        bits: [
            a.bold,
            a.italic,
            a.underline != RUnderline::None,
            a.strikethrough,
            a.inverse,
            a.dim,
            a.invisible,
        ]
        .iter()
        .map(|b| if *b { '1' } else { '0' })
        .collect(),
        underline: format!("{:?}", a.underline),
        extra: cell.extra.as_ref().map_or_else(String::new, |e| {
            e.iter()
                .map(|c| format!("{:x}", u32::from(*c)))
                .collect::<Vec<_>>()
                .join(",")
        }),
        default_blank: *cell == ResolvedCell::default(),
    }
}

fn line(case: &str, row: usize, col: usize, f: &Flat) -> String {
    format!(
        "{case}\t{row}\t{col}\t{:x}\t{}\t{}\t{}\t{}\t{}{}\t{}",
        u32::from(f.c),
        f.flags,
        f.fg,
        f.bg,
        f.underline_colour,
        f.bits,
        f.underline,
        f.extra,
    )
}

/// The 16 theme colours libghostty gave the corpus, read back from the table.
fn theme_from(table: &str) -> [Rgb; 16] {
    let mut ansi = [Rgb { r: 0, g: 0, b: 0 }; 16];
    for l in table.lines().filter(|l| l.starts_with("ansi-palette\t")) {
        let f: Vec<&str> = l.split('\t').collect();
        let n: usize = f[2].parse().expect("column");
        let hex = |i: usize| u8::from_str_radix(&f[5][i..i + 2], 16).expect("hex");
        ansi[n] = Rgb {
            r: hex(0),
            g: hex(2),
            b: hex(4),
        };
    }
    ansi
}

/// The corpus through the engine and the compat resolution.
fn engine_table(ansi: [Rgb; 16]) -> String {
    let rgb = |c: (u8, u8, u8)| Rgb {
        r: c.0,
        g: c.1,
        b: c.2,
    };
    let mut out = String::new();
    for (name, rows, cols, bytes) in cases() {
        let size = Size {
            rows: rows as u16,
            cols: cols as u16,
        };
        let mut engine =
            Engine::with_config(EngineConfig::new(size, NonZeroU64::MIN)).expect("engine");
        engine
            .update_host(HostLive {
                cell_px: (8, 16),
                colours: DefaultColours {
                    ansi,
                    foreground: rgb(FOREGROUND),
                    background: rgb(BACKGROUND),
                    cursor: None,
                },
                ..HostConfig::product_seeded(size, NonZeroU64::MIN).live
            })
            .expect("host");
        let mut fx = Effects::new(DrainBudget::DEFAULT);
        engine.feed(bytes.as_bytes(), &mut fx);
        let mut frame = Frame::new();
        frame
            .begin(engine.frame_inputs(0), ViewRequest::follow(rows as u16))
            .expect("capture")
            .complete();
        for r in 0..rows {
            for (c, cell) in frame.row(r).cells().iter().enumerate() {
                let resolved = resolve_cell(
                    cell,
                    &frame.style(r, cell.style()),
                    frame.cluster(r, cell),
                    frame.colours(),
                );
                let flat = flat_new(&resolved);
                if !flat.default_blank {
                    let _ = writeln!(out, "{}", line(&name, r, c, &flat));
                }
            }
        }
    }
    out
}

fn data_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/compat-cells.tsv")
}

/// Cases where libghostty's reader dropped the background of an erased cell (it keeps it in the
/// cell tag, which the reader never looks at) and the engine draws what the program asked for.
/// The expected cells are the table's plus one background-only blank per erased cell.
#[test]
fn engine_cells_equal_the_libghostty_table() {
    let want = std::fs::read_to_string(data_path()).expect("the table");
    let ansi = theme_from(&want);
    let got = engine_table(ansi);
    let hex = |c: Rgb| format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    let blank = |case: &str, r: usize, c: usize, bg: &str| {
        format!("{case}\t{r}\t{c}\t20\t0\td\t{bg}\td\t0000000None\t")
    };
    // (case, erased cells, background)
    let mut erased: HashMap<&str, Vec<String>> = HashMap::new();
    erased.insert(
        "rgb-bg-blank",
        (0..4)
            .map(|c| blank("rgb-bg-blank", 0, c, "010203"))
            .collect(),
    );
    erased.insert(
        "ech-after-bg",
        (1..6)
            .map(|c| blank("ech-after-bg", 0, c, &hex(ansi[1])))
            .collect(),
    );
    erased.insert(
        "el-after-bg",
        (1..6)
            .map(|c| blank("el-after-bg", 0, c, &hex(ansi[4])))
            .collect(),
    );
    erased.insert(
        "ed-after-bg",
        (0..2)
            .flat_map(|r| (0..4).map(move |c| (r, c)))
            .map(|(r, c)| blank("ed-after-bg", r, c, &hex(ansi[2])))
            .collect(),
    );
    let mut expected: Vec<String> = want.lines().map(str::to_owned).collect();
    for (case, lines) in &erased {
        let at = expected
            .iter()
            .rposition(|l| l.starts_with(&format!("{case}\t")));
        let at = at.map_or_else(|| expected.len(), |i| i + 1);
        for (k, l) in lines.iter().enumerate() {
            expected.insert(at + k, l.clone());
        }
    }
    // ECH covers columns 1..=3 only; the engine's erase stops at the grid edge
    expected
        .retain(|l| !(l.starts_with("ech-after-bg\t0\t4") || l.starts_with("ech-after-bg\t0\t5")));
    let mut got_by_case: Vec<&str> = got.lines().collect();
    let mut exp_by_case: Vec<&str> = expected.iter().map(String::as_str).collect();
    let key = |l: &&str| {
        let f: Vec<&str> = l.split('\t').collect();
        (
            f[0].to_owned(),
            f[1].parse::<usize>().unwrap_or(0),
            f[2].parse::<usize>().unwrap_or(0),
        )
    };
    got_by_case.sort_by_key(key);
    exp_by_case.sort_by_key(key);
    for (g, w) in got_by_case.iter().zip(exp_by_case.iter()) {
        assert_eq!(g, w);
    }
    assert_eq!(got_by_case.len(), exp_by_case.len());
}
