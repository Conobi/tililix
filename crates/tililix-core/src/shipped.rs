//! What Tililix ships into the user's `themes/` and `shaders/` folders, and how a file found
//! there is judged against it. A file is judged by its content alone: its fingerprint is
//! looked up among every version each item has had (`data/shipped-fingerprints.txt`), so
//! nothing records what was written and a deleted file is never brought back. No file I/O:
//! the folders are tililix-gtk's.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use sha2::{Digest, Sha256};

/// Which folder a shipped item goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShippedKind {
    Theme,
    Shader,
}

impl ShippedKind {
    /// The file extension, without its dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Theme => "toml",
            Self::Shader => "glsl",
        }
    }

    /// The `<tag>/` that starts this kind's lines in the fingerprint list.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Shader => "shader",
        }
    }
}

/// One shipped file; its name in the kind's folder is `<slug>.<extension>`, and `content` is
/// the current version.
#[derive(Debug, Clone, Copy)]
pub struct ShippedItem {
    pub kind: ShippedKind,
    pub slug: &'static str,
    pub content: &'static str,
}

/// Every shipped shader as `(name, source)`, compiled in from `data/shaders/`. A test keeps it
/// equal to that folder; each name passes `check_shader_name`.
pub const BUNDLED_SHADERS: &[(&str, &str)] = &[
    (
        "fractal-worlds",
        include_str!("../../../data/shaders/fractal-worlds.glsl"),
    ),
    (
        "glitch-in",
        include_str!("../../../data/shaders/glitch-in.glsl"),
    ),
    (
        "koi-pond",
        include_str!("../../../data/shaders/koi-pond.glsl"),
    ),
    (
        "typed-flowers",
        include_str!("../../../data/shaders/typed-flowers.glsl"),
    ),
    (
        "typed-sparks",
        include_str!("../../../data/shaders/typed-sparks.glsl"),
    ),
    (
        "typewriter",
        include_str!("../../../data/shaders/typewriter.glsl"),
    ),
];

/// Every shipped item: the compiled-in themes (`color_scheme`'s table), then the shaders.
pub fn shipped_items() -> &'static [ShippedItem] {
    static ITEMS: LazyLock<Vec<ShippedItem>> = LazyLock::new(|| {
        let themes = crate::color_scheme::BUNDLED_TOML
            .iter()
            .map(|&(slug, content)| ShippedItem {
                kind: ShippedKind::Theme,
                slug,
                content,
            });
        let shaders = BUNDLED_SHADERS.iter().map(|&(slug, content)| ShippedItem {
            kind: ShippedKind::Shader,
            slug,
            content,
        });
        themes.chain(shaders).collect()
    });
    &ITEMS
}

/// A file's identity for the update: SHA-256 of its bytes.
pub type Fingerprint = [u8; 32];

/// SHA-256 of `bytes`; for themes the first line is left out when it matches `^name\s*=`, so
/// a title (Restore's "(new)" one included) never counts as an edit. A theme without such a
/// line is hashed whole.
pub fn fingerprint(kind: ShippedKind, bytes: &[u8]) -> Fingerprint {
    let hashed = match kind {
        ShippedKind::Theme => without_name_line(bytes),
        ShippedKind::Shader => bytes,
    };
    let mut fp = [0u8; 32];
    fp.copy_from_slice(&Sha256::digest(hashed));
    fp
}

/// `bytes` after its first line when that line is a `name` key, else all of `bytes`.
fn without_name_line(bytes: &[u8]) -> &[u8] {
    let (first, rest) = match bytes.iter().position(|&b| b == b'\n') {
        Some(end) => (&bytes[..end], &bytes[end + 1..]),
        None => (bytes, &[][..]),
    };
    if is_name_line(first) {
        rest
    } else {
        bytes
    }
}

/// `^name\s*=` on one line without its `\n`; `\s` is a space, tab, CR, VT or FF.
fn is_name_line(line: &[u8]) -> bool {
    line.strip_prefix(b"name").is_some_and(|after| {
        after
            .iter()
            .find(|&&b| !matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c))
            == Some(&b'=')
    })
}

/// `data/shipped-fingerprints.txt`, compiled in.
const FINGERPRINTS: &str = include_str!("../../../data/shipped-fingerprints.txt");

/// Each item's known fingerprints, oldest first, keyed by kind and slug.
type KnownVersions = HashMap<(ShippedKind, String), Vec<Fingerprint>>;

