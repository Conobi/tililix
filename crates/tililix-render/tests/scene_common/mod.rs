//! Measured scenes shared by the frame-CPU tests: generates each scene from a fixed seed,
//! checks its SHA-256, builds terminals from it, refreshes their snapshots outside the timed region and times each renderer frame with
//! the calling thread's CPU clock.
//!
//! Included through `#[path]` by the Cairo and GL measurement tests and the back-to-back
//! comparison, so both renderers draw byte-identical snapshots. Wall time is read only to
//! enforce the 2-minute cap.

// Each including test crate uses a subset of the items.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tililix_render::clock::thread_cpu_time;
use tililix_render::types::FrameStats;
use tililix_vt::snapshot::{RenderHandle, Snapshot};
use tililix_vt::Terminal;

/// A measured scene; its bytes come from `scene_bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneId {
    Full200x50,
    Sgr200x50,
    Unicode200x50,
    OneDirtyRow,
    SourceCat,
    LsR,
    Flood4x,
    Kitty200x50,
}

/// Family and size in points at 96 dpi, scale 1, for every renderer under test.
pub const SCENE_FONT: (&str, f64) = ("Fira Code", 11.0);
/// Default frames of a scene's first replay left out of the percentiles; reported, never
/// hidden. A renderer may lower it through `SceneRenderer::frame_budget`.
pub const WARMUP_FRAMES: usize = 20;
/// Default frames measured after the warm-up; `Flood4x` draws one frame per 16 KiB slice,
/// 64 at most.
pub const MEASURED_FRAMES: usize = 200;

/// Wall-clock budget of one `run_scene` call; the only wall-clock reading in this module.
const SCENE_CAP: Duration = Duration::from_secs(120);
/// Bytes fed to each flood pane between two frames.
const FLOOD_SLICE: usize = 16 << 10;
/// Lines fed between two frames of the streamed scenes.
const STREAM_LINES_PER_FRAME: usize = 3;
/// History kept by every scene terminal, in lines.
const SCENE_SCROLLBACK: usize = 10_000;

/// One renderer under test. `frame` draws pane `pane` from `snap` and returns its counters
/// (Cairo: None). The runner times each call with thread CPU and sums the panes of a frame.
pub trait SceneRenderer {
    /// Printed in every report line.
    fn name(&self) -> &str;
    /// Called once per `run_scene`, before its first frame; panes are indexed `0..panes`.
    fn begin_scene(&mut self, panes: usize, rows: u16, cols: u16);
    /// The whole call is timed: do no setup here that a real frame would not do.
    fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats>;
    /// (warm-up, measured) frames per scene; `Flood4x` stops at the same total if its slices
    /// run out first. A renderer whose frames cost tens of ms lowers it so the eight scenes
    /// stay seconds long.
    fn frame_budget(&self) -> (usize, usize) {
        (WARMUP_FRAMES, MEASURED_FRAMES)
    }
}

/// One replay of one scene: per-frame CPU percentiles (the panes of a frame summed) and
/// the counters summed over the measured frames. Calling-thread CPU, never wall-clock.
#[derive(Debug, Clone)]
pub struct SceneReport {
    pub scene: SceneId,
    pub renderer: String,
    pub warmup: u32,
    pub frames: u32,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub max_ns: u64,
    pub stats: FrameStats,
}

impl SceneId {
    /// Name used in report lines and file names.
    fn name(self) -> &'static str {
        match self {
            Self::Full200x50 => "full_200x50",
            Self::Sgr200x50 => "sgr_200x50",
            Self::Unicode200x50 => "unicode_200x50",
            Self::OneDirtyRow => "one_dirty_row",
            Self::SourceCat => "source_cat",
            Self::LsR => "ls_r",
            Self::Flood4x => "flood_4x",
            Self::Kitty200x50 => "kitty_200x50",
        }
    }

    /// (panes, rows, cols) of the scene's terminals.
    fn layout(self) -> (usize, u16, u16) {
        match self {
            Self::Flood4x => (4, 40, 120),
            _ => (1, 50, 200),
        }
    }
}

/// Seed of every scene generator; a scene mixes in its own index.
const SEED: u64 = 0x7411_1715_5CE0_0002;
/// Columns and rows of the 200×50 screens.
const SCREEN_COLS: usize = 200;
const SCREEN_ROWS: usize = 50;
/// Home + erase display: every screen scene starts with it.
const CLEAR: &[u8] = b"\x1b[H\x1b[2J";
/// Size of the flood stream: 64 slices of 16 KiB.
const FLOOD_BYTES: usize = 1 << 20;

