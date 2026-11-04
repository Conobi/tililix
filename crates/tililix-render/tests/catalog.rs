//! The font catalogue against renamed Fira Code fixtures (`tests/fonts-catalog`, one case per
//! file; see its MANIFEST.toml) and the bundled test fonts, through a private fontconfig.

mod font_common;

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use pango::prelude::*;
use tililix_render::font::catalog::{
    spawn_monospace_check, CatalogEntry, FontCatalog, MonospaceResults,
};

/// The fixtures' directory.
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fonts-catalog");

/// Points fontconfig at the fixtures' `fonts.conf`; every test calls it first (see
/// `font_common::use_fonts_conf` for why).
fn init() {
    font_common::use_fonts_conf(&Path::new(FIXTURES).join("fonts.conf"));
}

/// A catalogue of a fresh map over the fixtures and the bundled test fonts.
fn catalog() -> FontCatalog {
    init();
    FontCatalog::build(&pangocairo::FontMap::new())
}

fn named<'a>(catalog: &'a FontCatalog, name: &str) -> &'a CatalogEntry {
    catalog
        .entries()
        .iter()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no entry {name:?}"))
}

fn weights(entry: &CatalogEntry) -> Vec<(u16, &str)> {
    entry
        .weights
        .iter()
        .map(|item| (item.weight, item.label.english()))
        .collect()
}

/// The check's results for `families`, waited for on a channel.
fn full_check(families: Vec<String>) -> MonospaceResults {
    let (tx, rx) = mpsc::channel();
    spawn_monospace_check(families, move |results| {
        tx.send(results).expect("the test waits for the results");
    })
    .expect("the check thread starts");
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the check answers within 30 s")
}

/// Every fixture is the file its checksum names (generated, not edited by hand).
#[test]
fn fixtures_match_their_checksums() {
    use sha2::{Digest, Sha256};
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sums = std::fs::read_to_string(Path::new(FIXTURES).join("SHA256SUMS"))
        .expect("SHA256SUMS next to the fixtures");
    let mut checked = 0;
    for line in sums.lines() {
        let (hash, file) = line.split_once("  ").expect("`<sha256>  <path>` lines");
        let bytes = std::fs::read(root.join(file)).expect("fixture present");
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, hash, "{file}");
        checked += 1;
    }
    assert_eq!(checked, 16, "every fixture is listed");
}

#[test]
fn one_entry_per_typeface() {
    let catalog = catalog();
    let names: Vec<&str> = catalog.entries().iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Cascadia Code",
            "Fira Code",
            "Fira Mono",
            "Noto Color Emoji",
            "Tlx",
            "Tlx Dup",
            "Tlx Iosevka",
            "Tlx Legacy",
            "Tlx Legacy Medium",
            "Tlx Solo",
            "Tlx Twin",
            "Tlx Variable",
            "Tlx Zero",
        ]
    );
}

#[test]
fn nerd_variants_merge_and_store_the_mono_member() {
    let catalog = catalog();
    let tlx = named(&catalog, "Tlx");
    assert_eq!(tlx.family, "Tlx Nerd Font Mono");
    assert_eq!(
        tlx.members,
        ["Tlx Nerd Font", "Tlx Nerd Font Mono", "Tlx Nerd Font Propo"]
    );
    assert!(tlx.nerd && !tlx.nerd_v2 && tlx.monospace && !tlx.variable);
    assert_eq!(
        weights(tlx),
        [(350, "SemiLight"), (400, "Regular")],
        "the folded SemiLight face is a weight"
    );
}

#[test]
fn a_propo_only_entry_stores_its_propo_family() {
    let catalog = catalog();
    let solo = named(&catalog, "Tlx Solo");
    assert_eq!(solo.family, "Tlx Solo Nerd Font Propo");
    assert!(solo.nerd && !solo.monospace);
    assert!(!catalog
        .monospace_candidates()
        .contains(&"Tlx Solo Nerd Font Propo".to_owned()));
}

