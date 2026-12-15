//! The engine's table against the golden dump of Ghostty's compiled table, for all
//! 0x110000 code points. The golden is the only record of what Ghostty did once the fork is
//! gone; it is frozen per Unicode version.

use std::fs;

use tililix_engine::unicode::props;

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/ghostty-props-18.0.0.rle"
);

/// Everything after the header line.
fn body(bytes: &[u8]) -> &[u8] {
    let newline = bytes
        .iter()
        .position(|&b| b == b'\n')
        .expect("a header line");
    &bytes[newline + 1..]
}

/// Reads one LEB128 varint at `pos` and advances it.
fn varint(bytes: &[u8], pos: &mut usize) -> u32 {
    let (mut value, mut shift) = (0_u32, 0);
    loop {
        let byte = *bytes.get(*pos).expect("a truncated varint");
        *pos += 1;
        value |= u32::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
        assert!(shift < 35, "a varint longer than five bytes");
    }
}

/// `(first code point, run length, word)` of every run.
fn runs(bytes: &[u8]) -> Vec<(u32, u32, u16)> {
    let body = body(bytes);
    let (mut pos, mut cp, mut out) = (0, 0_u32, Vec::new());
    while pos < body.len() {
        let len = varint(body, &mut pos);
        let word = u16::from_le_bytes([body[pos], body[pos + 1]]);
        pos += 2;
        out.push((cp, len, word));
        cp += len;
    }
    out
}

fn golden() -> Vec<u8> {
    fs::read(GOLDEN).unwrap_or_else(|e| panic!("{GOLDEN}: {e}"))
}

#[test]
fn props_equal_the_golden_dump() {
    let runs = runs(&golden());
    let covered: u32 = runs.iter().map(|&(_, len, _)| len).sum();
    assert_eq!(
        covered, 0x11_0000,
        "the golden covers every code point exactly once"
    );
    let (mut wrong, mut first) = (0_u32, Vec::new());
    for (start, len, word) in runs {
        for cp in start..start + len {
            let got = props(cp).bits();
            if got != word {
                wrong += 1;
                if first.len() < 20 {
                    first.push(format!("U+{cp:04X}: engine {got:#06x}, golden {word:#06x}"));
                }
            }
        }
    }
    assert!(
        wrong == 0,
        "{wrong} code points differ; the first ones:\n{}",
        first.join("\n")
    );
}

#[test]
fn the_golden_stays_small_and_range_encoded() {
    let bytes = golden();
    assert!(
        bytes.len() < 16 * 1024,
        "{} bytes: no bulky data in the repository",
        bytes.len()
    );
    let runs = runs(&bytes);
    assert!((1_000..=3_000).contains(&runs.len()), "{} runs", runs.len());
    assert!(
        runs.windows(2).all(|pair| pair[0].2 != pair[1].2),
        "adjacent runs must differ"
    );
}
