//! Nerd Font icons for every font: the icon range table, the family list runs are shaped with
//! (the user's font, then "Symbols Nerd Font Mono"), and the private fontconfig configuration
//! that gives the renderer's own font maps that font and its rules. GTK's default font map
//! never sees it.

use std::cell::RefCell;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Mutex, PoisonError};

/// The icon font's family; also the name a system copy is found by.
pub const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";

/// Symbols Nerd Font Mono 3.5.1's coverage without its text symbols (U+2630, 2665, 26A1,
/// 276C–2771), which text fonts draw: exactly its character map minus those, which a test
/// checks against the vendored file. Sorted, inclusive. The icon font's charset is cut to
/// these ranges; which glyphs are fitted is Ghostty's rule (`fit::fit_flags`), not this table.
pub const ICON_RANGES: &[(char, char)] = &[
    ('\u{23FB}', '\u{23FE}'),   // IEC power symbols
    ('\u{2B58}', '\u{2B58}'),   // IEC power symbols
    ('\u{E000}', '\u{E00A}'),   // Pomicons
    ('\u{E0A0}', '\u{E0A3}'),   // Powerline
    ('\u{E0B0}', '\u{E0C8}'),   // Powerline separators and extras
    ('\u{E0CA}', '\u{E0CA}'),   // Powerline extras
    ('\u{E0CC}', '\u{E0D2}'),   // Powerline extras
    ('\u{E0D4}', '\u{E0D4}'),   // Powerline extras
    ('\u{E0D6}', '\u{E0D7}'),   // Powerline extras
    ('\u{E200}', '\u{E2A9}'),   // Font Awesome extension
    ('\u{E300}', '\u{E3E3}'),   // Weather Icons
    ('\u{E5FA}', '\u{E6BB}'),   // Seti-UI + custom
    ('\u{E700}', '\u{E958}'),   // Devicons
    ('\u{EA60}', '\u{EA88}'),   // Codicons
    ('\u{EA8A}', '\u{EA8C}'),   // Codicons
    ('\u{EA8F}', '\u{EAC7}'),   // Codicons
    ('\u{EAC9}', '\u{EAC9}'),   // Codicons
    ('\u{EACC}', '\u{EB09}'),   // Codicons
    ('\u{EB0B}', '\u{EB4E}'),   // Codicons
    ('\u{EB50}', '\u{EC5E}'),   // Codicons
    ('\u{EC60}', '\u{EC84}'),   // Codicons
    ('\u{ED00}', '\u{EFCF}'),   // Font Awesome (v3 relocated part)
    ('\u{F000}', '\u{F385}'),   // Font Awesome, Font Logos
    ('\u{F400}', '\u{F533}'),   // Octicons
    ('\u{F0001}', '\u{F1AF0}'), // Material Design
];

/// True for the codepoints the icon font supplies.
pub fn is_nerd_icon(c: char) -> bool {
    ICON_RANGES
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// The family list runs are shaped with: `"{resolved},Symbols Nerd Font Mono,{user}"`. The
/// font fontconfig loaded for the user's string keeps every glyph it has, the icon font beats
/// every other fallback, and the user's own fallback chain (a generic name, a second family)
/// follows. `user` is dropped when it is blank or names `resolved` (`same_family`).
///
/// Pango splits a family list at every comma and has no escape, so a `resolved` name holding
/// one would become two names matching nothing; it is left out, and `user`, which fontconfig
/// resolved to it, leads instead: `"{user},Symbols Nerd Font Mono"`.
pub fn shaping_family(resolved: &str, user: &str) -> String {
    let user = user.trim();
    if resolved.contains(',') {
        if user.is_empty() {
            return SYMBOLS_FAMILY.to_owned();
        }
        return format!("{user},{SYMBOLS_FAMILY}");
    }
    if user.is_empty() || same_family(user, resolved) {
        format!("{resolved},{SYMBOLS_FAMILY}")
    } else {
        format!("{resolved},{SYMBOLS_FAMILY},{user}")
    }
}

/// Fontconfig's family comparison: ASCII case and blanks ignored ("SymbolsNerdFontMono" is
/// "Symbols Nerd Font Mono").
pub(crate) fn same_family(a: &str, b: &str) -> bool {
    let folded = |name: &str| {
        name.chars()
            .filter(|&c| c != ' ')
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    folded(a) == folded(b)
}

/// Symbols Nerd Font Mono 3.5.1, the upstream file unmodified; `fonts/MANIFEST.toml` pins its
/// SHA-256.
#[cfg(feature = "bundled-nerd-symbols")]
const BUNDLED_FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/fonts/SymbolsNerdFontMono-Regular.ttf"
));