/// SplitMix64: a fixed-seed generator, so every run builds byte-identical scenes.
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(scene: u64) -> Self {
        Self(SEED ^ scene.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform enough in `0..n` for test data (`n` > 0).
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// Code-like words, ligature candidates included.
const WORDS: &[&str] = &[
    "fn",
    "render(&mut",
    "self,",
    "frame:",
    "&Frame)",
    "->",
    "Result<(),",
    "Error>",
    "{",
    "let",
    "x",
    "=",
    "y",
    "!=",
    "z;",
    "if",
    "a",
    "==>",
    "b",
    "||",
    "c",
    "&&",
    "d",
    "::",
    "new()",
    "=>",
    "0x1f",
    "<=",
    ">=",
    "//",
    "comment",
    "}",
    "www",
    "|>",
    "<!--",
    "-->",
    "snapshot",
    "rows",
    "cols",
    "glyph",
    "atlas",
    "Some(x)",
    "None",
    "Ok(())",
    "match",
    "impl",
    "pub",
    "struct",
];

/// (text, columns), widths counted high (a ZWJ family as 2 per emoji) so no line wraps.
const UNICODE_UNITS: &[(&str, usize)] = &[
    ("日本語の", 8),
    ("テキスト", 8),
    ("中文字符", 8),
    ("한국어", 6),
    ("e\u{301}", 1),
    ("a\u{308}o\u{302}", 2),
    ("\u{1F600}", 2),
    ("\u{1F44D}", 2),
    ("\u{2764}\u{FE0F}", 2),
    ("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", 6),
    ("\u{1F680}", 2),
    ("\u{2705}", 2),
    ("\u{1F525}", 2),
    ("\u{1F389}", 2),
    ("─┼─│", 4),
    ("╔═╗║╚═╝", 7),
    ("⠿⣿⡇⢸", 4),
    ("▀▄█▌▐", 5),
    ("αβγδ", 4),
    ("ascii->", 7),
];

/// Random units joined by spaces, stopping before the line would pass `cols` columns.
fn fill<'a>(rng: &mut SplitMix64, units: &[(&'a str, usize)], cols: usize) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut used = 0;
    loop {
        let &(text, width) = rng.pick(units);
        let cost = width + usize::from(!parts.is_empty());
        if used + cost > cols {
            return parts;
        }
        parts.push(text);
        used += cost;
    }
}

fn ascii_units() -> Vec<(&'static str, usize)> {
    WORDS.iter().map(|w| (*w, w.len())).collect()
}

/// Home + erase display, then exactly `SCREEN_ROWS` lines and no trailing newline: feeding it
/// again rewrites every row without scrolling.
fn screen(lines: Vec<String>) -> Vec<u8> {
    let mut out = CLEAR.to_vec();
    out.extend_from_slice(lines.join("\r\n").as_bytes());
    out
}

/// Code-like text; a quarter of the lines plain, the others green, bold or half magenta.
fn full_screen() -> Vec<u8> {
    let mut rng = SplitMix64::new(0);
    let units = ascii_units();
    let lines = (0..SCREEN_ROWS)
        .map(|_| {
            let words = fill(&mut rng, &units, SCREEN_COLS);
            let text = words.join(" ");
            match rng.below(4) {
                1 => format!("\x1b[32m{text}\x1b[0m"),
                2 => format!("\x1b[1m{text}\x1b[0m"),
                3 => {
                    let half = words.len() / 2;
                    format!(
                        "{} \x1b[1;35m{}\x1b[0m",
                        words[..half].join(" "),
                        words[half..].join(" ")
                    )
                }
                _ => text,
            }
        })
        .collect();
    screen(lines)
}

