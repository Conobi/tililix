//! Profile definitions and resolution.
//!
//! A profile is a named set of per-terminal settings: color scheme
//! reference, shell, icon, badge.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::color_scheme::{bundled_color_schemes, ColorScheme};
use crate::config::{ConfigWarning, CursorStyle};

/// An OpenType feature tag: exactly 4 ASCII [A-Za-z0-9]. The only way config text reaches Pango.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureTag([u8; 4]);

impl FeatureTag {
    /// `None` unless `s` is exactly four ASCII letters or digits, so no separator, quote,
    /// space or non-ASCII byte can reach a Pango feature string.
    pub fn parse(s: &str) -> Option<Self> {
        let bytes: [u8; 4] = s.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(u8::is_ascii_alphanumeric)
            .then_some(Self(bytes))
    }

    /// The tag as HarfBuzz and Pango spell it.
    pub fn bytes(&self) -> [u8; 4] {
        self.0
    }

    /// Always valid: `parse` admits ASCII only.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("a FeatureTag holds four ASCII bytes")
    }
}

impl std::fmt::Display for FeatureTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// User switches applied at most (32 − calt/liga/dlig); extras dropped with a warning.
pub const MAX_FONT_FEATURES: usize = 29;

/// Owned by the `ligatures` switch; never offered as individual feature switches.
pub const LIGATURE_TAGS: [FeatureTag; 3] = [
    FeatureTag(*b"calt"),
    FeatureTag(*b"liga"),
    FeatureTag(*b"dlig"),
];

/// At most this many shader files apply per profile; extras are dropped with a warning,
/// since each file is one full-pane draw per frame.
pub const MAX_SHADERS: usize = 16;

/// Longest shader path accepted, in bytes, the `?` marker not counted.
pub const MAX_SHADER_PATH_BYTES: usize = 4096;

/// One `custom_shaders` entry as written; `?path` makes a missing file skippable (Ghostty).
/// `raw` excludes the marker and is never expanded or canonicalised here.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ShaderPath {
    pub raw: String,
    pub optional: bool,
}

impl ShaderPath {
    /// Strips one leading `?`; rejects empty, NUL, over `MAX_SHADER_PATH_BYTES`, `~user/`,
    /// and a library name that breaks [`check_shader_name`].
    pub fn parse(entry: &str) -> Result<Self, ShaderPathError> {
        let (raw, optional) = match entry.strip_prefix('?') {
            Some(rest) => (rest, true),
            None => (entry, false),
        };
        check_shader_path(raw)?;
        if is_name_form(raw) {
            check_shader_name(entry_name(raw))?;
        }
        Ok(Self {
            raw: raw.to_owned(),
            optional,
        })
    }

    /// The library name this entry stands for, one trailing `.glsl` dropped (`crt.glsl` is
    /// `crt`); `None` for a path (it holds a `/` or starts with `~`).
    pub fn library_name(&self) -> Option<&str> {
        is_name_form(&self.raw).then(|| entry_name(&self.raw))
    }
}

/// The library folder's name inside the config directory.
pub const SHADER_LIBRARY_DIR: &str = "shaders";

/// Longest shader name, in bytes: a file name holds at most 255 (`NAME_MAX`), `.glsl` included.
pub const MAX_SHADER_NAME_BYTES: usize = 250;

/// What a library name gains to become its file name.
pub const SHADER_SUFFIX: &str = ".glsl";

/// The shader library: `<config dir>/shaders`, read flat. The caller's `config_dir` is
/// `$XDG_CONFIG_HOME/tililix`.
pub fn shader_library_dir(config_dir: &Path) -> PathBuf {
    config_dir.join(SHADER_LIBRARY_DIR)
}

/// The rules that make a name exactly one normal path component, so
/// `<library>/<name>.glsl` cannot leave the library and the name never reads as a path:
/// not empty, no NUL, no `/`, no leading `.` (which also rules out `.`, `..` and hidden
/// files), no leading `~` (an entry starting with `~` is a home path), at most
/// [`MAX_SHADER_NAME_BYTES`].
pub fn check_shader_name(name: &str) -> Result<(), ShaderPathError> {
    if name.is_empty() {
        return Err(ShaderPathError::Empty);
    }
    if name.contains('\0') {
        return Err(ShaderPathError::Nul);
    }
    if name.starts_with('.') {
        return Err(ShaderPathError::HiddenName);
    }
    if name.starts_with('~') {
        return Err(ShaderPathError::TildeName);
    }
    if name.contains('/') {
        return Err(ShaderPathError::NameSlash);
    }
    if name.len() > MAX_SHADER_NAME_BYTES {
        return Err(ShaderPathError::NameTooLong);
    }
    Ok(())
}

/// What one file name in the library folder contributes to the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryEntry {
    /// A shader, named by its stem.
    Name(String),
    /// Hidden or not `*.glsl`.
    Ignored,
    /// A `*.glsl` file whose name is not UTF-8: skipped, and worth a warning.
    NotUtf8,
    /// A visible `*.glsl` file whose stem breaks the name rules (a leading `~`): skipped, and
    /// worth a warning.
    Invalid,
}

/// Classifies a file name of the library folder; says nothing about the file's type, which
/// the caller checks.
pub fn library_entry(file_name: &std::ffi::OsStr) -> LibraryEntry {
    use std::os::unix::ffi::OsStrExt;
    let bytes = file_name.as_bytes();
    if bytes.starts_with(b".") || !bytes.ends_with(SHADER_SUFFIX.as_bytes()) {
        return LibraryEntry::Ignored;
    }
    let Some(text) = file_name.to_str() else {
        return LibraryEntry::NotUtf8;
    };
    let stem = &text[..text.len() - SHADER_SUFFIX.len()];
    match check_shader_name(stem) {
        Ok(()) => LibraryEntry::Name(stem.to_owned()),
        Err(_) => LibraryEntry::Invalid,
    }
}

