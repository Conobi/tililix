//! The one definition of a valid release number, shared by `build.rs` (through
//! `#[path]`) and the library's tests so they cannot disagree.

/// `raw` itself when it is exactly `X.Y.Z` (ASCII digits, no `v`, suffix or
/// whitespace); otherwise why not. Strict on purpose: the value lands in URLs,
/// package names and terminal replies.
pub fn validate(raw: &str) -> Result<&str, String> {
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() != 3 {
        return Err(format!(
            "expected X.Y.Z, found {} dot-separated part(s)",
            parts.len()
        ));
    }
    if parts
        .iter()
        .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(
            "expected X.Y.Z, each part ASCII digits only (no leading 'v', suffix or whitespace)"
                .into(),
        );
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::validate;

    #[test]
    fn accepts_three_numbers() {
        for ok in ["1.0.0", "0.0.0", "12.345.6789", "007.1.2"] {
            assert_eq!(validate(ok), Ok(ok));
        }
    }

    #[test]
    fn rejects_everything_else() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-rc1",
            "1.2.3+build",
            "1.2.3\n",
            " 1.2.3",
            "1.2.3 ",
            "1..3",
            ".2.3",
            "1.2.",
            "1.2.-3",
            "1.2.3/../x",
            "\u{ff11}.\u{ff12}.\u{ff13}",
            "1.2.3\u{1b}[0m",
            "dev",
        ] {
            assert!(validate(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn the_reason_names_the_expected_shape() {
        let why = validate("v1.2.3").unwrap_err();
        assert!(why.contains("X.Y.Z"), "{why}");
    }
}
