//! The renderer never computes a character width: the engine's text layer is the one source.

use std::path::{Path, PathBuf};

/// Names that would mean a second width model in the renderer.
const FORBIDDEN: [&str; 8] = [
    "unicode_width",
    "unicode-width",
    "unicode_segmentation",
    "unicode-segmentation",
    "UnicodeWidth",
    "wcwidth",
    "wcswidth",
    "grapheme_indices",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir)
        .expect("a readable source directory")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn render_never_computes_widths() {
    let render = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tililix-render");
    let manifest =
        std::fs::read_to_string(render.join("Cargo.toml")).expect("the renderer manifest");
    let mut files = Vec::new();
    rust_files(&render.join("src"), &mut files);
    assert!(files.len() > 5, "the scan found the renderer sources");
    for word in FORBIDDEN {
        assert!(!manifest.contains(word), "tililix-render depends on {word}");
        for file in &files {
            let source = std::fs::read_to_string(file).expect("a source file");
            assert!(!source.contains(word), "{} mentions {word}", file.display());
        }
    }
}