/// An open font file and the `/proc/self/fd/N` path fontconfig and Pango read it through. Never
/// dropped once stored: a font map may reopen the path at any time.
struct FontFile {
    _fd: OwnedFd,
    path: String,
}

/// `created` as a `FontFile` once its `/proc/self/fd` path resolves. On any error, one warning
/// and None: Tililix then runs without the icon font.
fn open_font(created: std::io::Result<OwnedFd>) -> Option<FontFile> {
    let opened = created.and_then(|fd| {
        let path = format!("/proc/self/fd/{}", fd.as_raw_fd());
        std::fs::metadata(&path)?;
        Ok(FontFile { _fd: fd, path })
    });
    match opened {
        Ok(file) => Some(file),
        Err(err) => {
            log::warn!("Nerd Font icon font unavailable, running without it: {err}");
            None
        }
    }
}

/// The built-in font's path: one sealed memfd per process, made on first use and kept open.
#[cfg(feature = "bundled-nerd-symbols")]
fn font_path() -> Option<String> {
    static BUNDLED: std::sync::OnceLock<Option<FontFile>> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| open_font(crate::ffi::sealed_memfd(c"tililix-symbols", BUNDLED_FONT)))
        .as_ref()
        .map(|file| file.path.clone())
}

/// An installed copy's path: the file the current configuration loads for the family (the
/// copy every other application gets, the newest when several are installed), opened once
/// per distinct path and added by its `/proc/self/fd/N` path. The private config then scans
/// it with its own rules and can reject the cached pattern of the same file. None when no
/// copy is installed.
#[cfg(not(feature = "bundled-nerd-symbols"))]
fn font_path() -> Option<String> {
    use std::path::PathBuf;
    static OPENED: Mutex<Vec<(PathBuf, FontFile)>> = Mutex::new(Vec::new());
    let source = crate::ffi::fc_current_family_file(SYMBOLS_FAMILY)?;
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, file)) = opened.iter().find(|(path, _)| *path == source) {
        return Some(file.path.clone());
    }
    let file = open_font(std::fs::File::open(&source).map(OwnedFd::from))?;
    let path = file.path.clone();
    opened.push((source, file));
    Some(path)
}

/// The private configuration of this thread's font maps and the change it was built for.
/// `config` is None when building it failed: maps then keep fontconfig's own.
struct Shared {
    config: Option<crate::ffi::FcConfig>,
    generation: u64,
}

thread_local! {
    /// One private configuration for every font system of the thread (the app's, the font
    /// picker's preview): building one costs tens of ms, and every system must see the same
    /// fonts. Font maps are single-thread objects, so a thread-local needs no lock.
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// Attaches this thread's private configuration (default load honouring FONTCONFIG_FILE,
/// rules, the bundled or, feature off, the system icon font) to `map`, building it on first
/// use. With `stale`, the caller held generation `stale` and fontconfig changed: the first
/// system to report the change builds a new configuration, every other one gets that new one.
/// Returns the attached generation, the caller's `stale` for its next change. Failures are
/// logged once each; `map` then keeps fontconfig's own configuration.
pub(crate) fn attach_private_config(map: &pango::FontMap, stale: Option<u64>) -> u64 {
    SHARED.with(|shared| {
        let mut shared = shared.borrow_mut();
        let rebuild = match (shared.as_ref(), stale) {
            (None, _) => true,
            (Some(current), Some(stale)) => current.generation == stale,
            (Some(_), None) => false,
        };
        if rebuild {
            let generation = shared.as_ref().map_or(0, |old| old.generation + 1);
            *shared = Some(Shared {
                config: build_config(),
                generation,
            });
        }
        let current = shared.as_ref().expect("built above when absent");
        if let Some(config) = &current.config {
            if !config.attach(map) {
                warn_once(
                    "the renderer's font map is not a fontconfig font map; Nerd Font icons come \
                     from the system's fonts",
                );
            }
        }
        current.generation
    })
}

/// A new private configuration with the icon font, or None (logged) when fontconfig fails.
fn build_config() -> Option<crate::ffi::FcConfig> {
    #[cfg(test)]
    tests::BUILDS.with(|builds| builds.set(builds.get() + 1));
    private_config(font_path().as_deref())
        .inspect_err(|step| warn_once(step))
        .ok()
}

/// Fontconfig's default configuration plus `rules_xml(font)`. Its fonts are built after the
/// rules so `<selectfont>` filters them, then `font` is added as an application font. When
/// fontconfig refuses `font`, the configuration is built again without its rules: the pin
/// would otherwise reject every system copy too and leave no icon at all. Err names the step
/// fontconfig refused.
fn private_config(font: Option<&str>) -> Result<crate::ffi::FcConfig, &'static str> {
    let Some(path) = font else {
        return config_with_rules(None);
    };
    let config = config_with_rules(Some(path))?;
    if config.add_font_file(path) {
        return Ok(config);
    }
    warn_once(
        "fontconfig refused the icon font file; Nerd Font icons come from the system's fonts",
    );
    config_with_rules(None)
}