/// The names among the library folder's file names, sorted case-insensitively (ties by
/// bytes, so `CRT` and `crt` keep a stable order), and how many visible `*.glsl` files were
/// skipped for a name that is not UTF-8 or breaks the name rules.
pub fn library_names(files: impl IntoIterator<Item = std::ffi::OsString>) -> (Vec<String>, usize) {
    let mut names = Vec::new();
    let mut skipped = 0;
    for file in files {
        match library_entry(&file) {
            LibraryEntry::Name(name) => names.push(name),
            LibraryEntry::NotUtf8 | LibraryEntry::Invalid => skipped += 1,
            LibraryEntry::Ignored => {}
        }
    }
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    names.dedup();
    (names, skipped)
}

/// Why a shader path is refused, at parse or at resolution time.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShaderPathError {
    #[error("empty shader path")]
    Empty,
    #[error("shader path contains a NUL byte")]
    Nul,
    #[error("shader path longer than 4096 bytes")]
    TooLong,
    #[error("`~user/` paths are not supported")]
    OtherUser,
    #[error("`~` needs $HOME")]
    NoHome,
    #[error("a shader name cannot start with `.`")]
    HiddenName,
    #[error("a shader name cannot hold `/`")]
    NameSlash,
    #[error("a shader name cannot start with `~`")]
    TildeName,
    #[error("shader name longer than 250 bytes")]
    NameTooLong,
}

/// `custom_shader_animation`: `false` | `true` | `"always"` (Ghostty's values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShaderAnimation {
    /// `false`: a shader frame only when the pane redraws for another reason.
    Off,
    /// `true`: animated while the pane has the keyboard focus in an active window.
    #[default]
    Focused,
    /// `"always"`: also animated while visible and unfocused, at the paced rate.
    Always,
}

/// A chain's identity: the profile and the shader generation it last drew.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChainKey {
    pub profile: String,
    pub generation: u64,
}

/// One app-wide generation counter (never reused) and each profile's current value.
/// A profile gets a fresh value only when it appears (added, renamed) or its
/// `custom_shaders` changed, or on `reload`; nothing else moves it.
#[derive(Debug, Default)]
pub struct ShaderGenerations {
    /// The last value handed out; the first is 1.
    next: u64,
    current: BTreeMap<String, u64>,
}

/// Keys that start and stop existing in one update.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationChange {
    pub added: Vec<ChainKey>,
    pub evicted: Vec<ChainKey>,
}

impl ShaderGenerations {
    /// No profile known yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// `old = None` seeds every profile of `new`. Deleted profiles are evicted; a changed
    /// shader list (entries, order or `?` marks) evicts the old key and adds a new one;
    /// animation-only and unrelated changes return an empty change. Keys come in profile
    /// name order.
    pub fn apply(
        &mut self,
        old: Option<&crate::config::Config>,
        new: &crate::config::Config,
    ) -> GenerationChange {
        let mut change = GenerationChange::default();
        let gone: Vec<String> = self
            .current
            .keys()
            .filter(|name| !new.profiles.contains_key(*name))
            .cloned()
            .collect();
        for profile in gone {
            if let Some(generation) = self.current.remove(&profile) {
                change.evicted.push(ChainKey {
                    profile,
                    generation,
                });
            }
        }
        let mut names: Vec<&String> = new.profiles.keys().collect();
        names.sort();
        for name in names {
            let shaders = &new.profiles[name].custom_shaders;
            let unchanged = old
                .and_then(|o| o.profiles.get(name))
                .is_some_and(|p| &p.custom_shaders == shaders);
            match self.current.get(name) {
                Some(_) if unchanged => {}
                Some(&generation) => {
                    change.evicted.push(ChainKey {
                        profile: name.clone(),
                        generation,
                    });
                    self.bump(name, &mut change);
                }
                None => self.bump(name, &mut change),
            }
        }
        change
    }

    /// "Reload Shaders": a fresh generation for `profile`; `None` when it does not exist.
    pub fn reload(&mut self, profile: &str) -> Option<GenerationChange> {
        let generation = *self.current.get(profile)?;
        let mut change = GenerationChange {
            added: Vec::new(),
            evicted: vec![ChainKey {
                profile: profile.to_owned(),
                generation,
            }],
        };
        self.bump(profile, &mut change);
        Some(change)
    }

    /// The profile's current key; reading it never moves the generation.
    pub fn key(&self, profile: &str) -> Option<ChainKey> {
        self.current.get(profile).map(|&generation| ChainKey {
            profile: profile.to_owned(),
            generation,
        })
    }

    /// Hands `profile` the next value and records it in `change.added`.
    fn bump(&mut self, profile: &str, change: &mut GenerationChange) {
        self.next += 1;
        self.current.insert(profile.to_owned(), self.next);
        change.added.push(ChainKey {
            profile: profile.to_owned(),
            generation: self.next,
        });
    }
}

/// The `custom_shaders` entry for the library shader `name`: the name itself, or with
/// `.glsl` added when the name already ends in one (an entry loses one trailing `.glsl`).
pub fn library_entry_text(name: &str) -> String {
    if name.ends_with(SHADER_SUFFIX) {
        format!("{name}{SHADER_SUFFIX}")
    } else {
        name.to_owned()
    }
}

/// An entry without a `/` that does not start with `~` names a library shader.
fn is_name_form(raw: &str) -> bool {
    !raw.contains('/') && !raw.starts_with('~')
}

/// The library name a name-form entry stands for: one trailing `.glsl` dropped, so `crt` and
/// `crt.glsl` are the same shader.
fn entry_name(raw: &str) -> &str {
    raw.strip_suffix(SHADER_SUFFIX).unwrap_or(raw)
}