#[test]
fn weight_splits_fold_within_the_tolerance_only() {
    let catalog = catalog();
    let legacy = named(&catalog, "Tlx Legacy");
    assert_eq!(legacy.members, ["Tlx Legacy"]);
    assert_eq!(weights(legacy), [(370, "Book"), (400, "Regular")]);
    assert_eq!(
        weights(named(&catalog, "Tlx Legacy Medium")),
        [(400, "Regular")],
        "its face claims 400, not Medium's 500: no fold"
    );
}

#[test]
fn synthetic_faces_and_alias_families_are_not_listed() {
    let catalog = catalog();
    let map = pangocairo::FontMap::new();
    let cascadia = map
        .list_families()
        .into_iter()
        .find(|family| family.name() == "Cascadia Code")
        .expect("Pango lists Cascadia Code");
    assert!(
        cascadia
            .list_faces()
            .iter()
            .any(|face| face.is_synthesized()),
        "precondition: Pango adds synthetic faces"
    );
    assert_eq!(
        weights(named(&catalog, "Cascadia Code")),
        [(400, "Regular")]
    );
    assert_eq!(
        weights(named(&catalog, "Fira Mono")),
        [(400, "Regular"), (700, "Bold")]
    );
    assert!(catalog
        .entries()
        .iter()
        .all(|entry| !["Monospace", "Sans", "Serif"].contains(&entry.name.as_str())));
}

#[test]
fn duplicate_installs_keep_the_face_fontconfig_loads() {
    let catalog = catalog();
    assert_eq!(
        weights(named(&catalog, "Tlx Dup")),
        [(400, "Book")],
        "the newer copy wins the match"
    );
}

/// The two Tlx Twin copies, older then newer: same family and style, only the newer one has
/// Nerd icons.
const TWINS: [&str; 2] = ["TlxTwin-Regular.ttf", "twin/TlxTwin-Regular.ttf"];

/// Set in the child process `equal_style_duplicates_take_their_flags_from_the_copy_fontconfig_loads`
/// spawns: the configuration it checks the catalogue under.
const TWIN_CONF: &str = "TILILIX_TEST_TWIN_CONF";

/// A configuration listing only the two Tlx Twin copies, each alone in its own directory,
/// in `order` (indices into `TWINS`): fontconfig lists them in directory order.
fn twin_conf(order: [usize; 2]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tililix-twin-{}-{}{}",
        std::process::id(),
        order[0],
        order[1]
    ));
    let mut dirs = String::new();
    for (slot, &twin) in order.iter().enumerate() {
        let dir = root.join(format!("slot{slot}"));
        std::fs::create_dir_all(&dir).expect("fixture dir");
        std::fs::copy(
            Path::new(FIXTURES).join(TWINS[twin]),
            dir.join("TlxTwin-Regular.ttf"),
        )
        .expect("fixture copied");
        dirs.push_str(&format!("  <dir>{}</dir>\n", dir.display()));
    }
    let conf = root.join("fonts.conf");
    std::fs::write(
        &conf,
        format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
             <fontconfig>\n{dirs}  <cachedir>{}</cachedir>\n</fontconfig>\n",
            root.join("cache").display()
        ),
    )
    .expect("fonts.conf written");
    conf
}

/// The Tlx Twin files `conf` lists, in fontconfig's order, through its own CLI.
fn listed_twins(conf: &Path) -> Vec<String> {
    let listed = std::process::Command::new("fc-list")
        .args(["Tlx Twin", "file"])
        .env("FONTCONFIG_FILE", conf)
        .output()
        .expect("fc-list, which ships with fontconfig");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(|line| line.trim_end_matches(": ").trim_end_matches(':').to_owned())
        .collect()
}