/// `step`, the fontconfig step that failed, with what the renderer does instead.
macro_rules! failed {
    ($step:literal) => {
        concat!(
            $step,
            "; the renderer uses fontconfig's own configuration and Nerd Font icons come from \
             the system's fonts"
        )
    };
}

/// Fontconfig's default configuration with `rules_xml(font)` parsed and its fonts built.
fn config_with_rules(font: Option<&str>) -> Result<crate::ffi::FcConfig, &'static str> {
    let config = crate::ffi::FcConfig::load()
        .ok_or(failed!("fontconfig could not load its configuration"))?;
    if !config.parse(&rules_xml(font)) {
        return Err(failed!("fontconfig rejected the icon font rules"));
    }
    #[cfg(test)]
    if let Some(xml) = tests::EXTRA_RULES.with(|extra| extra.borrow().clone()) {
        assert!(config.parse(&xml), "test rules:\n{xml}");
    }
    if !config.build_fonts() {
        return Err(failed!("fontconfig could not build its font list"));
    }
    Ok(config)
}

/// Logs `problem` as a warning the first time this process meets it.
fn warn_once(problem: &'static str) {
    static WARNED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(PoisonError::into_inner);
    if !warned.contains(&problem) {
        warned.push(problem);
        log::warn!("{problem}");
    }
}

/// Head of a fontconfig configuration document.
const RULES_HEADER: &str =
    "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n";

/// The private config's rules for the icon font: no synthesis. With `font_path`, it adds the
/// charset cut and the pin too. `font_path` is a `/proc/self/fd/N` path, so it needs no XML
/// escaping.
fn rules_xml(font_path: Option<&str>) -> String {
    let mut xml = String::from(RULES_HEADER);
    xml.push_str(&no_synthesis_rule());
    if let Some(path) = font_path {
        xml.push_str(&charset_rule(path));
        xml.push_str(&pin_rule(path));
    }
    xml.push_str("</fontconfig>\n");
    xml
}

/// Embolden off and an identity matrix for the icon font. It is parsed after the system's
/// synthetic bold and oblique rules, so bold and italic runs draw plain icons.
fn no_synthesis_rule() -> String {
    format!(
        "<match target=\"font\"><test name=\"family\"><string>{SYMBOLS_FAMILY}</string></test>\
         <edit name=\"embolden\" mode=\"assign\"><bool>false</bool></edit>\
         <edit name=\"matrix\" mode=\"assign\"><matrix><double>1</double><double>0</double>\
         <double>0</double><double>1</double></matrix></edit></match>\n"
    )
}

/// Cuts the charset of the copy at `path` to `ICON_RANGES` when it is scanned, so ♥ ❯ ☰ keep
/// coming from text fonts. The `file` test keeps the rule off every font fontconfig puts in
/// its shared on-disk cache. Without it, a cache built by Tililix would carry the cut charset
/// into every other application.
fn charset_rule(path: &str) -> String {
    let outside: String = outside_icon_ranges()
        .iter()
        .map(|(lo, hi)| format!("<range><int>{lo}</int><int>{hi}</int></range>"))
        .collect();
    format!(
        "<match target=\"scan\"><test name=\"family\"><string>{SYMBOLS_FAMILY}</string></test>\
         <test name=\"file\"><string>{path}</string></test>\
         <edit name=\"charset\" mode=\"assign\"><minus><name>charset</name>\
         <charset>{outside}</charset></minus></edit></match>\n"
    )
}

