//! The grammar generator: coverage of every supported row, bounds and determinism.

use tililix_conformance::grammar::{row_counts, stream, Options, MAX_BYTES, SEED};

#[test]
fn the_same_seed_gives_the_same_stream() {
    for i in [0usize, 1, 17, 1999] {
        assert_eq!(
            stream(SEED, i, Options::default()),
            stream(SEED, i, Options::default())
        );
    }
    assert_ne!(
        stream(SEED, 1, Options::default()),
        stream(SEED + 2, 1, Options::default())
    );
}

#[test]
fn a_stream_never_exceeds_its_caps() {
    for i in 0..300 {
        for allow in [false, true] {
            let s = stream(SEED, i, Options { allow_fired: allow });
            assert!(s.len() <= MAX_BYTES, "stream {i}: {} bytes", s.len());
        }
    }
}

#[test]
fn excluded_triggers_are_not_generated() {
    for i in 0..500 {
        let s = stream(SEED, i, Options::default());
        let text = String::from_utf8_lossy(&s);
        assert!(!text.contains("cut\x1bM"), "stream {i} holds a cut string");
    }
    let any = (0..500).any(|i| {
        String::from_utf8_lossy(&stream(SEED, i, Options { allow_fired: true }))
            .contains("cut\x1bM")
    });
    assert!(any, "--grammar-allow-fired never produces a cut string");
}

#[test]
fn grammar_covers_every_row() {
    let counts = row_counts(SEED, 2000, Options::default());
    let thin: Vec<String> = counts
        .iter()
        .filter(|(_, n)| *n < 50)
        .map(|(id, n)| format!("{id}={n}"))
        .collect();
    println!("{counts:?}");
    assert_eq!(counts.len(), 143);
    assert!(
        thin.is_empty(),
        "rows in fewer than 50 of 2000 streams: {thin:?}"
    );
}
