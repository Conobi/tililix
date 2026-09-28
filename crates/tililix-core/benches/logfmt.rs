//! Cost of the GLib writer's fast path for a debug message that `RUST_LOG`
//! disables. GTK emits these on render threads, so the path must stay cheap.

use criterion::{criterion_group, criterion_main, Criterion};
use log::LevelFilter;
use std::hint::black_box;
use tililix_core::logfmt::{writer_fast_path_drops, FatalMask, GlibSeverity};

fn glib_writer_disabled_debug(c: &mut Criterion) {
    c.bench_function("glib_writer_disabled_debug", |b| {
        b.iter(|| {
            writer_fast_path_drops(
                black_box(GlibSeverity::Debug),
                black_box(LevelFilter::Warn),
                black_box(FatalMask(0)),
            )
        })
    });
}

criterion_group!(benches, glib_writer_disabled_debug);
criterion_main!(benches);
