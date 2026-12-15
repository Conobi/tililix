//! `cargo xtask` is an alias for running this package.

#[test]
fn the_cargo_alias_runs_this_package() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../.cargo/config.toml");
    let config = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert!(
        config
            .lines()
            .any(|l| l.trim() == r#"xtask = "run --quiet --package xtask --""#),
        "alias missing in:\n{config}"
    );
}
