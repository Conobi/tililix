//! VT parse throughput benchmark.
//!
//! Measures how fast the terminal state machine can consume raw bytes
//! containing a realistic mix of text, SGR sequences, and cursor movement.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use tililix_vt::snapshot::Snapshot;
use tililix_vt::Terminal;

/// Build a realistic terminal data block mixing plain text, SGR color
/// sequences, cursor movement, and newlines.
fn generate_test_data(size: usize) -> Vec<u8> {
    let patterns: &[&[u8]] = &[
        b"Hello, world! This is a line of regular terminal output. ",
        b"\x1b[38;2;255;128;0mOrange text\x1b[0m ",
        b"\x1b[1;4mBold underline\x1b[0m ",
        b"\x1b[38;5;196mPalette red\x1b[0m ",
        b"\x1b[32mGreen\x1b[39m normal ",
        b"\x1b[A\x1b[B\x1b[C\x1b[D",
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 ",
        b"\x1b[48;2;30;30;46m\x1b[38;2;205;214;244mStyled cell\x1b[0m ",
        b"\r\n",
    ];

    let mut data = Vec::with_capacity(size);
    let mut idx = 0;
    while data.len() < size {
        data.extend_from_slice(patterns[idx % patterns.len()]);
        idx += 1;
    }
    data.truncate(size);
    data
}

fn vt_parse_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("vt_parse");

    for &size in &[64 * 1024, 256 * 1024, 1024 * 1024] {
        let data = generate_test_data(size);
        let label = format!("{}KB", size / 1024);

        group.throughput(Throughput::Bytes(size as u64));
        group.bench_with_input(BenchmarkId::new("feed", &label), &data, |b, data| {
            b.iter_with_setup(
                || Terminal::new(24, 80, 10_000).expect("terminal creation"),
                |mut term| {
                    // Feed in 8KB chunks to simulate PTY read sizes.
                    for chunk in data.chunks(8192) {
                        term.feed(chunk);
                    }
                },
            );
        });
    }

    group.finish();
}

/// Producer-side cost of the draw path: a 16 KiB slice then a refresh (dirty
/// rows only), and an idle refresh (nothing dirty).
fn snapshot_refresh(c: &mut Criterion) {
    let mut group = c.benchmark_group("snapshot");
    let slice = generate_test_data(16 * 1024);
    for &(rows, cols, label) in &[(24usize, 80usize, "80x24"), (50, 200, "200x50")] {
        group.bench_function(BenchmarkId::new("feed_16k_then_refresh", label), |b| {
            let mut term = Terminal::new(rows, cols, 10_000).expect("terminal creation");
            let render = term.render_handle();
            let mut snap = Snapshot::new();
            b.iter(|| {
                term.feed(&slice);
                let mut guard = render.lock();
                term.begin_snapshot(&mut guard, &mut snap);
                guard.finish_snapshot(&mut snap);
            });
        });
        group.bench_function(BenchmarkId::new("idle_refresh", label), |b| {
            let mut term = Terminal::new(rows, cols, 10_000).expect("terminal creation");
            term.feed(&slice);
            let render = term.render_handle();
            let mut snap = Snapshot::new();
            b.iter(|| {
                let mut guard = render.lock();
                term.begin_snapshot(&mut guard, &mut snap);
                guard.finish_snapshot(&mut snap);
            });
        });
    }
    group.finish();
}

criterion_group!(benches, vt_parse_throughput, snapshot_refresh);
criterion_main!(benches);
