#[path = "corpora/gen.rs"]
mod gen;

#[test]
fn every_corpus_is_deterministic_crlf_and_the_asked_size() {
    for name in gen::NAMES {
        let a = gen::generate(name, 64 << 10);
        let b = gen::generate(name, 64 << 10);
        assert_eq!(a, b, "{name}");
        assert!(
            a.len() >= 64 << 10 && a.len() < (64 << 10) + 4_096,
            "{name}: {}",
            a.len()
        );
        assert!(
            a.windows(2).filter(|w| *w == b"\r\n").count() > 100,
            "{name}"
        );
    }
}

#[test]
fn each_corpus_has_its_shape() {
    let has = |n: &str, pat: &[u8]| {
        gen::generate(n, 32 << 10)
            .windows(pat.len())
            .any(|w| w == pat)
    };
    assert!(has("ls", b"\x1b[01;34m"));
    assert!(has("git", b"commit "));
    assert!(has("bat", "│".as_bytes()));
    assert!(gen::generate("cjk", 32 << 10).iter().any(|b| *b >= 0xE3));
    assert_eq!(gen::generate("yes", 1_000)[..4], *b"y\r\ny");
}
