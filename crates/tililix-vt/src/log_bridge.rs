//! Bridge from libghostty-vt's log callback to the Rust `log` facade.

use std::borrow::Cow;
use std::fmt;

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

/// Displays bytes as UTF-8, rendering each invalid byte as the text `\xNN`.
///
/// Valid UTF-8 passes through unchanged. The `\xNN` text is ordinary
/// printable output, so the logger's escaping leaves it as is.
#[derive(Debug, Clone, Copy)]
pub struct LossyBytes<'a>(pub &'a [u8]);

impl fmt::Display for LossyBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            f.write_str(chunk.valid())?;
            for byte in chunk.invalid() {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

/// Log one libghostty-vt message through the `log` facade, as target
/// `ghostty` or `ghostty::<scope>`. Messages over 2048 bytes arrive in
/// several chunks and are logged as several records.
pub fn forward(level: std::os::raw::c_int, scope: &[u8], message: &[u8]) {
    let level = match level {
        0 => log::Level::Error,
        1 => log::Level::Warn,
        2 => log::Level::Info,
        _ => log::Level::Debug,
    };
    let target = ghostty_target(scope);
    if log::log_enabled!(target: &target, level) {
        log::log!(target: &target, level, "{}", LossyBytes(message));
    }
}

/// Install [`forward`] as libghostty-vt's log callback; call once at
/// startup, after the logger and before any terminal is created.
pub fn install() -> bool {
    crate::ffi::install_log_callback()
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
            .unwrap_or(64)
    }

    #[test]
    fn sanitize_examples() {
        assert_eq!(sanitize_target_segment(b"Weird Scope!"), "weird_scope_");
        assert_eq!(sanitize_target_segment(b"kitty_gfx"), "kitty_gfx");
        assert_eq!(sanitize_target_segment(b"Gtk4_x11"), "gtk4_x11");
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

    #[test]
    fn lossy_bytes_examples() {
        assert_eq!(LossyBytes(b"plain").to_string(), "plain");
        assert_eq!(LossyBytes(b"a\xc3").to_string(), "a\\xc3");
        assert_eq!(LossyBytes(b"\xa9b").to_string(), "\\xa9b");
        assert_eq!(LossyBytes("é".as_bytes()).to_string(), "é");
        assert_eq!(LossyBytes(b"").to_string(), "");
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

        #[test]
        fn lossy_bytes_identity_on_utf8(
            bytes in proptest::collection::vec(any::<u8>(), 0..200),
            text in any::<String>(),
        ) {
            let shown = LossyBytes(&bytes).to_string();
            prop_assert!(std::str::from_utf8(shown.as_bytes()).is_ok());
            if let Ok(valid) = std::str::from_utf8(&bytes) {
                prop_assert_eq!(shown.as_str(), valid);
            }
            prop_assert_eq!(LossyBytes(text.as_bytes()).to_string(), text);
        }
    }
}
