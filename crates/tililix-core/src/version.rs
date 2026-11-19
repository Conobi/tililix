//! The version shown in About, answered to XTVERSION and printed by `--version`,
//! from one source.

use std::sync::OnceLock;

/// Project home, the base of every link the app opens.
pub const REPOSITORY_URL: &str = "https://github.com/Conobi/tililix";
/// Issue where translators coordinate.
pub const TRANSLATE_URL: &str = "https://github.com/Conobi/tililix/issues/1";

/// What a build without `TILILIX_VERSION` calls itself.
const DEV: &str = "dev";

/// `X.Y.Z` of a packaged release (the build's `TILILIX_VERSION`, taken from the
/// tag), or `dev` for any other build. The only version source in the program.
pub const VERSION: &str = env!("TILILIX_BUILD_VERSION");
const COMMIT: Option<&str> = option_env!("TILILIX_COMMIT");

/// `(display, link, xtversion)` for a version; exactly `dev` is a development build.
fn describe(version: &str, commit: Option<&str>) -> (String, String, String) {
    match (version == DEV, commit) {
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

/// Version for people: development builds add the commit, `dev (814a65e5)`.
pub fn display() -> String {
    describe(VERSION, COMMIT).0
}

/// [`display`] as a `&'static str`, built once, for clap's `--version`
/// (clap's `string` feature is off).
pub fn cli_version() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(display)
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

    fn row(version: &str, commit: Option<&str>) -> (String, String, String) {
        describe(version, commit)
    }

    #[test]
    fn a_release_shows_its_number_and_tag() {
        let base = REPOSITORY_URL;
        let want = (
            "1.2.3".to_owned(),
            format!("{base}/releases/tag/v1.2.3"),
            "tililix 1.2.3".to_owned(),
        );
        assert_eq!(row("1.2.3", None), want);
        assert_eq!(
            row("1.2.3", Some("814a65e5")),
            want,
            "a release ignores the commit"
        );
    }

    #[test]
    fn a_development_build_shows_dev_and_its_commit() {
        let base = REPOSITORY_URL;
        assert_eq!(
            row("dev", Some("814a65e5")),
            (
                "dev (814a65e5)".to_owned(),
                format!("{base}/commit/814a65e5"),
                "tililix dev+814a65e5".to_owned(),
            )
        );
        assert_eq!(
            row("dev", None),
            (
                "dev".to_owned(),
                format!("{base}/releases"),
                "tililix dev".to_owned()
            )
        );
    }

    #[test]
    fn the_constant_follows_the_build_environment() {
        match option_env!("TILILIX_VERSION") {
            Some(v) => assert_eq!(VERSION, v),
            None => assert_eq!(VERSION, "dev"),
        }
        assert!(VERSION == "dev" || crate::release_version::validate(VERSION).is_ok());
    }

    #[test]
    fn the_cli_text_is_the_display_text() {
        assert_eq!(cli_version(), display());
        assert!(std::ptr::eq(cli_version(), cli_version()), "computed once");
    }
}
