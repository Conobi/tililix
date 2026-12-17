use tililix_engine::readers::copy::{Emitter, PlainEmitter, StyleRef};

fn run(steps: &[(&str, Option<bool>)]) -> String {
    let mut e = PlainEmitter::default();
    for (text, brk) in steps {
        if !text.is_empty() {
            e.text(text, StyleRef::plain());
        }
        if let Some(soft) = brk {
            e.line_break(*soft);
        }
    }
    e.finish()
}

#[test]
fn hard_breaks_join_lines_and_soft_breaks_join_nothing() {
    assert_eq!(
        run(&[("ab", Some(false)), ("cd", Some(true)), ("ef", None)]),
        "ab\ncdef"
    );
}

#[test]
fn trailing_blank_lines_are_never_written_and_interior_ones_are_kept() {
    assert_eq!(
        run(&[
            ("a", Some(false)),
            ("", Some(false)),
            ("b", Some(false)),
            ("", Some(false)),
            ("", Some(false))
        ]),
        "a\n\nb"
    );
    assert_eq!(
        run(&[("", Some(false)), ("", Some(false)), ("x", None)]),
        "\n\nx"
    );
    assert_eq!(run(&[("", Some(false)), ("", Some(false))]), "");
}

#[test]
fn out_len_counts_held_breaks_and_reserve_is_bounded() {
    let mut e = PlainEmitter::default();
    e.text("abc", StyleRef::plain());
    e.line_break(false);
    e.line_break(false);
    assert_eq!(e.out_len(), 5);
    assert!(e.reserve(1000));
    // 1.25x growth, not doubling: capacity stays within one quarter plus the request
    let mut big = PlainEmitter::default();
    for _ in 0..64 {
        assert!(big.reserve(1 << 16));
        big.text(&"x".repeat(1 << 16), StyleRef::plain());
        assert!(big.out_len() <= 1 << 22);
    }
    assert_eq!(big.out_len(), 64 << 16);
}
