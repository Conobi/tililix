//! Build script for the tililix binary crate.
//!
//! Sets RUNPATH on the final binary so it finds libghostty-vt.so
//! at runtime without ldconfig or LD_LIBRARY_PATH.

fn main() {
    // Compile bundled SVG icons into a GResource embedded in the binary.
    // The app icon is read from the hicolor tree that packaging installs,
    // so the embedded and installed copies cannot drift apart.
    glib_build_tools::compile_resources(
        &["resources", "../../data/icons/hicolor"],
        "resources/icons.gresource.xml",
        "tililix.gresource",
    );

    println!("cargo:rustc-link-arg=-Wl,--enable-new-dtags");

    // $ORIGIN/lib — cargo run: binary at target/release/, .so at target/release/lib/
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/lib");

    // $ORIGIN/../lib/tililix — packaged: binary at /usr/bin/, .so at /usr/lib/tililix/
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/tililix");

    // $ORIGIN/../lib — standard /usr/lib/ layout
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib");

    // $ORIGIN — flat deployment: binary and .so in same directory
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");

    // /usr/local/lib — manual install compatibility
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/local/lib");
}