/// Rejects every font of the icon family but the copy at `path`. A system copy's cached,
/// uncut pattern would otherwise win ties against it.
fn pin_rule(path: &str) -> String {
    format!(
        "<selectfont><acceptfont><pattern><patelt name=\"file\"><string>{path}</string></patelt>\
         </pattern></acceptfont><rejectfont><pattern><patelt name=\"family\">\
         <string>{SYMBOLS_FAMILY}</string></patelt></pattern></rejectfont></selectfont>\n"
    )
}

/// The codepoint ranges not in `ICON_RANGES`, over U+0000–10FFFF, sorted and inclusive.
fn outside_icon_ranges() -> Vec<(u32, u32)> {
    let mut outside = Vec::with_capacity(ICON_RANGES.len() + 1);
    let mut next = 0u32;
    for &(lo, hi) in ICON_RANGES {
        if u32::from(lo) > next {
            outside.push((next, u32::from(lo) - 1));
        }
        next = u32::from(hi) + 1;
    }
    if next <= u32::from(char::MAX) {
        outside.push((next, u32::from(char::MAX)));
    }
    outside
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::{Mutex, Once, PoisonError};

    use pango::prelude::*;

    use super::*;
    use crate::font::fonts::{font_common, FaceSet};
    use crate::font::raster;
    use crate::font::registry::GridHandle;
    use crate::font::shape::{CellInput, CellKind};
    use crate::font::system::FontSystem;
    use crate::types::{
        CellMetrics, FeatureSetId, FontId, FontRenderOptions, FontSpec, FontStyle, GlyphFlags,
        GlyphKey, HintStyle,
    };

    thread_local! {
        /// Private configurations this thread built (`build_config`).
        pub(super) static BUILDS: Cell<u32> = const { Cell::new(0) };
        /// A configuration document `config_with_rules` parses after its own rules.
        pub(super) static EXTRA_RULES: std::cell::RefCell<Option<String>> =
            const { std::cell::RefCell::new(None) };
    }

    /// (level, target, message) of every record since the capture was installed.
    static CAPTURED: Mutex<Vec<(log::Level, String, String)>> = Mutex::new(Vec::new());

    /// Records every log record into `CAPTURED`.
    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            CAPTURED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((
                    record.level(),
                    record.target().to_owned(),
                    record.args().to_string(),
                ));
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture;

    /// Installs the capturing logger once; no other test of this binary installs one.
    fn capture_logs() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            log::set_logger(&CAPTURE).expect("the only logger of the lib tests");
            log::set_max_level(log::LevelFilter::Warn);
        });
    }

    /// The glyph `c` shapes to alone with `desc` on `ctx`.
    fn glyph_of(ctx: &pango::Context, desc: &pango::FontDescription, c: char) -> u32 {
        let text = c.to_string();
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontDesc::new(desc));
        let len = i32::try_from(text.len()).expect("one char");
        let items = pango::itemize(ctx, &text, 0, len, &attrs, None);
        let mut glyphs = pango::GlyphString::new();
        pango::shape(
            &text,
            items.first().expect("one item").analysis(),
            &mut glyphs,
        );
        glyphs.glyph_info().first().expect("one glyph").glyph()
    }

    #[test]
    fn icon_ranges_are_sorted_and_disjoint() {
        assert!(
            ICON_RANGES.iter().all(|&(lo, hi)| lo <= hi),
            "{ICON_RANGES:?}"
        );
        assert!(
            ICON_RANGES.windows(2).all(|pair| pair[0].1 < pair[1].0),
            "{ICON_RANGES:?}"
        );
    }

    #[test]
    fn nerd_icons_are_the_table_without_text_symbols() {
        let icons = [
            '\u{23FB}',
            '\u{23FE}',
            '\u{2B58}',
            '\u{E000}',
            '\u{E00A}',
            '\u{E0A0}',
            '\u{E0A3}',
            '\u{E0B0}',
            '\u{E0D7}',
            '\u{E200}',
            '\u{E3E3}',
            '\u{E5FA}',
            '\u{E958}',
            '\u{EA60}',
            '\u{EC84}',
            '\u{ED00}',
            '\u{EFCF}',
            '\u{F013}',
            '\u{F385}',
            '\u{F400}',
            '\u{F533}',
            '\u{F0001}',
            '\u{F1AF0}',
        ];
        let others = [
            'a',
            ' ',
            '\u{23FA}',
            '\u{23FF}',
            '\u{2630}',
            '\u{2665}',
            '\u{26A1}',
            '\u{276C}',
            '\u{276F}',
            '\u{2771}',
            '\u{2B57}',
            '\u{E00B}',
            '\u{E0A4}',
            '\u{E0AF}',
            '\u{E0D8}',
            '\u{E5F9}',
            '\u{F534}',
            '\u{F600}',
            '\u{F0000}',
            '\u{F1AF1}',
        ];
        for c in icons {
            assert!(is_nerd_icon(c), "U+{:04X}", u32::from(c));
        }
        for c in others {
            assert!(!is_nerd_icon(c), "U+{:04X}", u32::from(c));
        }
    }

    #[test]
    fn the_icon_font_follows_the_resolved_family_and_precedes_the_user_s() {
        assert_eq!(
            shaping_family("Noto Sans Mono", "monospace"),
            "Noto Sans Mono,Symbols Nerd Font Mono,monospace"
        );
        assert_eq!(
            shaping_family("Fira Code", "Fira Code Medium"),
            "Fira Code,Symbols Nerd Font Mono,Fira Code Medium"
        );
    }

    #[test]
    fn a_resolved_family_holding_a_comma_is_left_out_of_the_list() {
        assert_eq!(
            shaping_family("Foo, Inc Mono", "monospace"),
            "monospace,Symbols Nerd Font Mono"
        );
        assert_eq!(
            shaping_family("Foo, Inc Mono", " "),
            "Symbols Nerd Font Mono"
        );
    }

    #[test]
    fn families_compare_as_fontconfig_does() {
        assert!(same_family("SymbolsNerdFontMono", SYMBOLS_FAMILY));
        assert!(same_family("symbols nerd font mono", SYMBOLS_FAMILY));
        assert!(!same_family("Symbols Nerd Font", SYMBOLS_FAMILY));
        assert_eq!(
            shaping_family("Fira Code", "FiraCode"),
            "Fira Code,Symbols Nerd Font Mono"
        );
    }

    #[test]
    fn a_user_family_equal_to_the_resolved_one_or_blank_is_dropped() {
        assert_eq!(
            shaping_family("Fira Code", "fira code"),
            "Fira Code,Symbols Nerd Font Mono"
        );
        assert_eq!(
            shaping_family("Fira Code", " "),
            "Fira Code,Symbols Nerd Font Mono"
        );
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn a_sealed_memfd_keeps_its_bytes_and_refuses_changes() {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        let fd = crate::ffi::sealed_memfd(c"tililix-test", b"icons").expect("memfd_create");
        let raw = fd.as_raw_fd();
        assert_eq!(
            std::fs::read(format!("/proc/self/fd/{raw}")).expect("readable through /proc"),
            b"icons"
        );
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{raw}")).expect("fdinfo");
        let flags = info
            .lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .and_then(|octal| i32::from_str_radix(octal.trim(), 8).ok())
            .expect("a flags line");
        assert_ne!(flags & libc::O_CLOEXEC, 0, "close-on-exec");
        let mut file = std::fs::File::from(fd);
        assert!(file.write_all(b"x").is_err(), "writes are sealed");
        assert!(file.set_len(1).is_err(), "shrinking is sealed");
        assert!(file.set_len(64).is_err(), "growing is sealed");
    }

    #[test]
    fn a_private_config_loads_rules_and_attaches_to_a_pango_cairo_map() {
        font_common::init();
        let config = crate::ffi::FcConfig::load().expect("a configuration");
        assert!(config.parse("<?xml version=\"1.0\"?><fontconfig></fontconfig>"));
        assert!(config.build_fonts());
        let map = pangocairo::FontMap::new();
        assert!(config.attach(&map));
        let font = map
            .create_context()
            .load_font(&pango::FontDescription::from_string("Fira Mono 12"))
            .expect("a bundled test font");
        assert_eq!(font.describe().family().as_deref(), Some("Fira Mono"));
    }

    #[test]
    fn fontconfig_refuses_malformed_rules() {
        font_common::init();
        let config = crate::ffi::FcConfig::load().expect("a configuration");
        assert!(!config.parse("<fontconfig><match"));
    }

    #[test]
    fn the_current_configuration_names_the_file_it_loads_for_a_family() {
        font_common::init();
        let file = crate::ffi::fc_current_family_file("firamono").expect("Fira Mono");
        assert_eq!(
            file.file_name().and_then(|name| name.to_str()),
            Some("FiraMono-Regular.ttf"),
            "the regular face, not the first in list order"
        );
        assert_eq!(
            crate::ffi::fc_current_family_file("Tililix No Such Family"),
            None,
            "fontconfig's fallback match is not a copy of the family"
        );
    }

    #[test]
    fn without_a_font_file_the_rules_only_turn_off_synthesis() {
        let xml = rules_xml(None);
        assert!(xml.contains("<edit name=\"embolden\" mode=\"assign\"><bool>false</bool></edit>"));
        assert!(
            !xml.contains("target=\"scan\"") && !xml.contains("<selectfont>"),
            "{xml}"
        );
    }

    #[test]
    fn the_charset_cut_and_the_pin_name_the_added_file() {
        font_common::init();
        let xml = rules_xml(Some("/proc/self/fd/7"));
        assert_eq!(
            xml.matches("<test name=\"file\"><string>/proc/self/fd/7</string></test>")
                .count(),
            1,
            "the scan rule touches only Tililix's own copy:\n{xml}"
        );
        assert!(xml.contains(
            "<acceptfont><pattern><patelt name=\"file\"><string>/proc/self/fd/7</string></patelt></pattern></acceptfont>"
        ));
        assert!(xml.contains(
            "<rejectfont><pattern><patelt name=\"family\"><string>Symbols Nerd Font Mono</string></patelt></pattern></rejectfont>"
        ));
        let config = crate::ffi::FcConfig::load().expect("a configuration");
        assert!(config.parse(&xml), "fontconfig accepts the rules:\n{xml}");
    }

    #[test]
    fn outside_icon_ranges_and_the_table_tile_unicode() {
        let mut all: Vec<(u32, u32)> = ICON_RANGES
            .iter()
            .map(|&(lo, hi)| (u32::from(lo), u32::from(hi)))
            .chain(outside_icon_ranges())
            .collect();
        all.sort_unstable();
        assert_eq!(all.first().map(|range| range.0), Some(0));
        assert_eq!(all.last().map(|range| range.1), Some(0x10_FFFF));
        assert!(
            all.windows(2).all(|pair| pair[0].1 + 1 == pair[1].0),
            "{all:x?}"
        );
        for text_symbol in [0x2630, 0x2665, 0x26A1, 0x276C, 0x2771] {
            assert!(
                outside_icon_ranges()
                    .iter()
                    .any(|&(lo, hi)| (lo..=hi).contains(&text_symbol)),
                "U+{text_symbol:04X}"
            );
        }
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn the_bundled_bytes_match_the_pinned_sha256() {
        use sha2::{Digest, Sha256};
        let manifest = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/MANIFEST.toml"));
        let pinned = manifest
            .lines()
            .find_map(|line| line.strip_prefix("sha256 = \"")?.strip_suffix('"'))
            .expect("a sha256 line in fonts/MANIFEST.toml");
        let actual: String = Sha256::digest(BUNDLED_FONT)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(actual, pinned);
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn the_bundled_font_is_one_memfd_per_process() {
        let path = font_path().expect("memfd and /proc available");
        assert!(path.starts_with("/proc/self/fd/"), "{path}");
        assert_eq!(font_path().as_deref(), Some(path.as_str()), "made once");
        assert_eq!(
            std::fs::read(&path).expect("readable").len(),
            BUNDLED_FONT.len()
        );
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn the_default_font_map_never_lists_the_bundled_font() {
        font_common::init();
        let names = |map: &pango::FontMap| -> Vec<String> {
            map.list_families()
                .iter()
                .map(|family| family.name().to_string())
                .collect()
        };
        let private = pangocairo::FontMap::new();
        attach_private_config(&private, None);
        let _app = FontSystem::new();
        assert!(
            names(&private).iter().any(|name| name == SYMBOLS_FAMILY),
            "control: a map with the private configuration lists it"
        );
        for map in [pangocairo::FontMap::default(), pangocairo::FontMap::new()] {
            let names = names(&map);
            assert!(
                !names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(SYMBOLS_FAMILY)),
                "{names:?}"
            );
        }
    }

    /// The vendored icon font's directory, outside every test configuration.
    const ICON_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fonts");

    /// Whether a map on `config` lists the icon family.
    fn lists_icon_family(config: &crate::ffi::FcConfig) -> bool {
        let map = pangocairo::FontMap::new();
        assert!(config.attach(&map));
        map.list_families()
            .iter()
            .any(|family| family.name() == SYMBOLS_FAMILY)
    }

    #[test]
    fn a_refused_icon_font_leaves_no_pin_on_the_system_copies() {
        capture_logs();
        font_common::init();
        // A system copy: the vendored file's directory among the configured fonts.
        EXTRA_RULES.with(|extra| {
            *extra.borrow_mut() = Some(format!(
                "<?xml version=\"1.0\"?><fontconfig><dir>{ICON_DIR}</dir></fontconfig>"
            ));
        });
        let refused = private_config(Some("/proc/self/fd/-1")).expect("a configuration");
        assert!(
            lists_icon_family(&refused),
            "the pin would reject every copy of the family"
        );
        let pinned = config_with_rules(Some("/proc/self/fd/-1")).expect("a configuration");
        EXTRA_RULES.with(|extra| extra.borrow_mut().take());
        assert!(
            !lists_icon_family(&pinned),
            "control: the pin rejects the system copy"
        );
        let captured = CAPTURED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert!(
            captured
                .iter()
                .any(|(level, _, message)| *level == log::Level::Warn
                    && message.contains("refused the icon font file")
                    && message.contains("system's fonts")),
            "{captured:?}"
        );
    }

    #[test]
    fn the_thread_s_font_systems_share_one_configuration_per_change() {
        font_common::init();
        let builds = || BUILDS.with(Cell::get);
        let before = builds();
        let mut app = FontSystem::new();
        let mut preview = FontSystem::new();
        assert_eq!(builds(), before + 1, "the second system reuses the first's");
        app.fontconfig_changed();
        preview.fontconfig_changed();
        assert_eq!(builds(), before + 2, "one build per change");
        let _late = FontSystem::new();
        assert_eq!(builds(), before + 2, "a system made later reuses it too");
        preview.fontconfig_changed();
        assert_eq!(builds(), before + 3, "a change first seen by the preview");
        let fira = preview.acquire(&spec("Fira Mono")).expect("bundled font");
        assert_eq!(preview.family(&fira).as_deref(), Some("Fira Mono"));
    }

    #[test]
    fn release_all_drops_every_entry_and_keeps_the_font_map() {
        font_common::init();
        let mut fonts = FontSystem::new();
        let builds = BUILDS.with(Cell::get);
        let live = fonts.acquire(&spec("Fira Mono")).expect("bundled font");
        let mut wide = spec("Fira Mono");
        wide.size_px *= 2.0;
        let warm = fonts.acquire(&wide).expect("bundled font").id();
        let mut dropped = fonts.release_all();
        dropped.sort_unstable_by_key(|id| id.0);
        assert_eq!(dropped, [live.id(), warm]);
        assert_eq!(fonts.entry_count(), 0);
        assert!(fonts.release_all().is_empty(), "reported once");
        assert_eq!(BUILDS.with(Cell::get), builds, "no configuration built");
        let again = fonts.acquire(&spec("Fira Mono")).expect("bundled font");
        assert_ne!(again.id(), live.id());
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn the_icon_family_is_accepted_under_any_spelling_fontconfig_accepts() {
        font_common::init();
        let mut fonts = FontSystem::new();
        let grid = fonts
            .acquire(&spec("symbolsnerdfontmono"))
            .expect("the icon font asked for by name");
        assert_eq!(fonts.family(&grid).as_deref(), Some(SYMBOLS_FAMILY));
    }

    #[test]
    fn without_the_font_file_a_warning_is_logged_and_text_still_draws() {
        capture_logs();
        font_common::init();
        assert!(open_font(Err(std::io::Error::from(std::io::ErrorKind::Unsupported))).is_none());
        let captured = CAPTURED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert!(
            captured
                .iter()
                .any(|(level, target, message)| *level == log::Level::Warn
                    && target == "tililix_render::font::symbols"
                    && message.contains("running without it")),
            "{captured:?}"
        );
        let map = pangocairo::FontMap::new();
        assert!(private_config(None)
            .expect("a configuration without the icon font")
            .attach(&map));
        let ctx = map.create_context();
        let spec = FontSpec::new("Fira Mono", 12.0, 96.0, 1.0, FontRenderOptions::default());
        let faces = FaceSet::new(&spec);
        let desc = faces.description(FontStyle::Regular);
        let font = ctx.load_font(desc).expect("Fira Mono");
        let metrics = CellMetrics::measure(&ctx, &spec).expect("metrics");
        let key = GlyphKey {
            font: FontId(0),
            glyph: glyph_of(&ctx, desc, 'M'),
            flags: GlyphFlags::empty(),
            constraint: 0,
        };
        let bitmap = raster::rasterize(&font, key, &metrics, 1024).expect("M is drawn");
        assert!(bitmap.pixels.iter().any(|&coverage| coverage > 0));
    }

    /// `family` at 12 pt, 96 dpi, scale 1: the grids of one test share a size, so one font has
    /// one FontId whichever grid shaped it.
    fn spec(family: &str) -> FontSpec {
        FontSpec::new(
            family,
            12.0,
            96.0,
            1.0,
            FontRenderOptions {
                hint_style: HintStyle::Slight,
            },
        )
    }

    /// The key of the one inked glyph `c` shapes to alone in `style`.
    fn shaped(fonts: &mut FontSystem, grid: &GridHandle, c: char, style: FontStyle) -> GlyphKey {
        let cell = CellInput {
            c,
            extra: None,
            kind: CellKind::Narrow,
            style,
            fg: [255; 4],
            is_cursor: false,
        };
        let mut out = Vec::new();
        fonts.shape_row(grid, FeatureSetId::DEFAULT, &[cell], &mut out);
        assert_eq!(out.len(), 1, "U+{:04X} {style:?}: {out:?}", u32::from(c));
        out[0].key
    }

    /// A grid on the icon family itself, and the FontId its U+F013 comes from.
    #[cfg(feature = "bundled-nerd-symbols")]
    fn icon_font(fonts: &mut FontSystem) -> (GridHandle, FontId) {
        let grid = fonts
            .acquire(&spec(SYMBOLS_FAMILY))
            .expect("fontconfig matches a font");
        assert_eq!(
            fonts.family(&grid).as_deref(),
            Some(SYMBOLS_FAMILY),
            "the icon font is in Tililix's font map"
        );
        let font = shaped(fonts, &grid, '\u{F013}', FontStyle::Regular).font;
        (grid, font)
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn the_primary_keeps_its_own_icon() {
        font_common::init();
        let mut fonts = FontSystem::new();
        let (_icons, icon) = icon_font(&mut fonts);
        let fira = fonts.acquire(&spec("Fira Code")).expect("bundled font");
        let text = shaped(&mut fonts, &fira, 'M', FontStyle::Regular).font;
        let branch = shaped(&mut fonts, &fira, '\u{E0A0}', FontStyle::Regular).font;
        assert_eq!(branch, text, "Fira Code draws its own U+E0A0");
        assert_ne!(branch, icon);
    }

    #[cfg(feature = "bundled-nerd-symbols")]
    #[test]
    fn a_missing_icon_comes_from_the_bundled_font() {
        font_common::init();
        let mut fonts = FontSystem::new();
        let (_icons, icon) = icon_font(&mut fonts);
        let fira = fonts.acquire(&spec("Fira Code")).expect("bundled font");
        for c in [
            '\u{23FB}',
            '\u{2B58}',
            '\u{E0C0}',
            '\u{E5FA}',
            '\u{EA60}',
            '\u{F013}',
            '\u{F418}',
            '\u{F0001}',
        ] {
            assert_eq!(
                shaped(&mut fonts, &fira, c, FontStyle::Regular).font,
                icon,
                "U+{:04X}",
                u32::from(c)
            );
        }
    }

    #[test]
    fn monospace_and_a_missing_family_keep_their_own_metrics() {
        font_common::init();
        let mut fonts = FontSystem::new();
        for request in ["monospace", "Tililix No Such Family"] {
            let grid = fonts
                .acquire(&spec(request))
                .expect("fontconfig matches a font");
            let family = fonts.family(&grid).expect("an entry of this system");
            assert_ne!(
                family, SYMBOLS_FAMILY,
                "{request} resolved to the icon font"
            );
            let resolved = fonts.acquire(&spec(&family)).expect("the resolved family");
            assert_eq!(
                fonts.metrics(&grid),
                fonts.metrics(&resolved),
                "{request}: metrics of {family}"
            );
            assert_eq!(
                shaped(&mut fonts, &grid, 'M', FontStyle::Regular).font,
                shaped(&mut fonts, &resolved, 'M', FontStyle::Regular).font,
                "{request}: text from {family}"
            );
        }
    }
}
