//! Build script for the tililix binary crate: embeds the bundled icons.
//!
//! No RUNPATH is set: libghostty-vt is linked statically, and every other
//! library is a system one found through the default search path.

fn main() {
    // Compile bundled SVG icons into a GResource embedded in the binary.
    // The app icon is read from the hicolor tree that packaging installs,
    // so the embedded and installed copies cannot drift apart.
    glib_build_tools::compile_resources(
        &["resources", "../../data/icons/hicolor"],
        "resources/icons.gresource.xml",
        "tililix.gresource",
    );
}
