//! Bridge from libghostty-vt's log callback to the Rust `log` facade.

use std::borrow::Cow;

/// Longest target segment kept, in bytes.
pub const TARGET_SEGMENT_CAP: usize = 64;

/// Turns arbitrary bytes into one `env_filter`-safe target segment.
///
/// ASCII letters are lowercased and every other byte outside `[a-z0-9_]`
/// becomes `_`, one output byte per input byte, capped at
/// [`TARGET_SEGMENT_CAP`]. This is the only target sanitiser: GLib domains
/// and ghostty scopes both go through it, so neither can inject `::`, `,`,
/// `=` or `/` into a target that `RUST_LOG` directives match on.
pub fn sanitize_target_segment(raw: &[u8]) -> Cow<'static, str> {
    let segment: String = raw
        .iter()
        .take(TARGET_SEGMENT_CAP)
        .map(|&byte| {
            let byte = byte.to_ascii_lowercase();
            if byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' {
                char::from(byte)
            } else {
                '_'
            }
        })
        .collect();
    Cow::Owned(segment)
}

/// `ghostty` for the default scope, else `ghostty::<sanitised scope>`.
pub fn ghostty_target(scope: &[u8]) -> Cow<'static, str> {
    if scope.is_empty() {
        Cow::Borrowed("ghostty")
    } else {
        Cow::Owned(format!("ghostty::{}", sanitize_target_segment(scope)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// 10 000 cases by default; `PROPTEST_CASES` overrides it (the mutation
    /// run lowers it).
    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(10_000)
    }

    #[test]
    fn sanitize_examples() {
        assert_eq!(sanitize_target_segment(b"Weird Scope!"), "weird_scope_");
        assert_eq!(sanitize_target_segment(b"kitty_gfx"), "kitty_gfx");
        assert_eq!(sanitize_target_segment(b"a::b,c=d/e"), "a__b_c_d_e");
        assert_eq!(sanitize_target_segment("é".as_bytes()), "__");
        assert_eq!(
            sanitize_target_segment(&[b'x'; 100]).len(),
            TARGET_SEGMENT_CAP
        );
    }

    #[test]
    fn ghostty_target_examples() {
        assert_eq!(ghostty_target(b""), "ghostty");
        assert_eq!(ghostty_target(b"stream"), "ghostty::stream");
        assert_eq!(ghostty_target(b"Weird Scope!"), "ghostty::weird_scope_");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn ghostty_target_is_namespaced(scope in proptest::collection::vec(any::<u8>(), 0..200)) {
            let target = ghostty_target(&scope);
            if target == "ghostty" {
                prop_assert!(scope.is_empty());
            } else {
                let segment = target.strip_prefix("ghostty::").expect("namespaced target");
                prop_assert!((1..=TARGET_SEGMENT_CAP).contains(&segment.len()), "{target}");
                prop_assert!(
                    segment.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                    "{target}"
                );
            }
        }
    }
}
