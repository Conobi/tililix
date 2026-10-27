//! Bundled test fonts behind a private fontconfig, shared by every test that touches fonts.
//! Call `init()` before the process's first Pango call; system fonts then never resolve.
//! tililix-gtk tests include this file with `#[path]`.

#![allow(dead_code)] // each including test uses a subset

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pango::prelude::*;

/// The four bundled families, sorted.
pub const FAMILIES: [&str; 4] = [
    "Cascadia Code",
    "Fira Code",
    "Fira Mono",
    "Noto Color Emoji",
];

/// The private fontconfig file; the path works from the render crate and from tililix-gtk.
const FONTS_CONF: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tililix-render/tests/fonts/fonts.conf"
);

/// Points `FONTCONFIG_FILE` at `tests/fonts/fonts.conf` (see `use_fonts_conf`).
pub fn init() {
    use_fonts_conf(Path::new(FONTS_CONF));
}

/// Points `FONTCONFIG_FILE` at `conf` before the process's first fontconfig use: fontconfig
/// reads the variable on first use only, and only from the environment (pointing Pango at a
/// configuration directly needs FFI, which tests may not use). The one copy of this for every
/// test binary; a binary uses one file, and a second, different one panics, since fontconfig
/// would never read it.
///
/// Race-free when every test of the binary calls this (or `init`) before anything else.
/// `OnceLock` blocks the other test threads until `set_var` has returned, so no thread runs C
/// code (Pango, GLib, fontconfig: the unlocked `getenv` readers) while the environment
/// changes; libtest's own reads go through `std::env`, which shares `set_var`'s lock.
pub fn use_fonts_conf(conf: &Path) {
    static SET: OnceLock<PathBuf> = OnceLock::new();
    let conf = conf
        .canonicalize()
        .unwrap_or_else(|e| panic!("test fonts.conf at {}: {e}", conf.display()));
    let set = SET.get_or_init(|| {
        std::env::set_var("FONTCONFIG_FILE", &conf);
        conf.clone()
    });
    assert_eq!(*set, conf, "one fontconfig file per test binary");
}

/// A context on its own pangocairo fontmap: gray antialias, slight hinting, hint metrics on,
/// resolution 96 × `scale` dpi, so point sizes match `FontSpec::new(.., 96.0, scale, ..)`.
pub fn context(scale: f64) -> pango::Context {
    init();
    let ctx = pangocairo::FontMap::new().create_context();
    let mut options = cairo::FontOptions::new().expect("cairo font options");
    options.set_antialias(cairo::Antialias::Gray);
    options.set_hint_style(cairo::HintStyle::Slight);
    options.set_hint_metrics(cairo::HintMetrics::On);
    pangocairo::functions::context_set_font_options(&ctx, Some(&options));
    pangocairo::functions::context_set_resolution(&ctx, 96.0 * scale);
    ctx
}
