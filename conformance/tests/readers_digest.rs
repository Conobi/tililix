//! The readers digest and the history hash over the differential corpus, against the recorded reference.
//!
//! Record: `TILILIX_READERS_DIGEST_UPDATE=1 build.sh <id> cargo test --manifest-path conformance/Cargo.toml
//! --release --test readers_digest` (a variable named UPDATE keeps `build.sh` on the laptop).
//! Full tier: add `-- --ignored` (20,000 grammar streams).

mod fuzz_support;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use fuzz_support::{bytes_of, printer_input, screens_input, Step, Token};
use tililix_conformance::corpus::{streams, Stream};
use tililix_conformance::engine::EngineSubject;
use tililix_conformance::grammar;
use tililix_conformance::resize_matrix;
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Size, SubjectConfig};
use tililix_engine::storage::digest::{history, history_size, live_rows, Digest};

const CHUNK: usize = 997;
const GRAMMAR_CHUNK: usize = 500;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Cells hash, history hash, stored history bytes and freezer counters of one stream, checkpointed after
/// every feed call and after the resize.
fn run_stream(
    size: Size,
    cfg: &SubjectConfig,
    feeds: &[&[u8]],
    resize: Option<Size>,
) -> (u64, u64, u64, String) {
    let mut s = EngineSubject::new(size, cfg);
    let (mut rows, mut hist) = (Digest::default(), Digest::default());
    let mut checkpoint = |s: &mut EngineSubject| {
        live_rows(s.engine(), &mut rows);
        history(s.engine_mut(), &mut hist);
    };
    for piece in feeds {
        s.feed(piece);
        checkpoint(&mut s);
    }
    if let Some(to) = resize {
        let _ = s.resize(to);
        checkpoint(&mut s);
    }
    let (bytes, counters) = history_size(s.engine_mut());
    (rows.value(), hist.value(), bytes, counters)
}

fn cut(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return vec![bytes];
    }
    bytes.chunks(CHUNK).collect()
}

type Lines = Vec<(String, u64, u64)>;

/// Every record of a tier: (line name, cells hash, history hash), plus the size totals.
fn record(shape_len: usize, grammar_count: usize, chunked: bool) -> (Lines, u64, String) {
    let mut all: Vec<Stream> = streams(&root().join("cases"), shape_len).expect("corpus");
    all.extend(grammar::streams(
        grammar::SEED,
        grammar_count,
        grammar::Options::default(),
    ));
    let mut lines: Lines = Vec::new();
    let (mut total, mut counters) = (0_u64, String::new());
    let mut group: Option<(String, Digest, Digest)> = None;
    for s in &all {
        let feeds = cut(&s.bytes);
        let (c, h, b, k) = run_stream(s.size, &s.config(), &feeds, None);
        total = total.saturating_add(b);
        let _ = write!(counters, "{k};");
        let index = s
            .name
            .strip_prefix("grammar:")
            .and_then(|r| r.rsplit(':').next())
            .and_then(|i| i.parse::<usize>().ok());
        match (chunked, index) {
            (true, Some(i)) => {
                let name = format!("grammar-chunk:{}", i / GRAMMAR_CHUNK);
                if group.as_ref().is_some_and(|g| g.0 != name) {
                    if let Some(done) = group.take() {
                        lines.push((done.0, done.1.value(), done.2.value()));
                    }
                }
                let g = group.get_or_insert_with(|| (name, Digest::default(), Digest::default()));
                g.1.word(c);
                g.2.word(h);
            }
            _ => lines.push((s.name.clone(), c, h)),
        }
    }
    if let Some(g) = group {
        lines.push((g.0, g.1.value(), g.2.value()));
    }
    for r in resize_matrix::runs() {
        let cfg = SubjectConfig {
            resize_pull_history: r.pull,
            ..SubjectConfig::default()
        };
        let (c, h, b, k) = run_stream(Size::new(6, 12), &cfg, &[&r.setup], Some(r.to));
        total = total.saturating_add(b);
        let _ = write!(counters, "{k};");
        lines.push((r.name.clone(), c, h));
    }
    (lines, total, counters)
}

