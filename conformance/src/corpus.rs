//! The streams the harness feeds both subjects: committed cases and seeded shapes.

use std::path::Path;

use serde::Deserialize;

use crate::expected::Expected;
use crate::shapes::{generate, SHAPES};
use crate::types::Size;

/// A named byte stream and the grid it runs on.
#[derive(Clone, Debug)]
pub struct Stream {
    pub name: String,
    pub size: Size,
    pub bytes: Vec<u8>,
}

#[derive(Deserialize)]
struct CaseFile {
    case: Vec<Expected>,
}

/// Reads every `*.toml` of `dir` holding `[[case]]` tables, in name order. A case is the same
/// record as an expected dump: a stream, a grid and optional expectations.
pub fn load_cases(dir: &Path) -> Result<Vec<Expected>, String> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file: CaseFile =
            toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        out.extend(file.case);
    }
    Ok(out)
}

/// Every stream of the corpora: the committed cases in `cases_dir`, then each seeded shape at
/// `shape_len` bytes on a 24 by 80 grid.
pub fn streams(cases_dir: &Path, shape_len: usize) -> Result<Vec<Stream>, String> {
    let mut out = Vec::new();
    for case in load_cases(cases_dir)? {
        let bytes = case.bytes()?;
        out.push(Stream {
            name: format!("case:{}", case.name),
            size: Size::new(case.rows, case.cols),
            bytes,
        });
    }
    for name in SHAPES {
        let bytes = generate(name, 0x5eed, shape_len).expect("every listed shape generates");
        out.push(Stream {
            name: format!("shape:{name}"),
            size: Size::new(24, 80),
            bytes,
        });
    }
    Ok(out)
}
