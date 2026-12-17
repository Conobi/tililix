//! The committed divergence file: well formed, owned and small.

use std::collections::BTreeSet;

use tililix_conformance::divergence::DivergenceFile;

const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/divergences.toml");

fn file() -> DivergenceFile {
    DivergenceFile::parse(&std::fs::read_to_string(PATH).expect("file")).expect("parses")
}

#[test]
fn divergence_ids_are_unique_and_kebab() {
    let mut seen = BTreeSet::new();
    for e in file().entries() {
        assert!(
            !e.id.is_empty()
                && e.id.split('-').all(|w| !w.is_empty()
                    && w.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
            "{:?} is not kebab-case",
            e.id
        );
        assert!(seen.insert(e.id.clone()), "{} appears twice", e.id);
    }
}

#[test]
fn every_entry_names_authority_and_decided() {
    for e in file().entries() {
        assert!(!e.authority.trim().is_empty(), "{} has no authority", e.id);
        let d = e.decided.as_bytes();
        assert!(
            d.len() == 10 && d[4] == b'-' && d[7] == b'-',
            "{}: decided {:?} is not a date",
            e.id,
            e.decided
        );
        assert!(
            e.theirs.as_deref().is_some_and(|t| !t.is_empty()),
            "{} has no theirs",
            e.id
        );
        assert!(
            e.ours.as_deref().is_some_and(|t| !t.is_empty()),
            "{} has no ours",
            e.id
        );
    }
}

#[test]
fn the_file_stays_under_64_kib() {
    let len = std::fs::metadata(PATH).expect("meta").len();
    assert!(len < 64 * 1024, "{len} bytes");
}
