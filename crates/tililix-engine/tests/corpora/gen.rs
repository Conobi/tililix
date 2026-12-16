//! Deterministic corpora of the freeze gate: CRLF-terminated lines in six shapes, generated at run time.

/// The corpus names, in report order; `yes` is the one-byte flood.
pub const NAMES: [&str; 6] = ["ascii", "ls", "git", "bat", "cjk", "yes"];

const WORDS: [&str; 16] = [
    "alpha", "beta", "gamma", "delta", "kernel", "buffer", "socket", "render", "cursor", "scroll",
    "pixel", "token", "stream", "parser", "layout", "window",
];

/// xorshift64, seeded from the corpus name so each corpus is stable and different.
struct Rng(u64);

impl Rng {
    fn new(name: &str) -> Rng {
        let seed = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        Rng(seed | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn word(&mut self) -> &'static str {
        WORDS[self.below(WORDS.len() as u64) as usize]
    }
}

fn push(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
}

fn ascii_line(r: &mut Rng, out: &mut Vec<u8>) {
    let target = 20 + r.below(81) as usize;
    let mut line = String::new();
    while line.len() < target {
        line.push_str(r.word());
        line.push(' ');
    }
    push(out, line.trim_end());
    push(out, "\r\n");
}

fn ls_line(r: &mut Rng, out: &mut Vec<u8>) {
    let size = 100 + r.below(99_900);
    push(
        out,
        &format!(
            "-rw-r--r--  1 user user {size:5} Dec 16 12:00 \x1b[01;34m{}{}\x1b[0m\r\n",
            r.word(),
            r.below(1000)
        ),
    );
}

fn git_block(r: &mut Rng, out: &mut Vec<u8>) {
    let hex: String = (0..40)
        .map(|_| char::from(b"0123456789abcdef"[r.below(16) as usize]))
        .collect();
    push(out, &format!("\x1b[33mcommit {hex}\x1b[m\r\n"));
    push(
        out,
        &format!(
            "Author: {} {} <{}@example.org>\r\n",
            r.word(),
            r.word(),
            r.word()
        ),
    );
    push(out, "Date:   Tue Dec 16 12:00:00 2026 +0100\r\n\r\n");
    for _ in 0..1 + r.below(3) {
        push(
            out,
            &format!("    {} {} {}\r\n", r.word(), r.word(), r.word()),
        );
    }
    push(out, "\r\n");
    for _ in 0..1 + r.below(4) {
        let (plus, minus) = (1 + r.below(30), r.below(12));
        push(
            out,
            &format!(
                " src/{}/{}.rs | {:3} \x1b[32m{}\x1b[31m{}\x1b[m\r\n",
                r.word(),
                r.word(),
                plus + minus,
                "+".repeat(plus as usize),
                "-".repeat(minus as usize)
            ),
        );
    }
    push(out, "\r\n");
}

fn bat_line(r: &mut Rng, n: u64, out: &mut Vec<u8>) {
    push(out, &format!("│ \x1b[38;5;240m{n:4}\x1b[0m │ "));
    for _ in 0..2 + r.below(6) {
        let (cr, cg, cb) = (r.below(256), r.below(256), r.below(256));
        push(
            out,
            &format!("\x1b[38;2;{cr};{cg};{cb}m{}\x1b[0m ", r.word()),
        );
    }
    push(out, "\r\n");
}

fn cjk_line(r: &mut Rng, out: &mut Vec<u8>) {
    let mut line = String::new();
    for _ in 0..20 + r.below(20) {
        let c = if r.below(40) == 0 {
            0x1F600 + r.below(64)
        } else {
            0x4E00 + r.below(0x51FF)
        };
        line.push(char::from_u32(c as u32).unwrap_or('世'));
    }
    push(out, &line);
    push(out, "\r\n");
}

/// At least `len` bytes of corpus `name`, ending on a whole line (so at most one line over).
pub fn generate(name: &str, len: usize) -> Vec<u8> {
    let mut r = Rng::new(name);
    let mut out = Vec::with_capacity(len.saturating_add(4_096));
    let mut n = 0_u64;
    while out.len() < len {
        match name {
            "ascii" => ascii_line(&mut r, &mut out),
            "ls" => ls_line(&mut r, &mut out),
            "git" => git_block(&mut r, &mut out),
            "bat" => bat_line(&mut r, n, &mut out),
            "cjk" => cjk_line(&mut r, &mut out),
            _ => push(&mut out, "y\r\n"),
        }
        n += 1;
    }
    out
}