fn counters_hash(counters: &str) -> u64 {
    let mut d = Digest::default();
    d.bytes(counters.as_bytes());
    d.value()
}

/// The names the reference stores, in order: generated streams go by their place in their family, which keeps
/// the files small, and every other stream by its own name.
fn keys(lines: &Lines) -> Vec<String> {
    let (mut grammar, mut resize) = (0_usize, 0_usize);
    let place = |family: char, next: &mut usize| {
        *next += 1;
        format!("{family}{}", *next - 1)
    };
    lines
        .iter()
        .map(|(name, _, _)| match name.split(':').next() {
            Some("grammar") => place('g', &mut grammar),
            Some("resize") => place('r', &mut resize),
            _ => name.clone(),
        })
        .collect()
}

/// The half of a hash the reference stores: enough to see any change, at half the size.
fn short(hash: u64) -> String {
    format!("{:08x}", hash >> 32)
}

/// One line per stream: key, cells hash, history hash.
fn table_text(lines: &Lines) -> String {
    let mut out = String::new();
    for (key, (_, c, h)) in keys(lines).iter().zip(lines) {
        let _ = writeln!(out, "{key} {} {}", short(*c), short(*h));
    }
    out
}

fn render(lines: &Lines, total: u64, counters: &str) -> String {
    let mut out = table_text(lines);
    let _ = writeln!(out, "# size {total}");
    let _ = writeln!(out, "# counters {:016x}", counters_hash(counters));
    out
}

fn updating() -> bool {
    std::env::var_os("TILILIX_READERS_DIGEST_UPDATE").is_some()
}

/// Compares the lines with the recorded file; a mismatch names the stream and which hash moved.
fn compare_file(file: &str, lines: &Lines) -> String {
    let path = root().join("tests/data").join(file);
    if updating() {
        // The size record only exists for the corpus files; the others write bare lines.
        let text = table_text(lines);
        std::fs::write(&path, &text).expect("write the reference");
        return text;
    }
    let want = std::fs::read_to_string(&path)
        .expect("no reference: record it with TILILIX_READERS_DIGEST_UPDATE=1");
    let table: BTreeMap<&str, (&str, &str)> = want
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut p = l.split(' ');
            Some((p.next()?, (p.next()?, p.next()?)))
        })
        .collect();
    let mut bad = Vec::new();
    for (key, (n, c, h)) in keys(lines).iter().zip(lines) {
        let (c, h) = (short(*c), short(*h));
        match table.get(key.as_str()) {
            Some((wc, wh)) if *wc == c && *wh == h => {}
            Some((wc, wh)) => bad.push(format!(
                "{n}: cells {} history {}",
                if *wc == c { "same" } else { "DIFFERENT" },
                if *wh == h { "same" } else { "DIFFERENT" }
            )),
            None => bad.push(format!("{n}: not in the reference")),
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} streams differ; first: {:?}",
        bad.len(),
        lines.len(),
        bad.first()
    );
    assert_eq!(table.len(), lines.len(), "the reference has other streams");
    want
}

fn check(file: &str, shape_len: usize, grammar_count: usize, chunked: bool) {
    let (lines, total, counters) = record(shape_len, grammar_count, chunked);
    if updating() {
        let path = root().join("tests/data").join(file);
        std::fs::write(&path, render(&lines, total, &counters)).expect("write the reference");
        return;
    }
    let want = compare_file(file, &lines);
    let want_total: u64 = want
        .lines()
        .find_map(|l| l.strip_prefix("# size "))
        .and_then(|v| v.parse().ok())
        .expect("size line");
    // History must keep its content, not its bytes: the total stays within 1% of the base.
    let drift = total.abs_diff(want_total).saturating_mul(100);
    assert!(
        drift <= want_total,
        "history size {total} against {want_total}"
    );
    println!(
        "history size {total} (reference {want_total}); counters {:016x}",
        counters_hash(&counters)
    );
}

#[test]
fn readers_see_the_recorded_rows_and_history_on_the_smoke_corpus() {
    check("readers-digest-smoke.txt", 20_000, 2_000, false);
}

