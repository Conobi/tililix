//! `cargo xtask gen-unicode [--check]`: regenerate the engine's Unicode tables.
//!
//! The table is derived from `icu_properties` 2.4.0 (Unicode 18.0.0) and the checked-in
//! `emoji_vs.rs`; nothing is fetched. A Unicode bump is: raise the `icu_properties` pin (and
//! `icu_segmenter`) to the release that names the new version, run `cargo xtask gen-unicode`,
//! run `cargo xtask refresh-emoji-vs` after updating its pinned hash, and review the table
//! diff and the golden (a new golden comes from the Zig dumper against upstream Ghostty at
//! the new version, never silently from this table).

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::emoji_vs::parse_rendered;
use crate::fetch::sha256_hex;
use crate::icu::{compute, ICU_PROPERTIES_VERSION, UNICODE_VERSION};
use crate::tables::{best, render, Header, BUDGET_BYTES};

/// Usage line for `help`.
pub const USAGE: &str = "gen-unicode [--check]";
/// Summary line for `help`.
pub const SUMMARY: &str =
    "regenerate the engine's Unicode tables (--check: compare, write nothing)";

/// The engine's generated property table, relative to the repository root.
pub const TABLES_FILE: &str = "crates/tililix-engine/src/unicode/tables.rs";

/// The engine's generated list of text-style variation bases.
pub const EMOJI_VS_FILE: &str = "crates/tililix-engine/src/unicode/emoji_vs.rs";

/// The derivation's source text, hashed into the header so editing it makes the table stale.
const DERIVE_SOURCE: &str = include_str!("derive.rs");

/// The repository root, one level above this crate.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask sits directly under the repository root")
        .to_path_buf()
}

/// The text of `tables.rs` for the repository at `root`, derived offline from ICU4X and the
/// checked-in variation list. Fails when the smallest layout is over the 64 KiB budget.
pub fn generate(root: &Path) -> Result<String, Box<dyn Error>> {
    let emoji_source = fs::read_to_string(root.join(EMOJI_VS_FILE))?;
    let emoji_vs = parse_rendered(&emoji_source)?;
    let computed = compute(&emoji_vs)?;
    let tables = best(&computed.words)?;
    if tables.byte_size() > BUDGET_BYTES {
        return Err(format!(
            "the smallest layout takes {} bytes, over the {BUDGET_BYTES} byte budget",
            tables.byte_size()
        )
        .into());
    }
    let header = Header {
        unicode: UNICODE_VERSION.to_string(),
        icu_properties: ICU_PROPERTIES_VERSION.to_string(),
        derive_sha256: sha256_hex(DERIVE_SOURCE.as_bytes()),
        emoji_vs_sha256: sha256_hex(emoji_source.as_bytes()),
        assigned: computed.assigned,
    };
    Ok(render(&tables, &header))
}

/// Writes the table, or with `--check` compares it with the checked-in file (exit 1 when stale).
pub fn run(args: &[String], err: &mut dyn Write) -> u8 {
    let check = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => {
            let _ = writeln!(err, "usage: cargo xtask {USAGE}");
            return 2;
        }
    };
    let root = repo_root();
    let generated = match generate(&root) {
        Ok(text) => text,
        Err(e) => {
            let _ = writeln!(err, "xtask gen-unicode: {e}");
            return 1;
        }
    };
    let path = root.join(TABLES_FILE);
    if check {
        return if fs::read_to_string(&path).is_ok_and(|current| current == generated) {
            0
        } else {
            let _ = writeln!(
                err,
                "xtask gen-unicode: {TABLES_FILE} is stale; run `cargo xtask gen-unicode`"
            );
            1
        };
    }
    match fs::write(&path, &generated) {
        Ok(()) => {
            let _ = writeln!(
                err,
                "xtask gen-unicode: wrote {TABLES_FILE} ({} bytes of source)",
                generated.len()
            );
            0
        }
        Err(e) => {
            let _ = writeln!(err, "xtask gen-unicode: {}: {e}", path.display());
            1
        }
    }
}
