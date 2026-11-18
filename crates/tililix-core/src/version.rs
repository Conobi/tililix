//! The version shown in About and answered to XTVERSION, from one source.

/// Project home, the base of every link the app opens.
pub const REPOSITORY_URL: &str = "https://github.com/Conobi/tililix";
/// Issue where translators coordinate.
pub const TRANSLATE_URL: &str = "https://github.com/Conobi/tililix/issues/1";

const VERSION: &str = env!("CARGO_PKG_VERSION");
const COMMIT: Option<&str> = option_env!("TILILIX_COMMIT");

/// `(display, link, xtversion)` for a version; a `-dev` version is a development build.
fn describe(version: &str, commit: Option<&str>) -> (String, String, String) {
    match (version.ends_with("-dev"), commit) {
        (false, _) => (
            version.into(),
            format!("{REPOSITORY_URL}/releases/tag/v{version}"),
            format!("tililix {version}"),
        ),
        (true, Some(c)) => (
            format!("{version} ({c})"),
            format!("{REPOSITORY_URL}/commit/{c}"),
            format!("tililix {version}+{c}"),
        ),
        (true, None) => (
            version.into(),
            format!("{REPOSITORY_URL}/releases"),
            format!("tililix {version}"),
        ),
    }
}

/// Version for people: development builds add the commit.
pub fn display() -> String {
    describe(VERSION, COMMIT).0
}

/// Page of this exact build: its release tag or commit.
pub fn link() -> String {
    describe(VERSION, COMMIT).1
}

/// Reply to the XTVERSION terminal query.
pub fn xtversion() -> String {
    describe(VERSION, COMMIT).2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_and_development_builds() {
        let base = REPOSITORY_URL;
        for (version, commit, want) in [
            (
                "0.2.0",
                None,
                (
                    "0.2.0",
                    format!("{base}/releases/tag/v0.2.0"),
                    "tililix 0.2.0",
                ),
            ),
            (
                "0.2.0-dev",
                Some("814a65e5"),
                (
                    "0.2.0-dev (814a65e5)",
                    format!("{base}/commit/814a65e5"),
                    "tililix 0.2.0-dev+814a65e5",
                ),
            ),
            (
                "0.2.0-dev",
                None,
                ("0.2.0-dev", format!("{base}/releases"), "tililix 0.2.0-dev"),
            ),
        ] {
            assert_eq!(
                describe(version, commit),
                (want.0.into(), want.1, want.2.into())
            );
        }
    }
}
