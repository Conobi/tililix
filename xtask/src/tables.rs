//! The engine's property table: three levels, built from one word per code point.
//!
//! Level one maps a block of `2^shift` code points to a block number, level two holds, for
//! each distinct block, the index of every code point's word, level three holds the distinct
//! words (at most 256, so level two is bytes). The generator builds block sizes 2^5 to 2^9
//! and keeps the smallest result.

use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;

/// Code points covered: U+0000 to U+10FFFF.
pub const CODE_POINTS: usize = 0x11_0000;

/// The engine's size budget for the whole table.
pub const BUDGET_BYTES: usize = 65_536;

/// The built levels.
#[derive(Debug, PartialEq, Eq)]
pub struct Tables {
    /// log2 of the block size.
    pub shift: u32,
    /// Block number of every block of `2^shift` code points.
    pub stage1: Vec<u16>,
    /// For each distinct block, the level-three index of each of its code points.
    pub stage2: Vec<u8>,
    /// The distinct property words, in order of first appearance.
    pub stage3: Vec<u16>,
}

/// Why no table could be built.
#[derive(Debug, PartialEq, Eq)]
pub enum TableError {
    /// The input is not one word per code point.
    WrongLength(usize),
    /// More than 256 distinct words: level two would not fit in bytes.
    TooManyValues,
    /// More blocks than a `u16` can number.
    TooManyBlocks,
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::WrongLength(n) => write!(f, "{n} words, expected {CODE_POINTS}"),
            TableError::TooManyValues => write!(f, "more than 256 distinct property words"),
            TableError::TooManyBlocks => write!(f, "more than 65536 distinct blocks"),
        }
    }
}

impl std::error::Error for TableError {}

impl Tables {
    /// The word of `cp`, by the same three reads the engine does.
    pub fn get(&self, cp: usize) -> u16 {
        let block = usize::from(self.stage1[cp >> self.shift]);
        let index =
            usize::from(self.stage2[(block << self.shift) + (cp & ((1 << self.shift) - 1))]);
        self.stage3[index]
    }

    /// Bytes the three arrays take in the engine.
    pub fn byte_size(&self) -> usize {
        self.stage1.len() * 2 + self.stage2.len() + self.stage3.len() * 2
    }
}

/// Builds the levels for blocks of `2^shift` code points.
pub fn build(words: &[u16], shift: u32) -> Result<Tables, TableError> {
    if words.len() != CODE_POINTS {
        return Err(TableError::WrongLength(words.len()));
    }
    let mut value_ids: HashMap<u16, u8> = HashMap::new();
    let mut stage3 = Vec::new();
    let mut ids = Vec::with_capacity(CODE_POINTS);
    for &word in words {
        let id = match value_ids.get(&word) {
            Some(&id) => id,
            None => {
                let id = u8::try_from(value_ids.len()).map_err(|_| TableError::TooManyValues)?;
                value_ids.insert(word, id);
                stage3.push(word);
                id
            }
        };
        ids.push(id);
    }
    let mut block_ids: HashMap<&[u8], u16> = HashMap::new();
    let mut stage1 = Vec::new();
    let mut stage2 = Vec::new();
    for block in ids.chunks(1 << shift) {
        let id = match block_ids.get(block) {
            Some(&id) => id,
            None => {
                let id = u16::try_from(block_ids.len()).map_err(|_| TableError::TooManyBlocks)?;
                block_ids.insert(block, id);
                stage2.extend_from_slice(block);
                id
            }
        };
        stage1.push(id);
    }
    Ok(Tables {
        shift,
        stage1,
        stage2,
        stage3,
    })
}

/// The smallest table over block sizes 2^5 to 2^9; on a tie the larger block wins.
pub fn best(words: &[u16]) -> Result<Tables, TableError> {
    let mut chosen: Option<Tables> = None;
    for shift in (5..=9).rev() {
        let candidate = build(words, shift)?;
        if chosen
            .as_ref()
            .is_none_or(|c| candidate.byte_size() < c.byte_size())
        {
            chosen = Some(candidate);
        }
    }
    chosen.ok_or(TableError::WrongLength(0))
}

/// The facts recorded at the top of the generated file.
#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    /// Unicode version of the data.
    pub unicode: String,
    /// Version of `icu_properties` the data came from.
    pub icu_properties: String,
    /// sha256 of `xtask/src/derive.rs`: editing the derivation makes the table stale.
    pub derive_sha256: String,
    /// sha256 of the engine's `emoji_vs.rs`.
    pub emoji_vs_sha256: String,
    /// Code points whose General_Category is not Cn.
    pub assigned: u32,
}

/// Source of the engine's `unicode/tables.rs`. Deterministic: equal inputs give equal text.
pub fn render(tables: &Tables, header: &Header) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! Property words for every code point, in three levels."
    );
    let _ = writeln!(out, "//!");
    let _ = writeln!(
        out,
        "//! Generated by `cargo xtask gen-unicode`; do not edit."
    );
    let _ = writeln!(out, "//! unicode: {}", header.unicode);
    let _ = writeln!(out, "//! icu_properties: {}", header.icu_properties);
    let _ = writeln!(out, "//! derive-sha256: {}", header.derive_sha256);
    let _ = writeln!(out, "//! emoji-vs-sha256: {}", header.emoji_vs_sha256);
    let _ = writeln!(out, "//! assigned: {}", header.assigned);
    let _ = writeln!(out);
    let _ = writeln!(out, "/// log2 of the number of code points per block.");
    let _ = writeln!(out, "pub(super) const BLOCK_SHIFT: u32 = {};", tables.shift);
    let _ = writeln!(out);
    let _ = writeln!(out, "/// Block number of each block of code points.");
    let _ = writeln!(
        out,
        "pub(super) static STAGE1: [u16; {}] = [",
        tables.stage1.len()
    );
    push_numbers(&mut out, &tables.stage1, 24);
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// For each distinct block, the index into `STAGE3` of each code point."
    );
    let _ = writeln!(
        out,
        "pub(super) static STAGE2: [u8; {}] = [",
        tables.stage2.len()
    );
    push_numbers(&mut out, &tables.stage2, 32);
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// The distinct property words.");
    let _ = writeln!(
        out,
        "pub(super) static STAGE3: [u16; {}] = [",
        tables.stage3.len()
    );
    push_numbers(&mut out, &tables.stage3, 16);
    let _ = writeln!(out, "];");
    out
}

fn push_numbers<T: fmt::Display>(out: &mut String, items: &[T], per_line: usize) {
    for line in items.chunks(per_line) {
        let text: Vec<String> = line.iter().map(ToString::to_string).collect();
        let _ = writeln!(out, "    {},", text.join(", "));
    }
}

/// The header of a file written by [`render`], or `None` when a field is missing.
pub fn parse_header(source: &str) -> Option<Header> {
    let field = |key: &str| {
        source.lines().find_map(|line| {
            line.strip_prefix("//! ")?
                .strip_prefix(key)?
                .strip_prefix(": ")
                .map(str::to_string)
        })
    };
    Some(Header {
        unicode: field("unicode")?,
        icu_properties: field("icu_properties")?,
        derive_sha256: field("derive-sha256")?,
        emoji_vs_sha256: field("emoji-vs-sha256")?,
        assigned: field("assigned")?.parse().ok()?,
    })
}