#[test]
#[ignore = "full tier: 20,000 grammar streams"]
fn readers_see_the_recorded_rows_and_history_on_the_full_corpus() {
    check("readers-digest-full.txt", 200_000, 20_000, true);
}

/// Fixed-seed generator, so each fuzz run is the same everywhere.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// `n` bytes, each from one draw.
    fn bytes(&mut self, n: u64) -> Vec<u8> {
        (0..n).map(|_| self.next().to_le_bytes()[3]).collect()
    }
}

const FUZZ_INPUTS: usize = 10_000;
const FUZZ_CHUNK: usize = 1_000;

/// Folds the digests of `FUZZ_INPUTS` fixed-seed inputs, one line per `FUZZ_CHUNK`, and compares them.
fn fuzz_run(file: &str, name: &str, seed: u64, one: &mut dyn FnMut(&mut Xorshift) -> (u64, u64)) {
    let mut rng = Xorshift(seed);
    let mut lines: Lines = Vec::new();
    let mut group = (Digest::default(), Digest::default());
    for i in 0..FUZZ_INPUTS {
        let (c, h) = one(&mut rng);
        group.0.word(c);
        group.1.word(h);
        if i % FUZZ_CHUNK == FUZZ_CHUNK - 1 {
            lines.push((
                format!("{name}-chunk:{}", i / FUZZ_CHUNK),
                group.0.value(),
                group.1.value(),
            ));
            group = (Digest::default(), Digest::default());
        }
    }
    compare_file(file, &lines);
}

/// Cells and history hashes of a program of steps, checkpointed after each step.
fn run_steps(size: Size, steps: &[Step]) -> (u64, u64) {
    let mut s = EngineSubject::new(size, &SubjectConfig::default());
    let (mut rows, mut hist) = (Digest::default(), Digest::default());
    for step in steps {
        match step {
            Step::Bytes(b) => s.feed(b),
            Step::Resize(r, c) => {
                let _ = s.resize(Size::new(*r, *c));
            }
        }
        live_rows(s.engine(), &mut rows);
        history(s.engine_mut(), &mut hist);
    }
    (rows.value(), hist.value())
}

#[test]
fn readers_see_the_recorded_rows_after_the_seeded_printer_fuzz_run() {
    fuzz_run(
        "readers-digest-fuzz.txt",
        "fuzz-printer",
        0x5eed_5eed_1234_5678,
        &mut |rng| {
            let n = 1 + rng.next() % 40;
            let mut data = rng.bytes(2);
            data.extend(rng.bytes(n));
            let (rows, cols, bytes) = printer_input(&data);
            let (c, h, _, _) = run_stream(
                Size::new(rows, cols),
                &SubjectConfig::default(),
                &[&bytes],
                None,
            );
            (c, h)
        },
    );
}

#[test]
fn readers_see_the_recorded_rows_after_the_seeded_screens_fuzz_run() {
    fuzz_run(
        "readers-digest-fuzz-screens.txt",
        "fuzz-screens",
        0x5c4e_e45e_ed5e_ed01,
        &mut |rng| {
            let n = 1 + rng.next() % 60;
            let mut data = rng.bytes(2);
            data.extend(rng.bytes(n));
            let (rows, cols, steps) = screens_input(&data);
            run_steps(Size::new(rows, cols), &steps)
        },
    );
}

#[test]
fn readers_see_the_recorded_rows_after_the_seeded_engine_feed_fuzz_run() {
    fuzz_run(
        "readers-digest-fuzz-feed.txt",
        "fuzz-feed",
        0xfeed_f00d_0bad_cafe,
        &mut |rng| {
            let tokens: Vec<Token> = (0..rng.next() % 24)
                .map(|_| {
                    let kind = rng.bytes(1)[0];
                    let n = rng.next() % 24;
                    (kind, rng.bytes(n))
                })
                .collect();
            let bytes = bytes_of(&tokens);
            let (c, h, _, _) =
                run_stream(Size::new(8, 20), &SubjectConfig::default(), &[&bytes], None);
            (c, h)
        },
    );
}
