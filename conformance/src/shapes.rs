//! Seeded generators for the stream shapes the speed gate and the self-tests use. Deterministic:
//! the same name, seed and length always give the same bytes, and a stream always ends between
//! sequences.

use std::fmt::Write;

/// xorshift64*: small, fixed, and independent of any crate version.
pub struct Rng(u64);

impl Rng {
    /// A generator; a zero seed is replaced.
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
}

/// The eight shapes.
pub const SHAPES: [&str; 8] = [
    "ascii-flood",
    "sgr-heavy",
    "cup-heavy",
    "wide-heavy",
    "scroll-region-heavy",
    "alt-screen-app",
    "prompt-redraw",
    "status-line",
];

fn word(rng: &mut Rng, out: &mut String, len: u64) {
    for _ in 0..len {
        out.push(char::from(rng.range(0x21, 0x7e) as u8));
    }
}

fn unit(name: &str, rng: &mut Rng, out: &mut String) {
    match name {
        "ascii-flood" => {
            let width = rng.range(20, 120);
            for _ in 0..width {
                out.push(char::from(rng.range(0x20, 0x7e) as u8));
            }
            out.push_str("\r\n");
        }
        "sgr-heavy" => {
            let sgr = match rng.below(6) {
                0 => "0".to_owned(),
                1 => format!("{}", [1, 3, 4, 9, 22][rng.below(5) as usize]),
                2 => format!("{}", rng.range(30, 37)),
                3 => format!("{}", rng.range(90, 97)),
                4 => format!("38;5;{}", rng.below(256)),
                _ => format!(
                    "48;2;{};{};{}",
                    rng.below(256),
                    rng.below(256),
                    rng.below(256)
                ),
            };
            let _ = write!(out, "\x1b[{sgr}m");
            {
                let n = rng.range(3, 8);
                word(rng, out, n);
            }
        }
        "cup-heavy" => {
            let _ = write!(out, "\x1b[{};{}H", rng.range(1, 24), rng.range(1, 80));
            {
                let n = rng.range(1, 4);
                word(rng, out, n);
            }
        }
        "wide-heavy" => {
            for _ in 0..rng.range(4, 20) {
                let c = match rng.below(4) {
                    0 => char::from_u32(0x4e00 + rng.below(0x300) as u32),
                    1 => char::from_u32(0x1f600 + rng.below(0x50) as u32),
                    _ => char::from_u32(0x61 + rng.below(26) as u32),
                };
                out.push(c.expect("the ranges hold scalar values"));
            }
            if rng.below(3) == 0 {
                out.push_str("\r\n");
            }
        }
        "scroll-region-heavy" => {
            let top = rng.range(1, 10);
            let bottom = rng.range(top + 3, 24);
            let _ = write!(out, "\x1b[{top};{bottom}r\x1b[{};1H", top + 1);
            for _ in 0..rng.range(2, 6) {
                {
                    let n = rng.range(5, 30);
                    word(rng, out, n);
                }
                out.push_str("\r\n");
            }
            let _ = write!(
                out,
                "\x1b[{}{}",
                rng.range(1, 3),
                if rng.below(2) == 0 { 'S' } else { 'T' }
            );
            out.push_str("\x1b[r");
        }
        "alt-screen-app" => {
            out.push_str("\x1b[?1049h\x1b[2J");
            for _ in 0..rng.range(3, 10) {
                let _ = write!(out, "\x1b[{};{}H", rng.range(1, 24), rng.range(1, 70));
                {
                    let n = rng.range(3, 9);
                    word(rng, out, n);
                }
            }
            out.push_str("\x1b[?1049l");
            {
                let n = rng.range(3, 20);
                word(rng, out, n);
            }
            out.push_str("\r\n");
        }
        "prompt-redraw" => {
            out.push_str("\r\x1b[2Kuser@host:~/src$ ");
            {
                let n = rng.range(0, 30);
                word(rng, out, n);
            }
            if rng.below(4) == 0 {
                out.push_str("\r\n");
                {
                    let n = rng.range(10, 60);
                    word(rng, out, n);
                }
                out.push_str("\r\n");
            }
        }
        _ => {
            // status-line
            {
                let n = rng.range(10, 70);
                word(rng, out, n);
            }
            out.push_str("\r\n\x1b7\x1b[24;1H\x1b[7m");
            {
                let n = rng.range(10, 40);
                word(rng, out, n);
            }
            out.push_str("\x1b[K\x1b[0m\x1b8");
        }
    }
}

/// At least `len` bytes of shape `name`, or `None` for an unknown name.
pub fn generate(name: &str, seed: u64, len: usize) -> Option<Vec<u8>> {
    if !SHAPES.contains(&name) {
        return None;
    }
    let mut rng = Rng::new(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut out = String::new();
    while out.len() < len {
        unit(name, &mut rng, &mut out);
    }
    Some(out.into_bytes())
}