/// The checks every shader path passes before it is stored or resolved.
fn check_shader_path(raw: &str) -> Result<(), ShaderPathError> {
    if raw.is_empty() {
        return Err(ShaderPathError::Empty);
    }
    if raw.contains('\0') {
        return Err(ShaderPathError::Nul);
    }
    if raw.len() > MAX_SHADER_PATH_BYTES {
        return Err(ShaderPathError::TooLong);
    }
    if raw.starts_with('~') && raw != "~" && !raw.starts_with("~/") {
        return Err(ShaderPathError::OtherUser);
    }
    Ok(())
}

/// A named terminal profile — the single source of truth for per-terminal settings.
///
/// Every per-terminal setting lives here: appearance, font, shell, scrollback.
/// Global config (`Config`) only holds window-level settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Color scheme name (references a named scheme).
    pub color_scheme: String,
    /// Cursor style for terminal rendering.
    pub cursor_style: CursorStyle,
    /// Context tint strength in `0.0..=1.0`.
    pub context_tint: f32,
    /// Pango font family name.
    pub font_family: String,
    /// Font point size, clamped to `[4.0, 72.0]`.
    pub font_size: f64,
    /// Shell command. Empty string = `$SHELL` at runtime.
    pub shell: String,
    /// Working directory. Empty string = `$HOME` at runtime.
    pub working_directory: String,
    /// Maximum scrollback lines, clamped to `[0, 500_000]`.
    pub scrollback_lines: usize,
    /// Icon name from icon theme (shown in tab header).
    pub icon: Option<String>,
    /// Bell, notification and progress settings.
    pub notifications: crate::notify::NotificationSettings,
    /// Programming ligatures (calt, liga, dlig). Off wins over every feature switch.
    pub ligatures: bool,
    /// Per-feature switches; empty = font defaults. Tags the font lacks are kept, not applied.
    pub font_features: BTreeMap<FeatureTag, bool>,
    /// Ghostty custom shaders, applied in order to the cell area; empty = none.
    pub custom_shaders: Vec<ShaderPath>,
    /// When the custom shaders animate.
    pub custom_shader_animation: ShaderAnimation,
}

impl Default for Profile {
    /// Returns the default profile with builtin values.
    fn default() -> Self {
        Self {
            color_scheme: crate::color_scheme::DEFAULT_SCHEME.to_string(),
            cursor_style: CursorStyle::Bar,
            context_tint: crate::config::DEFAULT_CONTEXT_TINT,
            font_family: "monospace".to_string(),
            font_size: 12.0,
            shell: String::new(),
            working_directory: String::new(),
            scrollback_lines: crate::config::DEFAULT_MAX_SCROLLBACK,
            icon: None,
            notifications: crate::notify::NotificationSettings::default(),
            ligatures: true,
            font_features: BTreeMap::new(),
            custom_shaders: Vec::new(),
            custom_shader_animation: ShaderAnimation::Focused,
        }
    }
}

/// Resolves which profile a pane should use.
///
/// Resolution chain:
/// 1. `manual_profile` (pane's explicit assignment) if it exists in registry
/// 2. Fall back to `default_profile` from config
/// 3. Fall back to built-in default profile
pub fn resolve_profile<'a>(
    manual_profile: Option<&str>,
    default_profile: &str,
    profiles: &'a HashMap<String, Profile>,
) -> (&'a Profile, Vec<ConfigWarning>) {
    static BUILTIN_DEFAULT: std::sync::LazyLock<Profile> =
        std::sync::LazyLock::new(Profile::default);

    let mut warnings = Vec::new();

    if let Some(name) = manual_profile {
        if let Some(p) = profiles.get(name) {
            return (p, warnings);
        }
        warnings.push(ConfigWarning::InvalidValue {
            section: "profiles".to_string(),
            key: name.to_string(),
            message: "profile not found, falling back to default".to_string(),
        });
    }

    if let Some(p) = profiles.get(default_profile) {
        return (p, warnings);
    }

    if default_profile != "default" {
        warnings.push(ConfigWarning::InvalidValue {
            section: "config".to_string(),
            key: "default_profile".to_string(),
            message: format!(
                "default profile \"{default_profile}\" not found, using built-in defaults"
            ),
        });
    }

    (&BUILTIN_DEFAULT, warnings)
}

/// Resolves a color scheme by name.
///
/// Resolution chain:
/// 1. User-defined schemes (from config.toml `[color_schemes.*]`)
/// 2. Bundled schemes
/// 3. Built-in Aci fallback
pub fn resolve_color_scheme<'a>(
    scheme_name: &str,
    user_schemes: &'a HashMap<String, ColorScheme>,
) -> (&'a ColorScheme, Vec<ConfigWarning>) {
    let mut warnings = Vec::new();

    if let Some(s) = user_schemes.get(scheme_name) {
        return (s, warnings);
    }

    if let Some(s) = bundled_color_schemes().get(scheme_name) {
        return (s, warnings);
    }

    warnings.push(ConfigWarning::InvalidValue {
        section: "color_schemes".to_string(),
        key: scheme_name.to_string(),
        message: format!(
            "color scheme \"{scheme_name}\" not found, using {}",
            crate::color_scheme::DEFAULT_SCHEME
        ),
    });

    let fallback = bundled_color_schemes()
        .get(crate::color_scheme::DEFAULT_SCHEME)
        .expect("default scheme must always be bundled");
    (fallback, warnings)
}