/// Whichever copy fontconfig lists first, the entry takes its flags from the newer copy, the
/// one fontconfig loads. The list order of one configuration depends on the checkout, so the
/// catalogue is checked under both orders, each in a child process (fontconfig reads one
/// configuration per process): one of them lists the older copy first.
#[test]
fn equal_style_duplicates_take_their_flags_from_the_copy_fontconfig_loads() {
    if let Some(conf) = std::env::var_os(TWIN_CONF) {
        font_common::use_fonts_conf(Path::new(&conf));
        let catalog = FontCatalog::build(&pangocairo::FontMap::new());
        let twin = named(&catalog, "Tlx Twin");
        assert_eq!(weights(twin), [(400, "Regular")]);
        assert!(twin.nerd, "the newer copy's coverage");
        return;
    }
    let mut first_listed = Vec::new();
    for order in [[0, 1], [1, 0]] {
        let conf = twin_conf(order);
        let listed = listed_twins(&conf);
        assert_eq!(listed.len(), 2, "both copies listed: {listed:?}");
        first_listed.push(listed[0].clone());
        let child = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "--exact",
                "equal_style_duplicates_take_their_flags_from_the_copy_fontconfig_loads",
                "--test-threads=1",
            ])
            .env(TWIN_CONF, &conf)
            .output()
            .expect("the test binary runs again");
        let _ = std::fs::remove_dir_all(conf.parent().expect("the fixture root"));
        assert!(
            child.status.success(),
            "listed {listed:?}:\n{}",
            String::from_utf8_lossy(&child.stdout)
        );
    }
    assert_ne!(
        first_listed[0], first_listed[1],
        "the two configurations list the copies in opposite orders"
    );
}

#[test]
fn a_v2_patch_named_like_the_plain_font_gets_its_nerd_name() {
    let catalog = catalog();
    let map = pangocairo::FontMap::new();
    let pango_family = map
        .list_families()
        .into_iter()
        .find(|family| family.name() == "Tlx Iosevka")
        .expect("Pango lists Tlx Iosevka");
    assert!(
        pango_family.is_monospace(),
        "precondition: Pango's flag reads the plain font's pattern"
    );
    let iosevka = named(&catalog, "Tlx Iosevka");
    assert_eq!(iosevka.family, "Tlx Iosevka Nerd Font");
    assert_eq!(iosevka.members, ["Tlx Iosevka", "Tlx Iosevka Nerd Font"]);
    assert!(iosevka.nerd && iosevka.nerd_v2);
    assert!(
        !iosevka.monospace,
        "quick check of the stored member: fontconfig calls the patch proportional"
    );
}

#[test]
fn a_variable_font_lists_its_named_instances() {
    let catalog = catalog();
    let variable = named(&catalog, "Tlx Variable");
    assert!(variable.variable);
    assert_eq!(
        weights(variable),
        [
            (300, "Light"),
            (400, "Regular"),
            (500, "Medium"),
            (600, "SemiBold"),
            (700, "Bold"),
        ]
    );
    assert_eq!(variable.default_weights(), (400, 700));
}

#[test]
fn reverse_lookup_follows_the_four_steps() {
    let catalog = catalog();
    let index = |name: &str| {
        catalog
            .entries()
            .iter()
            .position(|entry| entry.name == name)
    };
    for (stored, entry) in [
        ("Tlx Nerd Font Propo", "Tlx"),
        ("TLX NFM", "Tlx"),
        ("Tlx NFM SemiLight", "Tlx"),
        ("Tlx Legacy Book", "Tlx Legacy"),
        ("Tlx Legacy Medium", "Tlx Legacy Medium"),
        ("Tlx Iosevka", "Tlx Iosevka"),
        ("Tlx Variable Light", "Tlx Variable"),
        ("Fira Code Bold", "Fira Code"),
    ] {
        assert_eq!(catalog.lookup(stored), index(entry), "{stored}");
    }
    assert_eq!(catalog.lookup("Nope Sans"), None);
    assert_eq!(catalog.lookup("monospace"), None);
}

#[test]
fn quick_monospace_and_own_name_drawing() {
    let catalog = catalog();
    let emoji = named(&catalog, "Noto Color Emoji");
    assert!(!emoji.monospace && !emoji.draws_own_name && !emoji.nerd);
    assert!(
        named(&catalog, "Tlx Zero").monospace,
        "zero-width glyphs fool the flag"
    );
    assert!(named(&catalog, "Fira Code").draws_own_name);
    assert!(
        !named(&catalog, "Fira Code").nerd,
        "Powerline alone is no Nerd font"
    );
    let candidates = catalog.monospace_candidates();
    assert!(candidates.contains(&"Tlx Zero".to_owned()));
    assert!(candidates.contains(&"Tlx Iosevka Nerd Font".to_owned()));
    assert!(!candidates.contains(&"Noto Color Emoji".to_owned()));
}

