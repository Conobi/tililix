//! The profile editor's shader list as pure data: the profile's `custom_shaders` (ticked, in
//! apply order) merged with the shader library (unticked, in [`library_order`]), and the edits the
//! list allows. No GTK, no I/O; the editor turns these rows into widgets.

use std::cmp::Ordering;

use tililix_i18n::{gettext, gettext_f, ngettext_f};

use crate::profile::{check_shader_name, library_entry_text, ShaderPath, MAX_SHADERS};

/// One row of the shader list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShaderRow {
    /// The chain entry at `index`, in apply order.
    Ticked { index: usize },
    /// A library shader the chain does not name.
    Unticked { name: String },
}

/// What ticking a library shader did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickOutcome {
    Added,
    /// The chain already names it: nothing changed.
    InChain,
    /// The chain holds [`MAX_SHADERS`] entries: nothing changed.
    Full,
    /// The name breaks the name rules (`check_shader_name`): nothing changed. Listed and
    /// imported names never do; this guards any other caller.
    Invalid,
}

/// Shipped shaders listed first, in this order: the ones that show Tililix best.
pub const FEATURED_SHADERS: [&str; 3] = ["fractal-worlds", "typed-sparks", "koi-pond"];

/// The library's order: [`FEATURED_SHADERS`] first, in their order, then the rest
/// case-insensitively, ties broken by bytes, so `CRT` and `crt` are two names in a stable
/// order.
pub fn library_order(a: &str, b: &str) -> Ordering {
    let rank = |name: &str| {
        FEATURED_SHADERS
            .iter()
            .position(|&featured| featured == name)
            .unwrap_or(FEATURED_SHADERS.len())
    };
    rank(a)
        .cmp(&rank(b))
        .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
        .then_with(|| a.cmp(b))
}

/// The list: every chain entry ticked, in apply order (path entries and names missing from
/// the library included), then each library name the chain does not name, unticked, in
/// [`library_order`], each once.
pub fn shader_rows(chain: &[ShaderPath], library: &[String]) -> Vec<ShaderRow> {
    let mut free: Vec<&String> = library
        .iter()
        .filter(|name| {
            !chain
                .iter()
                .any(|e| e.library_name() == Some(name.as_str()))
        })
        .collect();
    free.sort_by(|a, b| library_order(a, b));
    free.dedup();
    (0..chain.len())
        .map(|index| ShaderRow::Ticked { index })
        .chain(
            free.into_iter()
                .map(|name| ShaderRow::Unticked { name: name.clone() }),
        )
        .collect()
}

/// Appends the entry naming the library shader `name` (see [`library_entry_text`]) to the end
/// of the ticked group, unless the name breaks the name rules, the chain already names it or
/// the chain is full.
pub fn tick(chain: &mut Vec<ShaderPath>, name: &str) -> TickOutcome {
    if check_shader_name(name).is_err() {
        return TickOutcome::Invalid;
    }
    if chain.iter().any(|e| e.library_name() == Some(name)) {
        return TickOutcome::InChain;
    }
    if chain.len() >= MAX_SHADERS {
        return TickOutcome::Full;
    }
    match ShaderPath::parse(&library_entry_text(name)) {
        Ok(entry) => {
            chain.push(entry);
            TickOutcome::Added
        }
        Err(_) => TickOutcome::Invalid,
    }
}

/// Removes the chain entry at `index` (a library name then lists unticked again, a path entry
/// is gone); false when there is no such entry.
pub fn untick(chain: &mut Vec<ShaderPath>, index: usize) -> bool {
    if index >= chain.len() {
        return false;
    }
    chain.remove(index);
    true
}