/// Parses the fingerprint list: `<tag>/<slug> <64 lowercase hex>` lines; blank lines and `#`
/// comments are skipped. Any other line is an error naming its number.
fn parse_fingerprints(text: &str) -> Result<KnownVersions, String> {
    let mut known = KnownVersions::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = || {
            format!(
                "line {}: expected `<theme|shader>/<slug> <64 lowercase hex>`, found {line:?}",
                index + 1
            )
        };
        let (key, hex) = line.split_once(' ').ok_or_else(bad)?;
        let (tag, slug) = key.split_once('/').ok_or_else(bad)?;
        let kind = match tag {
            "theme" => ShippedKind::Theme,
            "shader" => ShippedKind::Shader,
            _ => return Err(bad()),
        };
        if slug.is_empty() {
            return Err(bad());
        }
        let fp = parse_hex(hex).ok_or_else(bad)?;
        known.entry((kind, slug.to_owned())).or_default().push(fp);
    }
    Ok(known)
}

/// 64 lower-case hex digits as a fingerprint; anything else is `None`.
fn parse_hex(hex: &str) -> Option<Fingerprint> {
    let digits = hex.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut fp = [0u8; 32];
    for (byte, [high, low]) in fp.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = (nibble(*high)? << 4) | nibble(*low)?;
    }
    Some(fp)
}

/// One lower-case hex digit's value.
fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// How a user's file of a shipped item compares with what Tililix ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The current version (titles aside).
    Current,
    /// An older shipped version of this item, untouched: the launch update replaces it.
    Outdated,
    /// Edited, or written by a newer Tililix: never touched.
    Unknown,
}

/// The known versions, parsed once. A broken list (only possible if a test was skipped) is
/// logged and treated as empty, so no file is ever judged outdated.
static KNOWN: LazyLock<KnownVersions> = LazyLock::new(|| {
    parse_fingerprints(FINGERPRINTS).unwrap_or_else(|error| {
        log::error!("shipped fingerprint list: {error}; no shipped file will be updated");
        KnownVersions::new()
    })
});

/// Judges a file whose fingerprint is `fp` against `item`'s versions in
/// `data/shipped-fingerprints.txt`; another item's version is `Unknown`.
pub fn judge(item: &ShippedItem, fp: &Fingerprint) -> Verdict {
    if *fp == fingerprint(item.kind, item.content.as_bytes()) {
        return Verdict::Current;
    }
    let known = KNOWN
        .get(&(item.kind, item.slug.to_owned()))
        .is_some_and(|versions| versions.contains(fp));
    if known {
        Verdict::Outdated
    } else {
        Verdict::Unknown
    }
}

/// The side file's slug: `<slug>-new`. A test keeps it clear of every shipped slug.
pub fn side_slug(slug: &str) -> String {
    format!("{slug}-new")
}

/// The side file Restore writes beside an edited copy. For themes, line 1 becomes
/// `name = "<display name> <new_suffix>"` (a TOML basic string, so any suffix is safe), or
/// that line is added when the item has none. Its fingerprint stays the item's, because titles
/// are never hashed. Shaders have no title; their side file is the content as is. The caller
/// passes the suffix (B: the plain string "(new)").
pub fn side_file_content(item: &ShippedItem, new_suffix: &str) -> String {
    match item.kind {
        ShippedKind::Shader => item.content.to_owned(),
        ShippedKind::Theme => {
            let raw = toml::from_str::<toml::Table>(item.content)
                .ok()
                .and_then(|table| table.get("name")?.as_str().map(str::to_owned));
            let display = crate::theme_library::clean_display_name(raw.as_deref(), item.slug);
            let body = match item.content.split_once('\n') {
                Some((first, rest)) if is_name_line(first.as_bytes()) => rest,
                None if is_name_line(item.content.as_bytes()) => "",
                _ => item.content,
            };
            format!(
                "name = {}\n{body}",
                toml_basic_string(&format!("{display} {new_suffix}"))
            )
        }
    }
}

