//! Focus reports (mode 1004): the bytes only; the gate lives in the engine.

use std::path::PathBuf;

use tililix_engine::input::focus;

#[test]
fn focus_reports_are_csi_i_and_csi_o() {
    assert_eq!(focus::encode(true), b"\x1b[I");
    assert_eq!(focus::encode(false), b"\x1b[O");
}

#[test]
fn a_report_is_three_bytes_and_starts_with_csi() {
    for gained in [true, false] {
        let bytes = focus::encode(gained);
        assert_eq!(bytes.len(), 3);
        assert_eq!(&bytes[..2], b"\x1b[");
    }
}

/// The shipped terminfo entry promises these bytes to programs (`kxIN`, `kxOUT`).
#[test]
fn the_bytes_equal_the_terminfo_kxin_and_kxout() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/terminfo/xterm-tililix-256color.terminfo");
    let text = std::fs::read_to_string(&path).expect("the terminfo source is tracked");
    let cap = |name: &str| -> Vec<u8> {
        let line = text
            .lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(name))
            .unwrap_or_else(|| panic!("{name} missing"));
        line.trim_end_matches(',')
            .replace("\\E", "\x1b")
            .into_bytes()
    };
    assert_eq!(cap("kxIN="), focus::encode(true));
    assert_eq!(cap("kxOUT="), focus::encode(false));
}