/// A library name as a row title: underscores and dashes become spaces and the first
/// character is capitalised; the rest is kept as written (`cursor_tail` → "Cursor tail").
pub fn readable_title(name: &str) -> String {
    let spaced: String = name
        .chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect();
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The collapsed shader list's subtitle, in the session language: how many shaders are ticked
/// and how many more the library offers ("2 active · 13 available"; "No shaders yet" when
/// there is neither).
pub fn list_summary(active: usize, available: usize) -> String {
    let count = |n: usize| -> u32 { n.try_into().unwrap_or(u32::MAX) };
    let active_text = |n: u32| {
        // Translators: [row-subtitle] Preferences › Profile › Shaders list. How many shaders this profile runs. {n}: number of shaders that run, e.g. `2`. Max 20 chars.
        ngettext_f("{n} active", "{n} active", n, &[("n", &n)])
    };
    let available_text = |n: u32| {
        // Translators: [row-subtitle] Preferences › Profile › Shaders list. How many shader files the library holds. {n}: number of shader files not ticked, e.g. `3`. Max 20 chars.
        ngettext_f("{n} available", "{n} available", n, &[("n", &n)])
    };
    match (active, available) {
        // Translators: [row-subtitle] Preferences › Profile › Shaders list. The shader library is empty. Max 40 chars.
        (0, 0) => gettext("No shaders yet"),
        (0, n) => ngettext_f(
            // Translators: [row-subtitle] Preferences › Profile › Shaders list. No shader runs; the library holds some. {n}: number of shader files, e.g. `3`. Max 40 chars.
            "None active · {n} available",
            "None active · {n} available",
            count(n),
            &[("n", &count(n))],
        ),
        (k, 0) => active_text(count(k)),
        (k, n) => gettext_f(
            // Translators: [row-subtitle] Preferences › Profile › Shaders list. Joins the two counts. {active}: the active count, e.g. `2 active`. {available}: the available count, e.g. `3 available`. Max 40 chars.
            "{active} · {available}",
            &[
                ("active", &active_text(count(k))),
                ("available", &available_text(count(n))),
            ],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::move_entry;
    use proptest::prelude::*;

    /// A valid entry.
    fn entry(text: &str) -> ShaderPath {
        ShaderPath::parse(text).expect("a valid entry")
    }

    /// Library names from string literals.
    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    /// The unticked names of `rows`, in order.
    fn unticked(rows: &[ShaderRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                ShaderRow::Unticked { name } => Some(name.as_str()),
                ShaderRow::Ticked { .. } => None,
            })
            .collect()
    }

    #[test]
    fn ticked_rows_come_first_in_chain_order_then_the_rest_alphabetically() {
        let chain = [entry("vhs"), entry("~/s/crt.glsl"), entry("?bloom.glsl")];
        let library = names(&["bloom", "Aurora", "crt", "vhs", "CRT", "tft"]);
        let rows = shader_rows(&chain, &library);
        assert_eq!(
            rows[..3],
            [
                ShaderRow::Ticked { index: 0 },
                ShaderRow::Ticked { index: 1 },
                ShaderRow::Ticked { index: 2 },
            ]
        );
        assert_eq!(
            unticked(&rows),
            ["Aurora", "CRT", "crt", "tft"],
            "a path entry does not tick the library's crt; case-insensitive, ties by bytes"
        );
        assert!(shader_rows(&[], &[]).is_empty(), "empty by default");
        assert_eq!(
            shader_rows(&[entry("nope")], &[]),
            [ShaderRow::Ticked { index: 0 }],
            "a name missing from the library stays ticked"
        );
    }

    #[test]
    fn ticking_appends_once_below_the_cap() {
        let mut chain = vec![entry("crt")];
        assert_eq!(tick(&mut chain, "vhs"), TickOutcome::Added);
        assert_eq!(tick(&mut chain, "x.glsl"), TickOutcome::Added);
        assert_eq!(chain, [entry("crt"), entry("vhs"), entry("x.glsl.glsl")]);
        assert_eq!(tick(&mut chain, "vhs"), TickOutcome::InChain);
        let mut written = vec![entry("?crt.glsl")];
        assert_eq!(tick(&mut written, "crt"), TickOutcome::InChain);
        let mut full: Vec<ShaderPath> = (0..MAX_SHADERS).map(|i| entry(&format!("s{i}"))).collect();
        assert_eq!(tick(&mut full, "vhs"), TickOutcome::Full);
        assert_eq!(
            tick(&mut full, "s3"),
            TickOutcome::InChain,
            "named before full"
        );
        assert_eq!(full.len(), MAX_SHADERS);
    }

    /// Adversary: a name that breaks the name rules is never added, and says so.
    #[test]
    fn ticking_an_invalid_name_adds_nothing() {
        let mut chain = vec![entry("crt")];
        for bad in [".hidden", "~home", "a/b", "", &"n".repeat(300)] {
            assert_eq!(tick(&mut chain, bad), TickOutcome::Invalid, "{bad:?}");
        }
        assert_eq!(chain, [entry("crt")]);
    }

    #[test]
    fn unticking_drops_the_entry_back_into_the_alphabetical_part() {
        let mut chain = vec![entry("vhs"), entry("/p/x.glsl"), entry("bloom")];
        let library = names(&["bloom", "crt", "vhs"]);
        assert!(untick(&mut chain, 0));
        assert_eq!(chain, [entry("/p/x.glsl"), entry("bloom")]);
        assert_eq!(unticked(&shader_rows(&chain, &library)), ["crt", "vhs"]);
        assert!(untick(&mut chain, 0), "a path entry is removed");
        assert_eq!(chain, [entry("bloom")]);
        assert!(!untick(&mut chain, 5), "out of range: nothing");
        assert_eq!(chain, [entry("bloom")]);
    }

    #[test]
    fn moving_reorders_the_ticked_group_and_reports_no_ops() {
        let mut chain = vec![entry("a"), entry("b"), entry("c")];
        assert!(move_entry(&mut chain, 0, 2));
        assert_eq!(chain, [entry("b"), entry("c"), entry("a")]);
        assert!(move_entry(&mut chain, 2, 0));
        assert_eq!(chain, [entry("a"), entry("b"), entry("c")]);
        assert!(!move_entry(&mut chain, 1, 1), "same place: no edit");
        assert!(!move_entry(&mut chain, 3, 0), "no such row");
        assert!(move_entry(&mut chain, 0, 9), "past the end: to the end");
        assert_eq!(chain, [entry("b"), entry("c"), entry("a")]);
        assert!(!move_entry(&mut chain, 2, 9), "already last");
    }

    #[test]
    fn titles_read_like_words() {
        assert_eq!(readable_title("cursor_tail"), "Cursor tail");
        assert_eq!(readable_title("retro-terminal"), "Retro terminal");
        assert_eq!(
            readable_title("in-game-crt"),
            "In game crt",
            "the rest is kept"
        );
        assert_eq!(readable_title("CRT"), "CRT");
        assert_eq!(readable_title("crt.v2"), "Crt.v2");
        assert_eq!(readable_title("élan_vital"), "Élan vital");
        assert_eq!(
            readable_title("_x"),
            " x",
            "only the first character is raised"
        );
        assert_eq!(readable_title("ß_x"), "SS x", "uppercase may grow");
        assert_eq!(readable_title(""), "");
    }

    #[test]
    fn the_list_summary_counts_active_and_available() {
        assert_eq!(list_summary(0, 0), "No shaders yet");
        assert_eq!(list_summary(0, 13), "None active · 13 available");
        assert_eq!(list_summary(2, 13), "2 active · 13 available");
        assert_eq!(list_summary(1, 0), "1 active");
        assert_eq!(list_summary(16, 1), "16 active · 1 available");
    }

    #[test]
    fn library_order_is_case_insensitive_with_byte_ties() {
        let mut list = names(&["vhs", "CRT", "bloom", "crt", "Aurora"]);
        list.sort_by(|a, b| library_order(a, b));
        assert_eq!(list, ["Aurora", "bloom", "CRT", "crt", "vhs"]);
    }

    #[test]
    fn featured_shaders_come_first_in_their_order() {
        let mut list = names(&[
            "typewriter",
            "koi-pond",
            "aurora",
            "typed-sparks",
            "glitch-in",
            "fractal-worlds",
            "typed-flowers",
        ]);
        list.sort_by(|a, b| library_order(a, b));
        assert_eq!(
            list,
            [
                "fractal-worlds",
                "typed-sparks",
                "koi-pond",
                "aurora",
                "glitch-in",
                "typed-flowers",
                "typewriter",
            ]
        );
    }

    /// One edit of the list.
    #[derive(Debug, Clone)]
    enum Edit {
        Tick(usize),
        Untick(usize),
        Move(usize, usize),
    }

    proptest! {
        /// Whatever the edits: ticked rows are exactly the chain in order, a library name is
        /// never both ticked and unticked nor listed twice, the unticked part stays sorted,
        /// and the chain never passes 16.
        #[test]
        fn the_list_keeps_its_invariants(
            library in proptest::collection::btree_set("[a-cA-C]{1,3}", 0..12),
            edits in proptest::collection::vec(
                prop_oneof![
                    (0usize..16).prop_map(Edit::Tick),
                    (0usize..20).prop_map(Edit::Untick),
                    (0usize..20, 0usize..20).prop_map(|(a, b)| Edit::Move(a, b)),
                ],
                0..40,
            ),
        ) {
            let library: Vec<String> = library.into_iter().collect();
            let mut chain: Vec<ShaderPath> = Vec::new();
            for edit in edits {
                let before = chain.clone();
                match edit {
                    Edit::Tick(i) => {
                        if let Some(name) = library.get(i % library.len().max(1)) {
                            let outcome = tick(&mut chain, name);
                            prop_assert_eq!(outcome == TickOutcome::Added, chain != before);
                            if outcome == TickOutcome::Added {
                                prop_assert_eq!(
                                    chain.last().and_then(ShaderPath::library_name),
                                    Some(name.as_str())
                                );
                            }
                        }
                    }
                    Edit::Untick(i) => {
                        let changed = untick(&mut chain, i);
                        prop_assert_eq!(changed, chain != before);
                    }
                    Edit::Move(a, b) => {
                        let changed = move_entry(&mut chain, a, b);
                        prop_assert_eq!(changed, chain != before);
                        let mut x = before.clone();
                        let mut y = chain.clone();
                        x.sort_by(|p, q| p.raw.cmp(&q.raw));
                        y.sort_by(|p, q| p.raw.cmp(&q.raw));
                        prop_assert_eq!(x, y, "a move keeps every entry");
                    }
                }
                prop_assert!(chain.len() <= MAX_SHADERS);
                let rows = shader_rows(&chain, &library);
                let ticked: Vec<usize> = rows
                    .iter()
                    .filter_map(|r| match r {
                        ShaderRow::Ticked { index } => Some(*index),
                        ShaderRow::Unticked { .. } => None,
                    })
                    .collect();
                prop_assert_eq!(ticked, (0..chain.len()).collect::<Vec<_>>());
                let free = unticked(&rows);
                prop_assert!(free.windows(2).all(|w| library_order(w[0], w[1]) == Ordering::Less));
                for name in &free {
                    prop_assert!(!chain.iter().any(|e| e.library_name() == Some(*name)));
                }
                let mut names_in_chain: Vec<&str> =
                    chain.iter().filter_map(ShaderPath::library_name).collect();
                let count = names_in_chain.len();
                names_in_chain.sort_unstable();
                names_in_chain.dedup();
                prop_assert_eq!(names_in_chain.len(), count, "ticking never duplicates");
                prop_assert_eq!(free.len() + count, library.len());
            }
        }
    }
}
