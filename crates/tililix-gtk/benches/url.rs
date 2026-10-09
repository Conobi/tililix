//! URL detection benchmarks: the cost of scanning one row's text for links.

use criterion::{criterion_group, criterion_main, Criterion};

use tililix_gtk::url_detector;

/// A short line with one URL, a long line with several, and a line with none.
fn url_detection_benchmarks(c: &mut Criterion) {
    let mut group = c.benchmark_group("url_detect");

    let short_line = "Visit https://example.com for details.";
    let long_line_urls = "Check https://example.com and https://github.com/tililix/tililix \
                          and https://docs.rs/tililix/latest/tililix/ for more info, \
                          also see www.example.org/docs for reference.";
    let no_urls =
        "This is a plain text line with no URLs whatsoever, just regular terminal output.";

    group.bench_function("short_line", |b| {
        b.iter(|| url_detector::detect_urls(short_line));
    });
    group.bench_function("long_line_multi", |b| {
        b.iter(|| url_detector::detect_urls(long_line_urls));
    });
    group.bench_function("no_urls", |b| {
        b.iter(|| url_detector::detect_urls(no_urls));
    });

    group.finish();
}

criterion_group!(benches, url_detection_benchmarks);
criterion_main!(benches);
