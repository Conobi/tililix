//! Bundled test fonts behind a private fontconfig, shared by every test that touches fonts.
//! Call `init()` before the process's first Pango call; system fonts then never resolve.
//! tililix-gtk tests include this file with `#[path]`.

#![allow(dead_code)] // each including test uses a subset

use std::path::Path;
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

/// Points `FONTCONFIG_FILE` at `tests/fonts/fonts.conf`, once per process, before fontconfig
/// loads its configuration (it reads the variable on first use only).
pub fn init() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let conf = Path::new(FONTS_CONF);
        let conf = conf
            .canonicalize()
            .unwrap_or_else(|e| panic!("test fonts.conf at {}: {e}", conf.display()));
        std::env::set_var("FONTCONFIG_FILE", &conf);
    });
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
