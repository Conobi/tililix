//! The version is a placeholder (the tag decides) and nothing may reach crates.io.

use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: PathBuf) -> toml::Table {
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .parse()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_workspace_version_is_the_placeholder_and_unpublishable() {
    let manifest = read(root().join("Cargo.toml"));
    let package = &manifest["workspace"]["package"];
    assert_eq!(package["version"].as_str(), Some("0.0.0-dev"));
    assert_eq!(package["publish"].as_bool(), Some(false));
}

#[test]
fn every_member_inherits_both() {
    let manifest = read(root().join("Cargo.toml"));
    let members = manifest["workspace"]["members"]
        .as_array()
        .expect("members");
    assert!(members.len() >= 7, "{members:?}");
    for member in members {
        let dir = member.as_str().expect("member path");
        let package = read(root().join(dir).join("Cargo.toml"))["package"].clone();
        for key in ["version", "publish"] {
            assert_eq!(
                package[key]["workspace"].as_bool(),
                Some(true),
                "{dir}: `{key}.workspace = true` missing"
            );
        }
    }
}
