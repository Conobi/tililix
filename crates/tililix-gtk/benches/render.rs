//! Render frame time and URL detection benchmarks.
//!
//! Measures the wall-clock cost of rendering a terminal frame at various
//! grid sizes using an offscreen Cairo surface, and the cost of URL
//! detection on terminal row text.

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use pangocairo::prelude::FontMapExt;

use tililix_core::CursorStyle;
use tililix_gtk::renderer::{RenderParams, TerminalRenderer};
use tililix_gtk::url_detector;
use tililix_vt::Terminal;

/// Fill a terminal with representative content: mixed text, colors, bold/italic.
fn fill_terminal(term: &mut Terminal, rows: usize, cols: usize) {
    for row in 0..rows {
        let line_type = row % 4;
        match line_type {
            0 => {
                // Plain text line.
                let text: String = (0..cols).map(|c| (b'A' + (c % 26) as u8) as char).collect();
                term.feed(text.as_bytes());
            }
            1 => {
                // Colored text with SGR.
                let segment = format!("\x1b[38;2;255;{};0m{}\x1b[0m", row % 256, "X".repeat(cols));
                term.feed(segment.as_bytes());
            }
            2 => {
                // Bold + italic.
                let segment = format!("\x1b[1;3m{}\x1b[0m", "B".repeat(cols));
                term.feed(segment.as_bytes());
            }
            3 => {
                // Mixed styles within a line.
                let half = cols / 2;
                let segment = format!(
                    "\x1b[4m{}\x1b[0m\x1b[9m{}\x1b[0m",
                    "U".repeat(half),
                    "S".repeat(cols - half)
                );
                term.feed(segment.as_bytes());
            }
            _ => unreachable!(),
        }
        if row < rows - 1 {
            term.feed(b"\r\n");
        }
    }
}

/// Create a headless Pango context via pangocairo's font map.
fn headless_pango_context() -> pango::Context {
    let font_map = pangocairo::FontMap::default();
    font_map.create_context()
}

fn render_benchmarks(c: &mut Criterion) {
    let mut group = c.benchmark_group("render");

    let configs: &[(usize, usize, &str)] = &[
        (80, 24, "80x24"),
        (200, 50, "200x50"),
        (300, 100, "300x100"),
    ];

    for &(cols, rows, label) in configs {
        let pango_ctx = headless_pango_context();
        let mut renderer = TerminalRenderer::new(&pango_ctx, "Monospace", 11.0);

        let cw = renderer.cell_width();
        let ch = renderer.cell_height();
        let width = (cols as f64 * cw).ceil() as i32;
        let height = (rows as f64 * ch).ceil() as i32;

        let mut term = Terminal::new(rows, cols, tililix_core::DEFAULT_MAX_SCROLLBACK)
            .expect("terminal creation");
        fill_terminal(&mut term, rows, cols);

        group.bench_with_input(BenchmarkId::new("frame", label), &(), |b, _| {
            b.iter(|| {
                let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height)
                    .expect("surface creation");
                let ctx = cairo::Context::new(&surface).expect("cairo context");

                let (cursor_row, cursor_col) = term.cursor().unwrap_or((0, 0));
                let cursor_visible = term.cursor_visible();
                let screen = term.screen();

                let params = RenderParams {
                    cursor_row,
                    cursor_col,
                    cursor_visible,
                    cursor_style: CursorStyle::Block,
                    width: width as f64,
                    height: height as f64,
                    selection: None,
                    hovered_url: None,
                    viewport_top: 0,
                    // Benchmark the ordinary path: a focused pane draws no dim
                    // overlay, matching `bg_dim: if focused { 0.0 } else { 0.15 }`
                    // in the terminal widget's draw function.
                    bg_dim: 0.0,
                };

                renderer.render(
                    &ctx,
                    &pango_ctx,
                    screen,
                    &params,
                    std::ptr::null_mut(),
                    None,
                );
            });
        });
    }

    group.finish();
}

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

criterion_group!(benches, render_benchmarks, url_detection_benchmarks);
criterion_main!(benches);