#[test]
fn the_full_check_overrides_the_quick_check() {
    let mut catalog = catalog();
    let results = full_check(catalog.monospace_candidates());
    assert_eq!(results.0.get("Tlx Zero"), Some(&false));
    assert_eq!(results.0.get("Tlx Iosevka Nerd Font"), Some(&true));
    assert_eq!(results.0.get("Fira Mono"), Some(&true));
    catalog.apply_monospace(&results);
    assert!(!named(&catalog, "Tlx Zero").monospace);
    assert!(named(&catalog, "Tlx Iosevka").monospace);
    assert!(named(&catalog, "Fira Mono").monospace);
}

#[test]
fn the_emoji_font_fails_the_full_check() {
    init();
    let results = full_check(vec!["Noto Color Emoji".to_owned()]);
    assert_eq!(
        results,
        MonospaceResults(HashMap::from([("Noto Color Emoji".to_owned(), false)]))
    );
}

/// Every weight item reaches its own face: fontconfig, asked for the item's family (else the
/// entry's stored family) at the item's weight, loads the face the item stands for. A folded
/// weight split is reached only through its own family name.
#[test]
fn every_weight_item_reaches_its_face() {
    let catalog = catalog();
    let ctx = pangocairo::FontMap::new().create_context();
    let reached = |entry: &CatalogEntry| -> Vec<(String, String)> {
        entry
            .weights
            .iter()
            .map(|item| {
                let mut desc = pango::FontDescription::new();
                desc.set_family(item.family.as_deref().unwrap_or(&entry.family));
                desc.set_weight(pango::Weight::__Unknown(i32::from(item.weight)));
                let font = ctx.load_font(&desc).expect("fontconfig matches a font");
                let family = font.describe().family().map(|f| f.to_string());
                (item.label.english().to_owned(), family.unwrap_or_default())
            })
            .collect()
    };
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|&(label, family)| (label.to_owned(), family.to_owned()))
            .collect()
    };
    assert_eq!(
        reached(named(&catalog, "Tlx Legacy")),
        pairs(&[("Book", "Tlx Legacy Book"), ("Regular", "Tlx Legacy")])
    );
    assert_eq!(
        reached(named(&catalog, "Tlx")),
        pairs(&[
            ("SemiLight", "Tlx NFM SemiLight"),
            ("Regular", "Tlx Nerd Font Mono")
        ])
    );
}

/// A v2 patch whose first family name is the plain typeface's: asked for by its Nerd name,
/// its text is shaped through that name, which reaches only the patched file (the one its
/// metrics come from), not through the shared first name, which reaches the plain file first.
/// A request that is not one of the loaded face's names keeps fontconfig's family.
#[test]
fn a_v2_patch_is_shaped_through_its_nerd_name() {
    use tililix_render::font::symbols::SYMBOLS_FAMILY;
    use tililix_render::font::system::FontSystem;
    use tililix_render::types::{FontRenderOptions, FontSpec};

    init();
    let mut fonts = FontSystem::new();
    let mut shaping = |family: &str| {
        let spec = FontSpec::new(family, 12.0, 96.0, 1.0, FontRenderOptions::default());
        let grid = fonts.acquire(&spec).expect("fontconfig matches a font");
        fonts.shaping_family(&grid).expect("a live entry")
    };
    assert_eq!(
        shaping("Tlx Iosevka Nerd Font"),
        format!("Tlx Iosevka Nerd Font,{SYMBOLS_FAMILY}")
    );
    assert_eq!(
        shaping("tlx iosevka"),
        format!("tlx iosevka,{SYMBOLS_FAMILY}"),
        "a name of the face in another case is the user's"
    );
    assert_eq!(
        shaping("Nope Sans"),
        format!("Cascadia Code,{SYMBOLS_FAMILY},Nope Sans"),
        "not a name of the loaded face: fontconfig's family first"
    );
}
