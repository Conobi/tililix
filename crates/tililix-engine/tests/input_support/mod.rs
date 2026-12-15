//! Generators shared by the input tests: strings dense in what the encoders must neutralise.

#![allow(dead_code)]

use proptest::prelude::*;

/// One scalar of a hostile text: ESC, C0, DEL, C1, marker fragments, harmless text, anything.
// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
pub fn hostile_char() -> impl Strategy<Value = char> {
    prop_oneof![
        3 => Just('\u{1b}'),
        2 => proptest::char::range('\u{0}', '\u{1f}'),
        1 => Just('\u{7f}'),
        3 => proptest::char::range('\u{80}', '\u{9f}'),
        4 => prop::sample::select(vec![
            '[', ']', '2', '0', '1', '~', 'a', ' ', 'é', '\u{2028}', '日', '\u{a0}', 'Â',
        ]),
        1 => any::<char>(),
    ]
}

/// Up to 96 hostile scalars.
pub fn hostile_string() -> impl Strategy<Value = String> {
    proptest::collection::vec(hostile_char(), 0..96).prop_map(|v| v.into_iter().collect())
}

/// Property-test case count: 10,000 locally, `PROPTEST_CASES` in the long job.
pub fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000)
}