/// `text` as a TOML basic string: quotes and backslashes escaped, control characters as
/// `\uXXXX`.
fn toml_basic_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// `data/<folder>`'s `*.<ext>` files as (stem, bytes), sorted by stem.
    fn data_files(folder: &str, ext: &str) -> Vec<(String, Vec<u8>)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data")
            .join(folder);
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.expect("a folder entry").path())
            .filter(|path| path.extension().is_some_and(|e| e == ext))
            .map(|path| {
                let stem = path.file_stem().and_then(|s| s.to_str()).expect("UTF-8");
                (stem.to_owned(), std::fs::read(&path).expect("read"))
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn the_shipped_table_is_the_data_folder() {
        for (kind, folder) in [
            (ShippedKind::Theme, "themes"),
            (ShippedKind::Shader, "shaders"),
        ] {
            let mut ours: Vec<(&str, &[u8])> = shipped_items()
                .iter()
                .filter(|i| i.kind == kind)
                .map(|i| (i.slug, i.content.as_bytes()))
                .collect();
            ours.sort();
            let data = data_files(folder, kind.extension());
            let our_names: Vec<&str> = ours.iter().map(|(n, _)| *n).collect();
            let data_names: Vec<&str> = data.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(our_names, data_names, "the {folder} table");
            for ((name, compiled), (_, on_disk)) in ours.iter().zip(&data) {
                assert!(
                    *compiled == on_disk.as_slice(),
                    "{name} differs from data/{folder}"
                );
            }
        }
    }

    #[test]
    fn every_shipped_name_is_a_valid_file_name() {
        for item in shipped_items() {
            match item.kind {
                ShippedKind::Shader => {
                    assert_eq!(
                        crate::profile::check_shader_name(item.slug),
                        Ok(()),
                        "{}",
                        item.slug
                    );
                }
                ShippedKind::Theme => assert_eq!(
                    crate::theme_library::theme_slug_of(&format!("{}.toml", item.slug)),
                    Some(item.slug)
                ),
            }
        }
    }

    use sha2::{Digest, Sha256};

    /// Plain SHA-256 of `bytes`, for expected values.
    fn sha(bytes: &[u8]) -> Fingerprint {
        let mut fp = [0u8; 32];
        fp.copy_from_slice(&Sha256::digest(bytes));
        fp
    }

    #[test]
    fn only_a_first_name_line_of_a_theme_is_left_out() {
        let body: &[u8] = b"x = 1\n";
        for first in ["name = \"A\"\n", "name\t=\"B\"\r\n"] {
            let file = [first.as_bytes(), body].concat();
            assert_eq!(
                fingerprint(ShippedKind::Theme, &file),
                sha(body),
                "{first:?}"
            );
        }
        for file in [
            &b"x = 1\nname = \"A\"\n"[..],
            b" name = 1\n",
            b"names = 1\n",
            b"name\n",
        ] {
            assert_eq!(fingerprint(ShippedKind::Theme, file), sha(file), "{file:?}");
        }
        let shader: &[u8] = b"name = \"A\"\nvoid main() {}\n";
        assert_eq!(fingerprint(ShippedKind::Shader, shader), sha(shader));
    }

    #[test]
    fn every_shipped_theme_starts_with_its_name_line() {
        for item in shipped_items()
            .iter()
            .filter(|i| i.kind == ShippedKind::Theme)
        {
            let first = item.content.lines().next().unwrap_or_default();
            assert!(
                is_name_line(first.as_bytes()),
                "{}: line 1 is {first:?}",
                item.slug
            );
            let table: toml::Table =
                toml::from_str(first).unwrap_or_else(|e| panic!("{}: {e}", item.slug));
            assert!(
                table.get("name").is_some_and(toml::Value::is_str),
                "{}",
                item.slug
            );
        }
    }

    #[test]
    fn the_flowers_that_bloomed_under_the_text_are_upgraded_and_an_edited_copy_is_not() {
        let item = shipped_items()
            .iter()
            .find(|i| i.kind == ShippedKind::Shader && i.slug == "typed-flowers")
            .expect("typed-flowers ships");
        let old = parse_hex("242fb667bc1de97c78d4d9aa06c3b9a60e69e888d1fbad4cd0caf1eba9efcd89")
            .expect("a fingerprint");
        assert_eq!(judge(item, &old), Verdict::Outdated);
        let current = fingerprint(ShippedKind::Shader, item.content.as_bytes());
        assert_eq!(judge(item, &current), Verdict::Current);
        let edited = format!("{}// mine\n", item.content);
        let edited = fingerprint(ShippedKind::Shader, edited.as_bytes());
        assert_eq!(judge(item, &edited), Verdict::Unknown);
    }

    #[test]
    fn the_fingerprint_list_covers_every_data_file() {
        let known = parse_fingerprints(FINGERPRINTS).expect("the list parses");
        let mut missing = Vec::new();
        for (kind, folder) in [
            (ShippedKind::Theme, "themes"),
            (ShippedKind::Shader, "shaders"),
        ] {
            for (slug, bytes) in data_files(folder, kind.extension()) {
                let fp = fingerprint(kind, &bytes);
                if !known
                    .get(&(kind, slug.clone()))
                    .is_some_and(|v| v.contains(&fp))
                {
                    let hex: String = fp.iter().map(|b| format!("{b:02x}")).collect();
                    missing.push(format!("{}/{slug} {hex}", kind.tag()));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "append these lines to data/shipped-fingerprints.txt (lines are only ever added):\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn fingerprint_lines_are_checked() {
        let ab = "ab".repeat(32);
        let parsed = parse_fingerprints(&format!("# c\n\ntheme/a {ab}\nshader/a {ab}\n"))
            .expect("valid lines");
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[&(ShippedKind::Theme, "a".to_owned())],
            vec![[0xab; 32]]
        );
        for bad in [
            format!("theme/a {}", "AB".repeat(32)),
            format!("font/a {ab}"),
            format!("theme/ {ab}"),
            "theme/a".to_owned(),
        ] {
            assert!(parse_fingerprints(&bad).is_err(), "{bad}");
        }
    }

    /// The shipped item `slug` of `kind`.
    fn item(kind: ShippedKind, slug: &str) -> &'static ShippedItem {
        shipped_items()
            .iter()
            .find(|i| i.kind == kind && i.slug == slug)
            .unwrap_or_else(|| panic!("{slug} is shipped"))
    }

    /// An older shipped `paper.toml`: its first version differed only in lower-case colours
    /// (its fingerprint is the list's first `theme/paper` line). If `paper.toml` changes, the
    /// judge test fails here: derive the old text from another item with an older line.
    fn old_paper() -> String {
        item(ShippedKind::Theme, "paper")
            .content
            .to_ascii_lowercase()
    }

    #[test]
    fn judge_tells_current_outdated_and_unknown() {
        let paper = item(ShippedKind::Theme, "paper");
        let judged = |text: &str| judge(paper, &fingerprint(ShippedKind::Theme, text.as_bytes()));
        assert_eq!(judged(paper.content), Verdict::Current);
        assert_eq!(judged(&old_paper()), Verdict::Outdated);
        assert_eq!(
            judged(&format!("{}# mine\n", paper.content)),
            Verdict::Unknown,
            "edited"
        );
        assert_eq!(
            judged(&paper.content.replace("#F2EEDE", "#F2EEDF")),
            Verdict::Unknown,
            "from a newer build"
        );
        let nord = item(ShippedKind::Theme, "nord");
        assert_eq!(
            judge(
                nord,
                &fingerprint(ShippedKind::Theme, old_paper().as_bytes())
            ),
            Verdict::Unknown,
            "another item's version"
        );
    }

    #[test]
    fn a_title_only_edit_counts_as_untouched() {
        let paper = item(ShippedKind::Theme, "paper");
        let retitled = paper
            .content
            .replacen("name = \"Paper\"", "name = \"Mine\"", 1);
        assert_ne!(retitled, paper.content);
        assert_eq!(
            judge(paper, &fingerprint(ShippedKind::Theme, retitled.as_bytes())),
            Verdict::Current
        );
    }

    #[test]
    fn no_side_slug_is_another_shipped_slug() {
        assert_eq!(side_slug("koi-pond"), "koi-pond-new");
        for kind in [ShippedKind::Theme, ShippedKind::Shader] {
            let slugs: std::collections::HashSet<&str> = shipped_items()
                .iter()
                .filter(|i| i.kind == kind)
                .map(|i| i.slug)
                .collect();
            for slug in &slugs {
                assert!(
                    !slugs.contains(side_slug(slug).as_str()),
                    "{slug}-new is shipped too"
                );
            }
        }
    }

    #[test]
    fn a_side_file_is_the_item_retitled() {
        let synthwave = item(ShippedKind::Theme, "synthwave-84");
        let side = side_file_content(synthwave, "(new) \"q\" \\");
        let table: toml::Table = toml::from_str(&side).expect("the side file parses");
        assert_eq!(table["name"].as_str(), Some("Synthwave '84 (new) \"q\" \\"));
        let rest = |text: &str| text.split_once('\n').map(|(_, r)| r.to_owned());
        assert_eq!(rest(&side), rest(synthwave.content), "only line 1 changes");
        for theme in shipped_items()
            .iter()
            .filter(|i| i.kind == ShippedKind::Theme)
        {
            let side = side_file_content(theme, "(new)");
            assert_eq!(
                fingerprint(ShippedKind::Theme, side.as_bytes()),
                fingerprint(ShippedKind::Theme, theme.content.as_bytes()),
                "{}",
                theme.slug
            );
        }
        let koi = item(ShippedKind::Shader, "koi-pond");
        assert_eq!(side_file_content(koi, "(new)"), koi.content);
    }
}
