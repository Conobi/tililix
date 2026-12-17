//! The one-pass CSI loop does constant work per sequence on hostile floods.
use super::Rec;
use crate::parser::{Parser, ValidatedLimits};

/// Parameter writes `csi_one_pass` made while one feed of `bytes` ran.
fn steps(bytes: &[u8]) -> u64 {
    crate::parser::machine::CSI_PARAM_STEPS.with(|c| c.set(0));
    Parser::new().feed(bytes, &ValidatedLimits::DEFAULT, &mut Rec::default());
    crate::parser::machine::CSI_PARAM_STEPS.with(|c| c.get())
}

#[test]
fn csi_work_is_constant_per_sequence_on_hostile_floods() {
    // Hard bound: at most 33 parameter steps per sequence; a missing final byte costs no re-scan.
    let n = 2000u64;
    let semis = b"\x1b[;;;;;;;;H".repeat(n as usize);
    let open = b"\x1b[".repeat(n as usize);
    let alt = b"\x1b[1;2H\x1b[".repeat(n as usize);
    let long = [b"\x1b[".as_slice(), &b"1;".repeat(40), b"H"]
        .concat()
        .repeat(n as usize);
    for (name, bytes, seqs) in [
        ("semis", semis, n),
        ("open", open, n),
        ("alt", alt, 2 * n),
        ("long", long, n),
    ] {
        let used = steps(&bytes);
        assert!(used <= 33 * seqs, "{name}: {used} steps");
        assert!(used > 0 || name == "open", "{name}: non-vacuous");
    }
}