/// One SGR change per word: 256-colour, truecolour, backgrounds, bold, italic, underline, strike.
fn sgr_screen() -> Vec<u8> {
    let mut rng = SplitMix64::new(1);
    let units = ascii_units();
    let lines = (0..SCREEN_ROWS)
        .map(|_| {
            let words = fill(&mut rng, &units, SCREEN_COLS);
            words
                .iter()
                .map(|w| {
                    let c = rng.next();
                    let (r, g, b) = (c as u8, (c >> 8) as u8, (c >> 16) as u8);
                    let sgr = match rng.below(8) {
                        0 => format!("38;5;{r}"),
                        1 => format!("38;2;{r};{g};{b}"),
                        2 => format!("48;5;{g}"),
                        3 => format!("1;38;5;{b}"),
                        4 => "3".to_owned(),
                        5 => "4".to_owned(),
                        6 => "9".to_owned(),
                        _ => format!("1;3;4;48;2;{r};{g};{b}"),
                    };
                    format!("\x1b[{sgr}m{w}\x1b[0m")
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    screen(lines)
}

fn unicode_screen() -> Vec<u8> {
    let mut rng = SplitMix64::new(2);
    let lines = (0..SCREEN_ROWS)
        .map(|_| fill(&mut rng, UNICODE_UNITS, SCREEN_COLS).join(" "))
        .collect();
    screen(lines)
}

const IDENTS: &[&str] = &[
    "snapshot", "row", "col", "glyph", "atlas", "frame", "params", "cursor", "cells", "metrics",
    "font", "run", "cache", "key", "stats", "width", "height", "scale", "pane", "grid",
];
const TYPES: &[&str] = &[
    "usize",
    "u32",
    "f64",
    "Frame",
    "Glyph",
    "Vec<Cell>",
    "Option<u16>",
];

/// A Rust-like source file of `lines` lines, as `cat` prints it.
fn source_listing(lines: usize) -> Vec<u8> {
    let mut rng = SplitMix64::new(4);
    let mut out = String::new();
    for _ in 0..lines {
        let indent = "    ".repeat(rng.below(4));
        let a = rng.pick(IDENTS);
        let b = rng.pick(IDENTS);
        let t = rng.pick(TYPES);
        let n = rng.below(4096);
        let line = match rng.below(9) {
            0 => format!("pub fn {a}_{b}(&mut self, {b}: {t}) -> Result<{t}, Error> {{"),
            1 => format!("let {a} = self.{b}.get({n}).ok_or(Error::Missing)?;"),
            2 => format!("if {a} != {b} && {a} >= {n} || !{b}.is_empty() {{"),
            3 => format!("match {a} {{ Some(x) => x, None => return Err(Error::Empty) }}"),
            4 => "}".to_owned(),
            5 => format!("// {a} -> {b}: cached by {t}, see {a}_{b}"),
            6 => format!("{a}.push({b} as {t}); // 0x{n:04x}"),
            7 => format!("assert_eq!({a}.len(), {n}, \"{b} ==> {a}\");"),
            _ => String::new(),
        };
        out.push_str(&indent);
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out.into_bytes()
}

const NAME_PARTS: &[&str] = &[
    "snapshot", "render", "atlas", "shape", "font", "pane", "tab", "config", "theme", "glyph",
    "sprite", "frame", "bench", "cursor", "scroll",
];
const EXTENSIONS: &[&str] = &["rs", "toml", "md", "png", "glsl", "sh", "txt", "conf"];

/// An `ls -R -C -w 200 --color=always`-like listing: coloured directories and executables,
/// eight 24-column entries per row.
fn ls_listing(dirs: usize) -> Vec<u8> {
    let mut rng = SplitMix64::new(5);
    let mut out = String::new();
    for d in 0..dirs {
        out.push_str(&format!(
            "./crates/{}-{}/src/{}:\r\n",
            rng.pick(NAME_PARTS),
            d,
            rng.pick(NAME_PARTS)
        ));
        let entries = 5 + rng.below(36);
        for e in 0..entries {
            let name = format!("{}_{}", rng.pick(NAME_PARTS), rng.pick(NAME_PARTS));
            let (shown, width) = match rng.below(6) {
                0 => (format!("\x1b[01;34m{name}\x1b[0m"), name.len()),
                1 => {
                    let file = format!("{name}.sh");
                    (format!("\x1b[01;32m{file}\x1b[0m"), file.len())
                }
                _ => {
                    let file = format!("{name}.{}", rng.pick(EXTENSIONS));
                    let width = file.len();
                    (file, width)
                }
            };
            out.push_str(&shown);
            if e % 8 == 7 || e + 1 == entries {
                out.push_str("\r\n");
            } else {
                out.push_str(&" ".repeat(24usize.saturating_sub(width).max(1)));
            }
        }
        out.push_str("\r\n");
    }
    out.into_bytes()
}

const CRATES: &[&str] = &[
    "libc",
    "glib-sys",
    "gobject-sys",
    "pango",
    "cairo-rs",
    "serde",
    "toml",
    "regex",
    "tokio",
    "bitflags",
    "thiserror",
    "log",
    "memchr",
    "smallvec",
    "hashbrown",
    "tililix-vt",
];
const YES_LINE: &str =
    "y -> tililix flood: the quick brown fox jumps over the lazy dog != 0x1f => www <= >= ::";

/// Half `cargo build`-like output (bold green `Compiling`, yellow warnings with locations),
/// then `yes`-like identical lines, cut to exactly `FLOOD_BYTES`.
fn flood_stream() -> Vec<u8> {
    let mut rng = SplitMix64::new(6);
    let mut out = String::new();
    while out.len() < FLOOD_BYTES / 2 {
        let krate = rng.pick(CRATES);
        let (maj, min, patch) = (rng.below(3), rng.below(40), rng.below(20));
        out.push_str(&format!(
            "\x1b[1m\x1b[92m   Compiling\x1b[0m {krate} v{maj}.{min}.{patch}\r\n"
        ));
        if rng.below(5) == 0 {
            let id = rng.pick(IDENTS);
            out.push_str(&format!(
                "\x1b[1m\x1b[33mwarning\x1b[0m\x1b[1m: unused variable: `{id}`\x1b[0m\r\n\
                 \x1b[1m\x1b[94m  --> \x1b[0msrc/{}.rs:{}:{}\r\n",
                rng.pick(NAME_PARTS),
                1 + rng.below(900),
                1 + rng.below(80)
            ));
        }
    }
    while out.len() < FLOOD_BYTES {
        out.push_str(YES_LINE);
        out.push_str("\r\n");
    }
    let mut bytes = out.into_bytes();
    bytes.truncate(FLOOD_BYTES);
    bytes
}

/// Cell size in px given to the Kitty scene's terminal, which sizes its placements.
const KITTY_CELL_PX: (u32, u32) = (8, 16);
/// Side in px of each generated Kitty image.
const KITTY_IMAGE_PX: usize = 64;
/// Base64 bytes per transmission chunk (the protocol's limit for direct data).
const KITTY_CHUNK: usize = 4096;
/// (image id, z, row, col) of the three placements: below backgrounds, below text, above text.
const KITTY_PLACEMENTS: [(u32, i32, usize, usize); 3] =
    [(1, -1_073_741_825, 3, 10), (2, -1, 20, 80), (3, 1, 35, 140)];
/// Columns and rows each placement covers.
const KITTY_SPAN: (usize, usize) = (40, 12);

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 0x3F) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Transmits the three RGBA images once (`a=t`, quiet), each in base64 chunks of at most
/// `KITTY_CHUNK` bytes: a gradient with seeded noise and a varying alpha.
fn kitty_images() -> Vec<u8> {
    let mut rng = SplitMix64::new(7);
    let mut out = String::new();
    for (id, ..) in KITTY_PLACEMENTS {
        let mut pixels = Vec::with_capacity(KITTY_IMAGE_PX * KITTY_IMAGE_PX * 4);
        for y in 0..KITTY_IMAGE_PX {
            for x in 0..KITTY_IMAGE_PX {
                let noise = rng.next();
                pixels.extend_from_slice(&[
                    (x * 4) as u8 ^ (noise as u8 & 0x1F),
                    (y * 4) as u8,
                    (id as u8).wrapping_mul(80) ^ ((noise >> 8) as u8 & 0x1F),
                    0x80 | (noise >> 16) as u8,
                ]);
            }
        }
        let data = base64(&pixels);
        let chunks: Vec<&str> = data
            .as_bytes()
            .chunks(KITTY_CHUNK)
            .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
            .collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let more = u8::from(i + 1 < chunks.len());
            if i == 0 {
                out.push_str(&format!(
                    "\x1b_Ga=t,f=32,s={KITTY_IMAGE_PX},v={KITTY_IMAGE_PX},i={id},q=2,m={more};{chunk}\x1b\\"
                ));
            } else {
                out.push_str(&format!("\x1b_Gm={more};{chunk}\x1b\\"));
            }
        }
    }
    out.into_bytes()
}

/// One frame: home, 50 generated text rows written over the previous ones (no erase, so the
/// placements are kept), then the three placements re-placed without moving the cursor.
fn kitty_frame() -> Vec<u8> {
    let mut rng = SplitMix64::new(8);
    let units = ascii_units();
    let lines: Vec<String> = (0..SCREEN_ROWS)
        .map(|_| {
            let text = fill(&mut rng, &units, SCREEN_COLS).join(" ");
            let pad = " ".repeat(SCREEN_COLS - text.len());
            match rng.below(3) {
                0 => format!("\x1b[36m{text}\x1b[0m{pad}"),
                _ => format!("{text}{pad}"),
            }
        })
        .collect();
    let mut out = format!("\x1b[H{}", lines.join("\r\n"));
    for (id, z, row, col) in KITTY_PLACEMENTS {
        out.push_str(&format!(
            "\x1b[{};{}H\x1b_Ga=p,i={id},p=1,c={},r={},z={z},C=1,q=2\x1b\\",
            row + 1,
            col + 1,
            KITTY_SPAN.0,
            KITTY_SPAN.1
        ));
    }
    out.into_bytes()
}

/// Lines of the generated source listing.
const SOURCE_LINES: usize = 1200;
/// Directories of the generated `ls -R` listing.
const LS_DIRS: usize = 60;

/// SHA-256 of each generated stream: the scene a renderer is measured on is exactly this one.
const FULL_SHA256: &str = "0a92a3086497bc2fd07183402b26e26d51b5bdc657acc916f63de9a19da9ef43";
const SGR_SHA256: &str = "9a494278d37c7f489148cfee8f72b902834e24cd88019146f841e8698eec50bb";
const UNICODE_SHA256: &str = "72b254718be2700f3086d0e2791a62f0170d22dd423239c10f66cecb68239d1f";
const SOURCE_SHA256: &str = "88ead4caefed106cebaba36f3b8667064a3daab21eb963e7a9cf3ac3b213f793";
const LS_SHA256: &str = "887a47e2c986e186992d8ab47ef4af32b5d47af693494c3b2157c9fe1d83645d";
const FLOOD_SHA256: &str = "fe623cf695c5d61f798c4a52411a131c3fb24d893da698b5a61dced5d636c848";
const KITTY_IMAGES_SHA256: &str =
    "f2710e698baeeb443c00e892555d17234b0aea95bfcdaa2f6d75ba1ad1ab0d08";
const KITTY_FRAME_SHA256: &str = "05ed524e73b316f5f4715312cb1672a170464d446fa3b87841314249487f2cec";

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Returns `bytes` if they hash to `expected`; panics otherwise.
fn checked(id: SceneId, bytes: Vec<u8>, expected: &str) -> Vec<u8> {
    let actual = sha256_hex(&bytes);
    assert_eq!(
        actual,
        expected,
        "the {} generator changed: its stream is no longer the measured scene",
        id.name()
    );
    bytes
}

/// The scene's byte stream(s), generated and hash-checked.
///
/// The last stream is fed every frame (or sliced, or split into lines); any earlier one is
/// fed once when the scene starts. One stream per scene except `Kitty200x50`: [image
/// transmission, frame]. `OneDirtyRow` rewrites rows of the `Full200x50` screen, and the
/// flood's four panes read the one stream at different offsets.
pub fn scene_bytes(id: SceneId) -> Vec<Vec<u8>> {
    let stream = match id {
        SceneId::Full200x50 | SceneId::OneDirtyRow => checked(id, full_screen(), FULL_SHA256),
        SceneId::Sgr200x50 => checked(id, sgr_screen(), SGR_SHA256),
        SceneId::Unicode200x50 => checked(id, unicode_screen(), UNICODE_SHA256),
        SceneId::SourceCat => checked(id, source_listing(SOURCE_LINES), SOURCE_SHA256),
        SceneId::LsR => checked(id, ls_listing(LS_DIRS), LS_SHA256),
        SceneId::Flood4x => checked(id, flood_stream(), FLOOD_SHA256),
        SceneId::Kitty200x50 => {
            return vec![
                checked(id, kitty_images(), KITTY_IMAGES_SHA256),
                checked(id, kitty_frame(), KITTY_FRAME_SHA256),
            ];
        }
    };
    vec![stream]
}

/// The rows of a screen scene, without the leading clear and the CR LF separators.
fn screen_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .strip_prefix(CLEAR)
        .expect("a screen scene starts with home + erase display")
        .split_inclusive(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r\n").unwrap_or(line).to_vec())
        .collect()
}

/// The lines of a streamed scene, each with its line ending.
fn stream_lines(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split_inclusive(|&b| b == b'\n')
        .map(<[u8]>::to_vec)
        .collect()
}

/// One scene terminal and the snapshot every renderer reads.
struct Pane {
    term: Terminal,
    render: RenderHandle,
    snap: Snapshot,
}

impl Pane {
    fn new(rows: u16, cols: u16) -> Self {
        let term = Terminal::new(usize::from(rows), usize::from(cols), SCENE_SCROLLBACK)
            .expect("scene terminal");
        let render = term.render_handle();
        Self {
            term,
            render,
            snap: Snapshot::new(),
        }
    }

    /// The widget's two-phase refresh: begin under the render lock, then copy the dirty rows.
    /// The same snapshot is refreshed every frame, so its row generations stay per consumer.
    fn refresh(&mut self) {
        let mut guard = self.render.lock();
        // No synchronized-output hold in a scene: the outcome is always `Updated`.
        let _ = self.term.begin_snapshot(&mut guard, &mut self.snap);
        guard.finish_snapshot(&mut self.snap);
    }
}

/// A scene's terminals, its generated input and its input cursor; `advance` prepares one
/// frame, untimed.
struct Scene {
    id: SceneId,
    panes: Vec<Pane>,
    input: Vec<u8>,
    lines: Vec<Vec<u8>>,
    step: usize,
}

impl Scene {
    fn new(id: SceneId) -> Self {
        let (count, rows, cols) = id.layout();
        let mut panes: Vec<Pane> = (0..count).map(|_| Pane::new(rows, cols)).collect();
        let mut streams = scene_bytes(id);
        let input = streams.pop().expect("every scene has a frame stream");
        if id == SceneId::Kitty200x50 {
            // Placements are sized from the cell size; the images are transmitted once.
            panes[0]
                .term
                .set_cell_size(KITTY_CELL_PX.0, KITTY_CELL_PX.1);
            for once in &streams {
                panes[0].term.feed(once);
            }
        }
        let lines = match id {
            SceneId::OneDirtyRow => screen_lines(&input),
            SceneId::SourceCat | SceneId::LsR => stream_lines(&input),
            _ => Vec::new(),
        };
        if id == SceneId::OneDirtyRow {
            panes[0].term.feed(&input);
            panes[0].refresh();
        }
        Self {
            id,
            panes,
            input,
            lines,
            step: 0,
        }
    }

    /// Frames in one replay: warm-up + measured, and at most one per flood slice.
    fn frames_per_replay(&self, (warmup, measured): (usize, usize)) -> usize {
        match self.id {
            SceneId::Flood4x => self
                .input
                .len()
                .div_ceil(FLOOD_SLICE)
                .min(warmup + measured),
            _ => warmup + measured,
        }
    }

    /// Moves the input cursor back to the scene's first frame, so a replay repeats the work.
    fn rewind(&mut self) {
        self.step = 0;
    }

    /// Feeds the next frame's input and refreshes every pane's snapshot.
    fn advance(&mut self) {
        let step = self.step;
        self.step += 1;
        match self.id {
            SceneId::Full200x50
            | SceneId::Sgr200x50
            | SceneId::Unicode200x50
            | SceneId::Kitty200x50 => {
                self.panes[0].term.feed(&self.input);
            }
            SceneId::OneDirtyRow => {
                // DECSC/DECRC put the cursor back: the rewritten row and the cursor's row change.
                let row = step % self.lines.len();
                let mut bytes = format!("\x1b7\x1b[{};1H\x1b[2K", row + 1).into_bytes();
                bytes.extend_from_slice(&self.lines[row]);
                bytes.extend_from_slice(b"\x1b8");
                self.panes[0].term.feed(&bytes);
            }
            SceneId::SourceCat | SceneId::LsR => {
                for i in 0..STREAM_LINES_PER_FRAME {
                    let line = &self.lines[(step * STREAM_LINES_PER_FRAME + i) % self.lines.len()];
                    self.panes[0].term.feed(line);
                }
            }
            SceneId::Flood4x => {
                // Pane p reads a quarter of the stream ahead of pane p - 1: four different screens.
                let slices = self.input.len().div_ceil(FLOOD_SLICE);
                let spread = slices / self.panes.len();
                for (p, pane) in self.panes.iter_mut().enumerate() {
                    let i = (step + p * spread) % slices;
                    let end = ((i + 1) * FLOOD_SLICE).min(self.input.len());
                    pane.term.feed(&self.input[i * FLOOD_SLICE..end]);
                }
            }
        }
        for pane in &mut self.panes {
            pane.refresh();
        }
    }
}

/// Builds the scene's terminals from `scene_bytes(id)`, refreshes snapshots outside the
/// timed region, feeds `renderer`. `replays` = 2 for the flood steady-state check.
///
/// Replays reuse the terminals and snapshots and feed the scene's whole input again; only
/// the first replay has a warm-up. Frame counts come from `renderer.frame_budget()`.
/// Panics past the 2-minute cap.
pub fn run_scene(
    id: SceneId,
    replays: usize,
    renderer: &mut dyn SceneRenderer,
) -> Vec<SceneReport> {
    let started = Instant::now();
    let (panes, rows, cols) = id.layout();
    renderer.begin_scene(panes, rows, cols);
    let mut scene = Scene::new(id);
    let budget = renderer.frame_budget();
    let total = scene.frames_per_replay(budget);
    assert!(
        budget.0 < total,
        "{}: a warm-up of {} frames leaves no frame to measure out of {total}",
        id.name(),
        budget.0
    );
    (0..replays)
        .map(|replay| {
            scene.rewind();
            let warmup = if replay == 0 { budget.0 } else { 0 };
            let mut samples = Vec::with_capacity(total.saturating_sub(warmup));
            let mut stats = FrameStats::default();
            for frame in 0..total {
                scene.advance();
                let mut cpu = Duration::ZERO;
                for (index, pane) in scene.panes.iter().enumerate() {
                    let before = thread_cpu_time();
                    let counters = renderer.frame(index, &pane.snap);
                    cpu += thread_cpu_time().saturating_sub(before);
                    if frame >= warmup {
                        if let Some(counters) = counters {
                            stats.add(&counters);
                        }
                    }
                }
                if frame >= warmup {
                    samples.push(u64::try_from(cpu.as_nanos()).unwrap_or(u64::MAX));
                }
                check_cap(id, started, SCENE_CAP, replay * total + frame + 1);
            }
            SceneReport::new(id, renderer.name(), warmup, &mut samples, stats)
        })
        .collect()
}

/// Panics once `started` is `cap` old: a measurement never runs past its budget.
fn check_cap(id: SceneId, started: Instant, cap: Duration, frames: usize) {
    let elapsed = started.elapsed();
    assert!(
        elapsed < cap,
        "{} hit the 2-minute cap after {frames} frames ({elapsed:?})",
        id.name()
    );
}

impl SceneReport {
    /// Builds the report of one replay; sorts `samples` (ns per frame, measured frames only).
    fn new(
        scene: SceneId,
        renderer: &str,
        warmup: usize,
        samples: &mut [u64],
        stats: FrameStats,
    ) -> Self {
        let (p50_ns, p95_ns, max_ns) = percentiles(samples);
        Self {
            scene,
            renderer: renderer.to_owned(),
            warmup: frame_count(warmup),
            frames: frame_count(samples.len()),
            p50_ns,
            p95_ns,
            max_ns,
            stats,
        }
    }

    /// Prints `line()` on stdout; run the test with `--nocapture`.
    pub fn print(&self) {
        println!("{}", self.line());
    }

    /// Shaping-cache hits / lookups over the measured frames; None when nothing was shaped (Cairo).
    pub fn hit_rate(&self) -> Option<f64> {
        let lookups = u64::from(self.stats.shape_hits) + u64::from(self.stats.shape_misses);
        (lookups > 0).then(|| f64::from(self.stats.shape_hits) / lookups as f64)
    }

    /// Times in µs, then the summed counters only when the renderer returned any.
    fn line(&self) -> String {
        let us = |ns: u64| ns as f64 / 1_000.0;
        let mut line = format!(
            "render_cpu scene={} renderer={} warmup={} frames={} p50_us={:.1} p95_us={:.1} max_us={:.1}",
            self.scene.name(),
            self.renderer,
            self.warmup,
            self.frames,
            us(self.p50_ns),
            us(self.p95_ns),
            us(self.max_ns),
        );
        let s = &self.stats;
        if *s != FrameStats::default() {
            line.push_str(&format!(
                " built={} draws={} rows={} rebuilt={} up_atlas={} up_inst={} up_img={} \
                 tex_allocs={} tex_alloc={} growths={} resets={} raster={} hits={} misses={}",
                s.frames_built,
                s.draw_calls,
                s.rows_in_frame,
                s.rows_rebuilt,
                s.upload_atlas_bytes,
                s.upload_instance_bytes,
                s.upload_image_bytes,
                s.texture_allocations,
                s.texture_bytes_allocated,
                s.atlas_growths,
                s.atlas_resets,
                s.glyphs_rasterized,
                s.shape_hits,
                s.shape_misses,
            ));
            if let Some(rate) = self.hit_rate() {
                line.push_str(&format!(" hit_rate={:.1}%", rate * 100.0));
            }
            if let Some(gpu) = s.gpu_time_ns {
                line.push_str(&format!(" gpu_us={:.1}", us(gpu)));
            }
        }
        line
    }
}

fn frame_count(n: usize) -> u32 {
    u32::try_from(n).expect("a scene runs far fewer than 2^32 frames")
}

/// Nearest-rank p50, p95 and max of `samples` (sorted in place); zeros when empty.
fn percentiles(samples: &mut [u64]) -> (u64, u64, u64) {
    if samples.is_empty() {
        return (0, 0, 0);
    }
    samples.sort_unstable();
    let rank = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    (rank(50), rank(95), samples[samples.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_take_the_nearest_rank() {
        let mut samples: Vec<u64> = (1..=200).rev().collect();
        assert_eq!(percentiles(&mut samples), (100, 190, 200));
        assert_eq!(percentiles(&mut [7]), (7, 7, 7));
        assert_eq!(percentiles(&mut []), (0, 0, 0));
    }

    fn report(stats: FrameStats) -> SceneReport {
        SceneReport {
            scene: SceneId::Sgr200x50,
            renderer: "probe".into(),
            warmup: 20,
            frames: 200,
            p50_ns: 1_250_000,
            p95_ns: 2_000_400,
            max_ns: 3_000_000,
            stats,
        }
    }

    #[test]
    fn a_report_without_counters_stops_after_the_times() {
        assert_eq!(
            report(FrameStats::default()).line(),
            "render_cpu scene=sgr_200x50 renderer=probe warmup=20 frames=200 \
             p50_us=1250.0 p95_us=2000.4 max_us=3000.0"
        );
    }

    #[test]
    fn a_report_appends_counters_and_the_hit_rate() {
        let stats = FrameStats {
            frames_built: 200,
            draw_calls: 1200,
            shape_hits: 300,
            shape_misses: 100,
            ..FrameStats::default()
        };
        let line = report(stats).line();
        assert!(
            line.ends_with(
                " built=200 draws=1200 rows=0 rebuilt=0 up_atlas=0 up_inst=0 up_img=0 \
                 tex_allocs=0 tex_alloc=0 growths=0 resets=0 raster=0 hits=300 misses=100 \
                 hit_rate=75.0%"
            ),
            "{line}"
        );
    }

    #[test]
    fn the_hit_rate_needs_a_lookup() {
        assert_eq!(report(FrameStats::default()).hit_rate(), None);
        let stats = FrameStats {
            shape_hits: 3,
            shape_misses: 1,
            ..FrameStats::default()
        };
        assert_eq!(report(stats).hit_rate(), Some(0.75));
    }

    const ALL: [SceneId; 8] = [
        SceneId::Full200x50,
        SceneId::Sgr200x50,
        SceneId::Unicode200x50,
        SceneId::OneDirtyRow,
        SceneId::SourceCat,
        SceneId::LsR,
        SceneId::Flood4x,
        SceneId::Kitty200x50,
    ];

    /// `scene_bytes` panics on a hash mismatch, so this pins every generator.
    #[test]
    fn every_scene_matches_its_pinned_hash() {
        for id in ALL {
            let expected = if id == SceneId::Kitty200x50 { 2 } else { 1 };
            assert_eq!(scene_bytes(id).len(), expected, "{id:?}");
        }
    }

    #[test]
    fn the_flood_is_sixty_four_slices() {
        assert_eq!(scene_bytes(SceneId::Flood4x)[0].len(), 64 * (16 << 10));
    }

    #[test]
    #[should_panic(expected = "generator changed")]
    fn a_changed_stream_fails_its_hash() {
        checked(SceneId::Full200x50, b"not the scene".to_vec(), FULL_SHA256);
    }

    #[test]
    fn base64_matches_the_rfc_vectors() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(&[0, 0, 255, 255]), "AAD//w==");
    }

    #[test]
    fn line_splitting_keeps_screens_bare_and_streams_terminated() {
        assert_eq!(
            screen_lines(b"\x1b[H\x1b[2Jab\r\ncd"),
            [b"ab".to_vec(), b"cd".to_vec()]
        );
        assert_eq!(
            stream_lines(b"a\r\nb\r\nc"),
            [b"a\r\n".to_vec(), b"b\r\n".to_vec(), b"c".to_vec()]
        );
        for id in [
            SceneId::Full200x50,
            SceneId::Sgr200x50,
            SceneId::Unicode200x50,
        ] {
            assert_eq!(
                screen_lines(&scene_bytes(id)[0]).len(),
                50,
                "{id:?}: one line per row"
            );
        }
    }

    #[test]
    fn screen_scenes_never_scroll() {
        for id in [
            SceneId::Full200x50,
            SceneId::Sgr200x50,
            SceneId::Unicode200x50,
            SceneId::OneDirtyRow,
            SceneId::Kitty200x50,
        ] {
            let mut scene = Scene::new(id);
            scene.advance();
            scene.advance();
            let vp = scene.panes[0].snap.viewport();
            assert_eq!(vp.total, vp.len, "{id:?} pushed lines into history: {vp:?}");
        }
    }

    /// Counts calls and records, per frame, the rows changed since the pane's previous frame.
    #[derive(Default)]
    struct Probe {
        begun: Vec<(usize, u16, u16)>,
        calls: usize,
        seen: Vec<u64>,
        changed: Vec<usize>,
        changed_rows: Vec<Vec<usize>>,
        stats: Option<FrameStats>,
        budget: Option<(usize, usize)>,
        /// Per call: a hash of the drawn screen's characters.
        screens: Vec<u64>,
    }

    impl SceneRenderer for Probe {
        fn name(&self) -> &str {
            "probe"
        }

        fn begin_scene(&mut self, panes: usize, rows: u16, cols: u16) {
            self.begun.push((panes, rows, cols));
            self.seen = vec![0; panes];
        }

        fn frame(&mut self, pane: usize, snap: &Snapshot) -> Option<FrameStats> {
            self.calls += 1;
            let rows: Vec<usize> = snap.rows_changed_since(self.seen[pane]).collect();
            self.changed.push(rows.len());
            self.changed_rows.push(rows);
            self.screens.push(screen_hash(snap));
            self.seen[pane] = snap.generation();
            self.stats
        }

        fn frame_budget(&self) -> (usize, usize) {
            self.budget.unwrap_or((WARMUP_FRAMES, MEASURED_FRAMES))
        }
    }

    #[test]
    fn the_first_replay_excludes_the_warm_up_and_reports_it() {
        let mut probe = Probe {
            stats: Some(FrameStats {
                frames_built: 1,
                shape_hits: 3,
                shape_misses: 1,
                ..FrameStats::default()
            }),
            ..Probe::default()
        };
        let reports = run_scene(SceneId::Full200x50, 2, &mut probe);
        assert_eq!(probe.begun, [(1, 50, 200)], "begin_scene once per run");
        assert_eq!(probe.calls, 2 * (WARMUP_FRAMES + MEASURED_FRAMES));
        assert_eq!((reports[0].warmup, reports[0].frames), (20, 200));
        assert_eq!(
            reports[0].stats.frames_built, 200,
            "warm-up counters are not summed"
        );
        assert_eq!(reports[0].hit_rate(), Some(0.75));
        assert_eq!((reports[1].warmup, reports[1].frames), (0, 220));
        assert_eq!(reports[1].renderer, "probe");
    }

    #[test]
    fn a_flood_frame_is_one_slice_on_four_panes() {
        let mut probe = Probe::default();
        let reports = run_scene(SceneId::Flood4x, 1, &mut probe);
        assert_eq!(probe.begun, [(4, 40, 120)]);
        assert_eq!(probe.calls, 64 * 4);
        assert_eq!((reports[0].warmup, reports[0].frames), (20, 44));
        assert_eq!(
            reports[0].stats,
            FrameStats::default(),
            "no counters, nothing summed"
        );
    }

    #[test]
    fn a_smaller_budget_shortens_every_scene_flood_included() {
        let mut probe = Probe {
            budget: Some((10, 40)),
            ..Probe::default()
        };
        let reports = run_scene(SceneId::Full200x50, 2, &mut probe);
        assert_eq!(probe.calls, 2 * 50);
        assert_eq!((reports[0].warmup, reports[0].frames), (10, 40));
        assert_eq!((reports[1].warmup, reports[1].frames), (0, 50));
        let mut probe = Probe {
            budget: Some((10, 40)),
            ..Probe::default()
        };
        let reports = run_scene(SceneId::Flood4x, 1, &mut probe);
        assert_eq!(
            probe.calls,
            50 * 4,
            "one slice per frame, capped by the budget"
        );
        assert_eq!((reports[0].warmup, reports[0].frames), (10, 40));
    }

    /// Hash of every character on `snap`'s screen.
    fn screen_hash(snap: &Snapshot) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let screen = snap.screen();
        let mut hasher = DefaultHasher::new();
        for r in 0..screen.rows() {
            for cell in screen.row(r) {
                cell.c.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// The second replay must draw what the first drew, frame for frame, once the screen
    /// holds only input of the current replay.
    #[test]
    fn every_replay_feeds_the_same_input_from_the_start() {
        for (id, budget, settled) in [
            (SceneId::SourceCat, None, 50 / STREAM_LINES_PER_FRAME + 1),
            (SceneId::Flood4x, Some((10, 40)), 1),
        ] {
            let mut probe = Probe {
                budget,
                ..Probe::default()
            };
            run_scene(id, 2, &mut probe);
            let half = probe.screens.len() / 2;
            let (first, second) = probe.screens.split_at(half);
            let panes = id.layout().0;
            assert_eq!(
                first[settled * panes..],
                second[settled * panes..],
                "{id:?}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "leaves no frame to measure")]
    fn a_warm_up_as_long_as_the_replay_fails() {
        let mut probe = Probe {
            budget: Some((64, 10)),
            ..Probe::default()
        };
        run_scene(SceneId::Flood4x, 1, &mut probe);
    }

    #[test]
    #[should_panic(expected = "2-minute cap")]
    fn a_scene_past_its_cap_fails() {
        check_cap(SceneId::Flood4x, Instant::now(), Duration::ZERO, 0);
    }

    #[test]
    fn screen_scenes_rewrite_every_row_each_frame() {
        for id in [
            SceneId::Full200x50,
            SceneId::Sgr200x50,
            SceneId::Unicode200x50,
        ] {
            let mut probe = Probe::default();
            run_scene(id, 1, &mut probe);
            assert!(
                probe.changed.iter().all(|&n| n == 50),
                "{id:?}: {:?}",
                &probe.changed[..5]
            );
        }
    }

    /// The cursor leaves its row and comes back every frame, so that row is dirty too.
    #[test]
    fn one_dirty_row_rewrites_its_row_and_the_cursor_row() {
        use std::collections::BTreeSet;
        let mut probe = Probe::default();
        run_scene(SceneId::OneDirtyRow, 1, &mut probe);
        assert_eq!(
            probe.changed[0], 50,
            "the first frame sees the whole screen"
        );
        let cursor_row = 49;
        for (frame, rows) in probe.changed_rows.iter().enumerate().skip(1) {
            let rows: BTreeSet<usize> = rows.iter().copied().collect();
            let expected = BTreeSet::from([frame % 50, cursor_row]);
            assert_eq!(rows, expected, "frame {frame}");
        }
    }

    #[test]
    fn streamed_scenes_change_rows_on_almost_every_frame() {
        for id in [SceneId::SourceCat, SceneId::LsR] {
            let mut probe = Probe::default();
            run_scene(id, 1, &mut probe);
            let active = probe.changed.iter().filter(|&&n| n > 0).count();
            assert!(
                active * 10 >= probe.changed.len() * 9,
                "{id:?}: {active} active frames"
            );
        }
    }

    #[test]
    fn the_unicode_scene_holds_wide_cells_graphemes_and_box_drawing() {
        let mut scene = Scene::new(SceneId::Unicode200x50);
        scene.advance();
        let screen = scene.panes[0].snap.screen();
        let cells: Vec<_> = (0..screen.rows()).flat_map(|r| screen.row(r)).collect();
        assert!(cells
            .iter()
            .any(|c| c.flags.contains(tililix_vt::CellFlags::WIDE_CHAR)));
        assert!(
            cells.iter().any(|c| c.extra.is_some()),
            "combining marks and ZWJ clusters"
        );
        assert!(cells
            .iter()
            .any(|c| ('\u{2500}'..='\u{257f}').contains(&c.c)));
        assert!(cells
            .iter()
            .any(|c| ('\u{2800}'..='\u{28ff}').contains(&c.c)));
    }

    #[test]
    fn the_kitty_scene_places_one_image_per_layer_every_frame() {
        use tililix_vt::PlacementLayer;
        let mut scene = Scene::new(SceneId::Kitty200x50);
        for _ in 0..3 {
            scene.advance();
            let kitty = scene.panes[0].snap.kitty();
            assert_eq!(kitty.images.len(), 3, "transmitted once, still stored");
            assert_eq!(kitty.placements.len(), 3);
            for layer in [
                PlacementLayer::BelowBackground,
                PlacementLayer::BelowText,
                PlacementLayer::AboveText,
            ] {
                assert!(
                    kitty.placements.iter().any(|p| p.layer == layer),
                    "{layer:?}"
                );
            }
        }
    }
}
