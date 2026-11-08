//! Sorts the `GHOSTTY_*` constants of `ffi.rs` into those the manifest
//! vouches for and those only the C compiler can (header macros).

use crate::manifest::manifest;
use crate::rustsrc::ghostty_consts;

/// Rust constants named differently in C: `(Rust name, C name)`.
pub const RENAMED: &[(&str, &str)] = &[
    ("GHOSTTY_KEY_LAST", "GHOSTTY_KEY_PASTE"),
    (
        "GHOSTTY_MODE_ALTERNATE_SCROLL",
        "GHOSTTY_MODE_MOUSE_ALTERNATE_SCROLL",
    ),
    (
        "GHOSTTY_MODE_SYNC_OUTPUT",
        "GHOSTTY_MODE_SYNCHRONIZED_OUTPUT",
    ),
];

/// Rust constants that deliberately have no C counterpart.
pub const RUST_ONLY: &[&str] = &[];

/// A constant only the C compiler can evaluate.
pub struct Probed {
    pub rust: String,
    pub c: String,
    pub value: i128,
}

#[derive(Default)]
pub struct Classified {
    /// Wrong value, or a value the test cannot evaluate.
    pub problems: Vec<String>,
    pub probed: Vec<Probed>,
    /// How many constants the manifest checked.
    pub from_manifest: usize,
}

pub fn classify() -> Classified {
    let mut out = Classified::default();
    for c in ghostty_consts() {
        if RUST_ONLY.contains(&c.name.as_str()) {
            continue;
        }
        let c_name: String = RENAMED
            .iter()
            .find(|(rust, _)| *rust == c.name)
            .map_or_else(|| c.name.clone(), |(_, c_name)| (*c_name).to_owned());
        let Some(value) = c.value else {
            out.problems.push(format!(
                "{}: its value is not a literal the test can evaluate",
                c.name
            ));
            continue;
        };
        match manifest().member(&c_name) {
            Some((enum_name, member, expected)) => {
                out.from_manifest += 1;
                if *expected != value {
                    out.problems.push(format!(
                        "{}: {value}, but {enum_name}.{member} is {expected}",
                        c.name
                    ));
                }
            }
            None => out.probed.push(Probed {
                rust: c.name,
                c: c_name,
                value,
            }),
        }
    }
    out
}
