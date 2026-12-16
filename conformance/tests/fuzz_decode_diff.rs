//! Fuzz targets for the SGR and OSC decoders against libghostty: every difference must be equal
//! or explained by an entry that fits the input.
//!
//! Run as a plain test: `cargo test --release --manifest-path conformance/Cargo.toml --test fuzz_decode_diff`.
//! Coverage-guided: `cargo bolero test fuzz_decode_diff::<name> --engine libfuzzer` (clang).
//! AFL++: the same targets with `--engine afl` (needs `cargo install cargo-afl`).

mod decode_diff;

use std::cell::RefCell;
use tililix_conformance::divergence::{DivergenceFile, Verdict};
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::subject::SubjectNew;
use tililix_conformance::types::SubjectConfig;

thread_local! {
    static STATE: RefCell<(OracleSubject, DivergenceFile)> = RefCell::new((
        OracleSubject::new(decode_diff::SIZE, &SubjectConfig::default()),
        DivergenceFile::parse(include_str!("../divergences.toml")).expect("divergences.toml parses"),
    ));
}

fn with_oracle(f: impl FnOnce(&mut OracleSubject, &mut DivergenceFile)) {
    STATE.with(|s| {
        let (oracle, div) = &mut *s.borrow_mut();
        f(oracle, div);
    });
}

fn never_unexplained(input: &[u8]) {
    with_oracle(|oracle, div| {
        let v = decode_diff::verdict(oracle, div, input);
        let ok = match &v {
            Verdict::Equal => true,
            Verdict::Explained(id) | Verdict::Truncated(id) => decode_diff::plausible(id, input),
            Verdict::Unexplained => false,
        };
        assert!(
            ok,
            "{:?}: {v:?}: {:?}",
            String::from_utf8_lossy(input),
            decode_diff::diffs(oracle, input)
        );
    });
}

#[test]
fn osc_payloads_never_unexplained() {
    const NUMBERS: &[&str] = &[
        "0", "2", "4", "7", "8", "9", "10", "11", "12", "104", "110", "111", "112", "133", "777",
    ];
    bolero::check!()
        .with_type::<(u8, Vec<u8>, bool)>()
        .for_each(|(n, payload, bel)| {
            let mut s = b"\x1b]".to_vec();
            s.extend_from_slice(NUMBERS[usize::from(*n) % NUMBERS.len()].as_bytes());
            s.push(b';');
            // ASCII only, no C0, so the string stays one OSC; non-ASCII payloads are in `osc_random`.
            s.extend(
                payload
                    .iter()
                    .copied()
                    .filter(|b| (0x20..0x7f).contains(b))
                    .take(300),
            );
            s.extend_from_slice(if *bel { b"\x07" } else { b"\x1b\\" });
            s.push(b'x');
            never_unexplained(&s);
        });
}

#[test]
fn sgr_params_never_unexplained() {
    bolero::check!()
        .with_type::<(Vec<u16>, u32)>()
        .for_each(|(params, seps)| {
            // Plain codes, or a complete extended-colour form for every eighth value; a colon joins
            // two plain codes only (a colon after a colour form adds a member to its group).
            let mut s = String::from("\x1b[");
            // libghostty keeps 24 parameters and the engine 32 (`csi-params-32`, a parser-level
            // difference): stay at 24 so the decoders are what differs.
            let (mut previous_plain, mut count) = (false, 0usize);
            for (i, p) in params.iter().take(12).enumerate() {
                let colour = p % 8 == 0;
                let weight = if !colour {
                    1
                } else if p % 16 == 0 {
                    3
                } else {
                    6
                };
                if count + weight > 24 {
                    break;
                }
                count += weight;
                if i > 0 {
                    let colon = previous_plain && !colour && seps >> i & 1 == 1;
                    s.push(if colon { ':' } else { ';' });
                }
                if colour {
                    let target = [38, 48, 58][usize::from(p / 8 % 3)];
                    if p % 16 == 0 {
                        s.push_str(&format!("{target};5;{}", p / 24 % 300));
                    } else {
                        s.push_str(&format!(
                            "{target}:2::{}:{}:{}",
                            p % 300,
                            p / 3 % 300,
                            p / 5 % 300
                        ));
                    }
                } else {
                    // A bare 38, 48 or 58 is a cut colour form, which only the first position can
                    // be told apart from (see `sgr-cut-colour-forms`): use the next code instead.
                    let code = p % 110;
                    s.push_str(
                        &(if matches!(code, 38 | 48 | 58) {
                            code + 1
                        } else {
                            code
                        })
                        .to_string(),
                    );
                }
                previous_plain = !colour;
            }
            s.push_str("mx");
            never_unexplained(s.as_bytes());
        });
}