/// A library name (one trailing `.glsl` dropped) → `<config_dir>/shaders/<name>.glsl`; a
/// path: `~/` → `home`, relative → `config_dir`, absolute unchanged. No I/O, no
/// canonicalisation; an empty `home` counts as none.
pub fn resolve_shader_path(
    raw: &str,
    home: Option<&Path>,
    config_dir: &Path,
) -> Result<PathBuf, ShaderPathError> {
    check_shader_path(raw)?;
    if is_name_form(raw) {
        let name = entry_name(raw);
        check_shader_name(name)?;
        return Ok(shader_library_dir(config_dir).join(format!("{name}{SHADER_SUFFIX}")));
    }
    if let Some(rest) = raw.strip_prefix('~') {
        let home = home
            .filter(|h| !h.as_os_str().is_empty())
            .ok_or(ShaderPathError::NoHome)?;
        let rest = rest.trim_start_matches('/');
        return Ok(if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        });
    }
    let path = Path::new(raw);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        config_dir.join(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HexColor;
    use proptest::prelude::*;

    #[test]
    fn profile_default_references_tililix_scheme() {
        let p = Profile::default();
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
        assert!(p.shell.is_empty());
    }

    #[test]
    fn resolve_profile_manual_found() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "server".to_string(),
            Profile {
                color_scheme: "solarized-dark".to_string(),
                ..Profile::default()
            },
        );
        let (p, w) = resolve_profile(Some("server"), "default", &profiles);
        assert_eq!(p.color_scheme, "solarized-dark");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_profile_manual_not_found_falls_to_default() {
        let mut profiles = HashMap::new();
        profiles.insert("default".to_string(), Profile::default());
        let (p, w) = resolve_profile(Some("nonexistent"), "default", &profiles);
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn resolve_profile_no_manual_uses_default() {
        let mut profiles = HashMap::new();
        profiles.insert(
            "default".to_string(),
            Profile {
                color_scheme: "nord".to_string(),
                ..Profile::default()
            },
        );
        let (p, w) = resolve_profile(None, "default", &profiles);
        assert_eq!(p.color_scheme, "nord");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_profile_no_profiles_uses_builtin() {
        let profiles = HashMap::new();
        let (p, _) = resolve_profile(None, "default", &profiles);
        assert_eq!(p.color_scheme, crate::color_scheme::DEFAULT_SCHEME);
    }

    #[test]
    fn resolve_color_scheme_user_overrides_bundled() {
        let mut user = HashMap::new();
        user.insert(
            "aci".to_string(),
            ColorScheme {
                name: "aci".to_string(),
                foreground: HexColor {
                    r: 0xff,
                    g: 0x00,
                    b: 0x00,
                },
                background: HexColor { r: 0, g: 0, b: 0 },
                cursor: HexColor {
                    r: 0xff,
                    g: 0xff,
                    b: 0xff,
                },
                palette: [HexColor { r: 0, g: 0, b: 0 }; 16],
            },
        );
        let (s, w) = resolve_color_scheme("aci", &user);
        assert_eq!(s.foreground.r, 0xff);
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_color_scheme_bundled_fallback() {
        let user = HashMap::new();
        let (s, w) = resolve_color_scheme("dracula", &user);
        assert_eq!(s.name, "dracula");
        assert!(w.is_empty());
    }

    #[test]
    fn resolve_color_scheme_not_found_warns() {
        let user = HashMap::new();
        let (s, w) = resolve_color_scheme("nonexistent", &user);
        assert_eq!(s.name, crate::color_scheme::DEFAULT_SCHEME);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn feature_tags_accept_four_ascii_letters_or_digits() {
        for s in ["ss01", "zero", "cv01", "SS01", "calt", "0000"] {
            let tag = FeatureTag::parse(s).expect(s);
            assert_eq!(tag.as_str(), s);
            assert_eq!(tag.to_string(), s);
            assert_eq!(&tag.bytes(), s.as_bytes());
        }
    }

    /// Adversary: anything Pango's feature parser could read as syntax, and any
    /// four-byte string that is not four ASCII characters.
    #[test]
    fn feature_tags_reject_anything_else() {
        for s in [
            "",
            "ss0",
            "ss012",
            "ss,1",
            "ss=1",
            "ss\"1",
            "ss 1",
            " ss1",
            "ss1 ",
            "ss-1",
            "ss\n1",
            "ss\u{0}1",
            "é1x",
            "€a",
            "\u{1F600}",
            "ss01,liga",
            "ss01=0",
        ] {
            assert_eq!(FeatureTag::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn ligature_tags_and_the_switch_cap() {
        let names: Vec<&str> = LIGATURE_TAGS.iter().map(FeatureTag::as_str).collect();
        assert_eq!(names, ["calt", "liga", "dlig"]);
        assert_eq!(MAX_FONT_FEATURES, 32 - LIGATURE_TAGS.len());
        let mut sorted = vec![FeatureTag::parse("zero"), FeatureTag::parse("ss01")];
        sorted.sort();
        assert_eq!(
            sorted,
            [FeatureTag::parse("ss01"), FeatureTag::parse("zero")]
        );
    }

    #[test]
    fn ligatures_on_and_no_feature_switches_by_default() {
        let p = Profile::default();
        assert!(p.ligatures);
        assert!(p.font_features.is_empty());
        let (cfg, _) =
            crate::config::Config::from_toml("[profiles.dev]\nfont_family = \"Fira Code\"\n");
        let dev = &cfg.profiles["dev"];
        assert!(dev.ligatures && dev.font_features.is_empty());
        let (legacy, _) = crate::config::Config::from_toml("");
        let synthesized = &legacy.profiles["default"];
        assert!(synthesized.ligatures && synthesized.font_features.is_empty());
    }

    // -----------------------------------------------------------------------
    // Custom shader paths
    // -----------------------------------------------------------------------

    #[test]
    fn shader_path_strips_one_question_mark() {
        assert_eq!(
            ShaderPath::parse("a.glsl"),
            Ok(ShaderPath {
                raw: "a.glsl".into(),
                optional: false
            })
        );
        assert_eq!(
            ShaderPath::parse("?~/s/a.glsl"),
            Ok(ShaderPath {
                raw: "~/s/a.glsl".into(),
                optional: true
            })
        );
        assert_eq!(
            ShaderPath::parse("??a.glsl"),
            Ok(ShaderPath {
                raw: "?a.glsl".into(),
                optional: true
            }),
            "only the first ? is the marker"
        );
    }

    #[test]
    fn shader_path_rejects_empty_nul_long_and_other_users() {
        assert_eq!(ShaderPath::parse(""), Err(ShaderPathError::Empty));
        assert_eq!(ShaderPath::parse("?"), Err(ShaderPathError::Empty));
        assert_eq!(ShaderPath::parse("a\0.glsl"), Err(ShaderPathError::Nul));
        assert_eq!(
            ShaderPath::parse("~bob/a.glsl"),
            Err(ShaderPathError::OtherUser)
        );
        assert_eq!(ShaderPath::parse("?~bob"), Err(ShaderPathError::OtherUser));
        let longest = format!("/{}", "a".repeat(MAX_SHADER_PATH_BYTES - 1));
        assert!(ShaderPath::parse(&longest).is_ok());
        assert!(
            ShaderPath::parse(&format!("?{longest}")).is_ok(),
            "the marker does not count"
        );
        assert_eq!(
            ShaderPath::parse(&format!("{longest}a")),
            Err(ShaderPathError::TooLong)
        );
        assert_eq!(
            ShaderPath::parse(&format!("/{}", "é".repeat(2048))),
            Err(ShaderPathError::TooLong),
            "bytes, not characters"
        );
    }

    #[test]
    fn shader_path_keeps_home_absolute_and_relative_forms() {
        for raw in [
            "~",
            "~/",
            "~/s/a.glsl",
            "/etc/a.glsl",
            "s/../a.glsl",
            "a b.glsl",
            "\u{1b}[31m.glsl",
        ] {
            assert_eq!(
                ShaderPath::parse(raw).map(|p| p.raw),
                Ok(raw.to_owned()),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn resolve_shader_path_expands_home_and_joins_the_config_dir() {
        let home = Path::new("/h/ann");
        let config = Path::new("/h/ann/.config/tililix");
        let resolve = |raw| resolve_shader_path(raw, Some(home), config);
        assert_eq!(resolve("~/s/a.glsl"), Ok(PathBuf::from("/h/ann/s/a.glsl")));
        assert_eq!(resolve("~"), Ok(PathBuf::from("/h/ann")));
        assert_eq!(resolve("~/"), Ok(PathBuf::from("/h/ann")));
        assert_eq!(resolve("s/a.glsl"), Ok(config.join("s/a.glsl")));
        assert_eq!(resolve("./a.glsl"), Ok(config.join("./a.glsl")));
        assert_eq!(
            resolve("../s/a.glsl"),
            Ok(PathBuf::from("/h/ann/.config/tililix/../s/a.glsl")),
            "no canonicalisation"
        );
        assert_eq!(resolve("/etc/a.glsl"), Ok(PathBuf::from("/etc/a.glsl")));
    }

    #[test]
    fn resolve_shader_path_tilde_without_home_is_no_home() {
        let config = Path::new("/cfg");
        assert_eq!(
            resolve_shader_path("~/a.glsl", None, config),
            Err(ShaderPathError::NoHome)
        );
        assert_eq!(
            resolve_shader_path("~", None, config),
            Err(ShaderPathError::NoHome)
        );
        assert_eq!(
            resolve_shader_path("~/a.glsl", Some(Path::new("")), config),
            Err(ShaderPathError::NoHome),
            "an empty HOME is no HOME"
        );
        assert_eq!(
            resolve_shader_path("s/a.glsl", None, config),
            Ok(PathBuf::from("/cfg/s/a.glsl")),
            "only ~ needs it"
        );
        assert_eq!(
            resolve_shader_path("crt", None, config),
            Ok(PathBuf::from("/cfg/shaders/crt.glsl")),
            "nor does a name"
        );
    }

    #[test]
    fn resolve_shader_path_rejects_what_parse_rejects() {
        let (home, config) = (Some(Path::new("/h")), Path::new("/cfg"));
        assert_eq!(
            resolve_shader_path("", home, config),
            Err(ShaderPathError::Empty)
        );
        assert_eq!(
            resolve_shader_path("a\0b", home, config),
            Err(ShaderPathError::Nul)
        );
        assert_eq!(
            resolve_shader_path("~bob/a.glsl", home, config),
            Err(ShaderPathError::OtherUser)
        );
        assert_eq!(
            resolve_shader_path(&"a".repeat(MAX_SHADER_PATH_BYTES + 1), home, config),
            Err(ShaderPathError::TooLong)
        );
    }

    #[test]
    fn an_entry_without_a_slash_or_leading_tilde_is_a_library_name() {
        let name = |entry: &str| {
            ShaderPath::parse(entry)
                .expect("a valid entry")
                .library_name()
                .map(str::to_owned)
        };
        assert_eq!(name("vhs").as_deref(), Some("vhs"));
        assert_eq!(name("?cursor_tail").as_deref(), Some("cursor_tail"));
        assert_eq!(name("crt.v2").as_deref(), Some("crt.v2"));
        assert_eq!(name("x.glsl.glsl").as_deref(), Some("x.glsl"));
        assert_eq!(
            name("crt.glsl").as_deref(),
            Some("crt"),
            "one .glsl is dropped"
        );
        assert_eq!(name("?crt.glsl").as_deref(), Some("crt"));
        assert_eq!(
            name("crt.GLSL").as_deref(),
            Some("crt.GLSL"),
            "case matters"
        );
        assert_eq!(name("a b").as_deref(), Some("a b"));
        for path in [
            "a/b",
            "../x",
            "./x.glsl",
            "/etc/x.glsl",
            "~",
            "~/x.glsl",
            "s/",
        ] {
            assert_eq!(name(path), None, "{path:?} is a path");
        }
    }

    /// Adversary: names that would leave the library, hide or overflow a file name.
    #[test]
    fn shader_names_follow_the_name_rules() {
        assert_eq!(check_shader_name("vhs"), Ok(()));
        assert_eq!(check_shader_name("x.glsl"), Ok(()));
        assert_eq!(check_shader_name(""), Err(ShaderPathError::Empty));
        assert_eq!(check_shader_name("a\0b"), Err(ShaderPathError::Nul));
        assert_eq!(check_shader_name("a/b"), Err(ShaderPathError::NameSlash));
        assert_eq!(check_shader_name("~crt"), Err(ShaderPathError::TildeName));
        assert_eq!(check_shader_name("~"), Err(ShaderPathError::TildeName));
        assert_eq!(check_shader_name("a~b"), Ok(()), "only a leading ~");
        assert_eq!(check_shader_name("../x"), Err(ShaderPathError::HiddenName));
        for hidden in [".hidden", ".", "..", ".glsl"] {
            assert_eq!(
                check_shader_name(hidden),
                Err(ShaderPathError::HiddenName),
                "{hidden:?}"
            );
        }
        assert_eq!(
            check_shader_name(&"a".repeat(MAX_SHADER_NAME_BYTES)),
            Ok(())
        );
        assert_eq!(
            check_shader_name(&"a".repeat(MAX_SHADER_NAME_BYTES + 1)),
            Err(ShaderPathError::NameTooLong)
        );
        assert_eq!(
            check_shader_name(&"a".repeat(300)),
            Err(ShaderPathError::NameTooLong)
        );
        assert_eq!(
            check_shader_name(&"é".repeat(126)),
            Err(ShaderPathError::NameTooLong),
            "bytes, not characters"
        );
        // Parsing applies the rules to name entries only.
        assert_eq!(
            ShaderPath::parse(".hidden"),
            Err(ShaderPathError::HiddenName)
        );
        assert_eq!(ShaderPath::parse("?.."), Err(ShaderPathError::HiddenName));
        assert_eq!(
            ShaderPath::parse(&"a".repeat(300)),
            Err(ShaderPathError::NameTooLong)
        );
        assert!(ShaderPath::parse("./.hidden.glsl").is_ok(), "a path");
        assert!(ShaderPath::parse(&format!("/{}", "a".repeat(300))).is_ok());
    }

    #[test]
    fn resolve_shader_path_names_the_library() {
        let home = Some(Path::new("/h/ann"));
        let config = Path::new("/h/ann/.config/tililix");
        let resolve = |raw| resolve_shader_path(raw, home, config);
        let library = config.join("shaders");
        assert_eq!(shader_library_dir(config), library);
        assert_eq!(resolve("vhs"), Ok(library.join("vhs.glsl")));
        assert_eq!(resolve("crt.v2"), Ok(library.join("crt.v2.glsl")));
        assert_eq!(
            resolve("crt.glsl"),
            Ok(library.join("crt.glsl")),
            "same as \"crt\""
        );
        assert_eq!(resolve("x.glsl"), Ok(library.join("x.glsl")));
        assert_eq!(resolve("x.glsl.glsl"), Ok(library.join("x.glsl.glsl")));
        assert_eq!(resolve(".hidden.glsl"), Err(ShaderPathError::HiddenName));
        assert_eq!(resolve(".glsl"), Err(ShaderPathError::Empty));
        assert_eq!(
            resolve("../x"),
            Ok(config.join("../x")),
            "a path, as before the library"
        );
        assert_eq!(resolve("a/b"), Ok(config.join("a/b")));
        assert_eq!(resolve(".hidden"), Err(ShaderPathError::HiddenName));
        assert_eq!(resolve(".."), Err(ShaderPathError::HiddenName));
        assert_eq!(resolve(&"n".repeat(300)), Err(ShaderPathError::NameTooLong));
    }

    #[test]
    fn library_entries_are_visible_glsl_files_named_by_their_stem() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let entry = |name: &str| library_entry(OsStr::new(name));
        assert_eq!(entry("crt.glsl"), LibraryEntry::Name("crt".into()));
        assert_eq!(entry("crt.v2.glsl"), LibraryEntry::Name("crt.v2".into()));
        assert_eq!(entry("x.glsl.glsl"), LibraryEntry::Name("x.glsl".into()));
        for ignored in [
            ".crt.glsl",
            ".glsl",
            "crt.GLSL",
            "crt.frag",
            "crt",
            "glsl",
            "",
        ] {
            assert_eq!(entry(ignored), LibraryEntry::Ignored, "{ignored:?}");
        }
        assert_eq!(
            library_entry(OsStr::from_bytes(b"\xffcrt.glsl")),
            LibraryEntry::NotUtf8
        );
        assert_eq!(
            entry("~crt.glsl"),
            LibraryEntry::Invalid,
            "a leading ~ would read as a home path"
        );
        assert_eq!(
            library_entry(OsStr::from_bytes(b".\xff.glsl")),
            LibraryEntry::Ignored,
            "hidden first"
        );
        assert_eq!(
            library_entry(OsStr::from_bytes(b"\xff.frag")),
            LibraryEntry::Ignored,
            "not a shader, whatever its encoding"
        );
    }

    /// The entry the editor stores for a listed name names that file back, `x.glsl` (the
    /// file `x.glsl.glsl`) included.
    #[test]
    fn library_entry_text_round_trips_every_name() {
        for name in ["crt", "crt.v2", "x.glsl", "a b"] {
            let text = library_entry_text(name);
            let entry = ShaderPath::parse(&text).expect("a valid entry");
            assert_eq!(entry.library_name(), Some(name), "{text:?}");
        }
        assert_eq!(library_entry_text("crt"), "crt");
        assert_eq!(library_entry_text("x.glsl"), "x.glsl.glsl");
    }

    #[test]
    fn library_names_sort_case_insensitively_and_count_non_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let files = [
            "vhs.glsl",
            "crt.glsl",
            "CRT.glsl",
            "bloom.glsl",
            ".hidden.glsl",
            "notes.txt",
            "Aurora.glsl",
        ]
        .map(std::ffi::OsString::from)
        .into_iter()
        .chain([
            std::ffi::OsString::from_vec(b"\xfe.glsl".to_vec()),
            std::ffi::OsString::from("~home.glsl"),
        ]);
        let (names, skipped) = library_names(files);
        assert_eq!(names, ["Aurora", "bloom", "CRT", "crt", "vhs"]);
        assert_eq!(skipped, 2, "the non-UTF-8 name and the ~ name");
        assert_eq!(
            library_names(Vec::new()),
            (Vec::new(), 0),
            "empty by default"
        );
    }

    #[test]
    fn shader_animation_defaults_to_focused() {
        assert_eq!(ShaderAnimation::default(), ShaderAnimation::Focused);
        let p = Profile::default();
        assert!(p.custom_shaders.is_empty(), "no shaders by default");
        assert_eq!(p.custom_shader_animation, ShaderAnimation::Focused);
    }

    // -----------------------------------------------------------------------
    // Shader generations
    // -----------------------------------------------------------------------

    /// A config with one profile per `(name, shader entries)`.
    fn shader_profiles(entries: &[(&str, &[&str])]) -> crate::config::Config {
        let mut config = crate::config::Config::default();
        for (name, shaders) in entries {
            let profile = Profile {
                custom_shaders: shaders
                    .iter()
                    .map(|s| ShaderPath::parse(s).expect("a valid entry"))
                    .collect(),
                ..Profile::default()
            };
            config.profiles.insert((*name).to_owned(), profile);
        }
        config
    }

    /// The key of `profile` at `generation`.
    fn chain(profile: &str, generation: u64) -> ChainKey {
        ChainKey {
            profile: profile.to_owned(),
            generation,
        }
    }

    #[test]
    fn shader_generation_seeds_every_profile_once() {
        let config = shader_profiles(&[("dev", &["crt.glsl"]), ("plain", &[])]);
        let mut generations = ShaderGenerations::new();
        assert_eq!(
            generations.apply(None, &config),
            GenerationChange {
                added: vec![chain("dev", 1), chain("plain", 2)],
                evicted: vec![],
            }
        );
        assert_eq!(generations.key("dev"), Some(chain("dev", 1)));
        assert_eq!(generations.key("absent"), None);
    }

    #[test]
    fn shader_generation_bumps_when_the_list_changes() {
        let old = shader_profiles(&[("dev", &["crt.glsl"]), ("ops", &["vhs.glsl"])]);
        let mut generations = ShaderGenerations::new();
        generations.apply(None, &old);
        let new = shader_profiles(&[("dev", &["crt.glsl", "glow.glsl"]), ("ops", &["vhs.glsl"])]);
        assert_eq!(
            generations.apply(Some(&old), &new),
            GenerationChange {
                added: vec![chain("dev", 3)],
                evicted: vec![chain("dev", 1)],
            }
        );
        let reordered =
            shader_profiles(&[("dev", &["glow.glsl", "crt.glsl"]), ("ops", &["vhs.glsl"])]);
        assert_eq!(
            generations.apply(Some(&new), &reordered).added,
            [chain("dev", 4)],
            "order matters"
        );
        let optional =
            shader_profiles(&[("dev", &["glow.glsl", "?crt.glsl"]), ("ops", &["vhs.glsl"])]);
        assert_eq!(
            generations.apply(Some(&reordered), &optional).added,
            [chain("dev", 5)],
            "so does the ? mark"
        );
        assert_eq!(
            generations.key("ops"),
            Some(chain("ops", 2)),
            "other profiles keep theirs"
        );
    }

    #[test]
    fn shader_generation_bumps_on_add_rename_and_delete() {
        let old = shader_profiles(&[("dev", &["crt.glsl"])]);
        let mut generations = ShaderGenerations::new();
        generations.apply(None, &old);
        let added = shader_profiles(&[("dev", &["crt.glsl"]), ("new", &["crt.glsl"])]);
        assert_eq!(
            generations.apply(Some(&old), &added),
            GenerationChange {
                added: vec![chain("new", 2)],
                evicted: vec![],
            }
        );
        let renamed = shader_profiles(&[("night", &["crt.glsl"]), ("new", &["crt.glsl"])]);
        assert_eq!(
            generations.apply(Some(&added), &renamed),
            GenerationChange {
                added: vec![chain("night", 3)],
                evicted: vec![chain("dev", 1)],
            }
        );
        let deleted = shader_profiles(&[("night", &["crt.glsl"])]);
        assert_eq!(
            generations.apply(Some(&renamed), &deleted),
            GenerationChange {
                added: vec![],
                evicted: vec![chain("new", 2)],
            }
        );
        assert_eq!(generations.key("new"), None);
        assert_eq!(
            generations.apply(Some(&deleted), &renamed).added,
            [chain("new", 4)],
            "re-added under its old name: a value never used before"
        );
    }

    #[test]
    fn shader_generation_bumps_on_reload() {
        let config = shader_profiles(&[("dev", &["crt.glsl"])]);
        let mut generations = ShaderGenerations::new();
        generations.apply(None, &config);
        assert_eq!(
            generations.reload("dev"),
            Some(GenerationChange {
                added: vec![chain("dev", 2)],
                evicted: vec![chain("dev", 1)],
            })
        );
        assert_eq!(generations.key("dev"), Some(chain("dev", 2)));
        assert_eq!(generations.reload("absent"), None);
    }

    #[test]
    fn shader_generation_ignores_animation_unrelated_keys_and_spawns() {
        let old = shader_profiles(&[("dev", &["crt.glsl"])]);
        let mut generations = ShaderGenerations::new();
        generations.apply(None, &old);
        let mut new = old.clone();
        let dev = new.profiles.get_mut("dev").expect("dev");
        dev.custom_shader_animation = ShaderAnimation::Always;
        dev.font_size = 20.0;
        new.keybindings
            .insert("ctrl+shift+x".into(), "terminal.close".into());
        assert_eq!(
            generations.apply(Some(&old), &new),
            GenerationChange::default()
        );
        assert_eq!(
            generations.apply(Some(&new), &new),
            GenerationChange::default(),
            "a save that changes nothing"
        );
        // A pane spawning on, or switching to, the profile only reads its key.
        assert_eq!(generations.key("dev"), Some(chain("dev", 1)));
        assert_eq!(generations.key("dev"), Some(chain("dev", 1)));
    }

    /// One step of the generation property test.
    #[derive(Debug, Clone)]
    enum GenerationStep {
        /// Profile `p<n>` lists `k` shaders, for each `n → k`.
        Apply(BTreeMap<u8, u8>),
        Reload(u8),
    }

    /// The config a [`GenerationStep::Apply`] describes.
    fn stepped_config(profiles: &BTreeMap<u8, u8>) -> crate::config::Config {
        let mut config = crate::config::Config::default();
        for (&n, &k) in profiles {
            let shaders = (0..k)
                .map(|i| ShaderPath {
                    raw: format!("s{i}.glsl"),
                    optional: false,
                })
                .collect();
            config.profiles.insert(
                format!("p{n}"),
                Profile {
                    custom_shaders: shaders,
                    ..Profile::default()
                },
            );
        }
        config
    }

    proptest! {
        /// Any entry that parses as a name resolves to exactly one file directly inside the
        /// library, `<name>.glsl`: no traversal, whatever the text.
        #[test]
        fn a_parsed_name_never_leaves_the_library(
            text in prop_oneof![
                "[a-z./~?é \\x00-\\x1f]{0,24}",
                "\\PC{0,300}",
                Just("..".to_owned()),
                Just("x.glsl.glsl".to_owned()),
            ]
        ) {
            let config = Path::new("/cfg/tililix");
            let library = shader_library_dir(config);
            if let Ok(entry) = ShaderPath::parse(&text) {
                if let Some(name) = entry.library_name() {
                    prop_assert_eq!(check_shader_name(name), Ok(()));
                    let path = resolve_shader_path(&entry.raw, None, config)
                        .expect("a valid name resolves");
                    prop_assert_eq!(path.parent(), Some(library.as_path()));
                    let file = format!("{name}.glsl");
                    prop_assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(&file)));
                    prop_assert!(path
                        .components()
                        .all(|c| matches!(c, std::path::Component::RootDir
                            | std::path::Component::Normal(_))));
                }
            }
        }

        /// Every listed name passes the name rules and names its own file back; the list is
        /// sorted case-insensitively.
        #[test]
        fn listed_names_round_trip_and_are_sorted(
            files in proptest::collection::vec("[A-Za-z0-9._ é~-]{0,12}(\\.glsl)?", 0..24)
        ) {
            let (names, _) = library_names(files.iter().map(std::ffi::OsString::from));
            for name in &names {
                prop_assert_eq!(check_shader_name(name), Ok(()));
                let stored = ShaderPath::parse(&library_entry_text(name))
                    .expect("a listed name is a valid entry");
                prop_assert_eq!(stored.library_name(), Some(name.as_str()));
                prop_assert_eq!(
                    library_entry(std::ffi::OsStr::new(&format!("{name}.glsl"))),
                    LibraryEntry::Name(name.clone())
                );
            }
            prop_assert!(names
                .windows(2)
                .all(|w| w[0].to_lowercase() <= w[1].to_lowercase()));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Whatever happens to the profiles, a generation value is handed out
        /// once, the current key is the last one added, and an evicted key is
        /// never current.
        #[test]
        fn shader_generation_values_are_never_reused(
            steps in prop::collection::vec(
                prop_oneof![
                    prop::collection::btree_map(0u8..4, 0u8..3, 0..4)
                        .prop_map(GenerationStep::Apply),
                    (0u8..4).prop_map(GenerationStep::Reload),
                ],
                1..24,
            )
        ) {
            let mut generations = ShaderGenerations::new();
            let mut previous: Option<crate::config::Config> = None;
            let mut handed_out = std::collections::BTreeSet::new();
            for step in steps {
                let change = match step {
                    GenerationStep::Apply(profiles) => {
                        let config = stepped_config(&profiles);
                        let change = generations.apply(previous.as_ref(), &config);
                        for n in 0u8..4 {
                            let name = format!("p{n}");
                            prop_assert_eq!(
                                generations.key(&name).is_some(),
                                config.profiles.contains_key(&name)
                            );
                        }
                        previous = Some(config);
                        change
                    }
                    GenerationStep::Reload(n) => {
                        generations.reload(&format!("p{n}")).unwrap_or_default()
                    }
                };
                for key in &change.evicted {
                    prop_assert!(handed_out.contains(&key.generation));
                    prop_assert_ne!(generations.key(&key.profile), Some(key.clone()));
                }
                for key in &change.added {
                    prop_assert!(handed_out.insert(key.generation), "reused {}", key.generation);
                    prop_assert_eq!(generations.key(&key.profile), Some(key.clone()));
                }
            }
        }
    }
}
