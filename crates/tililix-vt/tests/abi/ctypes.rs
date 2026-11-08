//! The C side of the prototype check: every `GHOSTTY_API` declaration of the
//! public headers, parsed with a deliberately small grammar, and C type
//! spellings reduced to the canonical form of [`crate::manifest`].

use crate::manifest::{ghostty_dir, manifest};
use std::path::Path;
use std::sync::OnceLock;

/// One `GHOSTTY_API` declaration.
pub struct Proto {
    pub name: String,
    /// Return type, as C text.
    pub ret: String,
    /// Parameter types, as C text with the parameter name removed.
    pub params: Vec<String>,
    /// Header file name (`wasm.h` is not part of the shared library).
    pub file: String,
}

/// `text` without `/* .. */` and `// ..` comments.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['/']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("/*") {
            rest = tail.find("*/").map_or("", |end| &tail[end + 2..]);
            out.push(' ');
        } else if tail.starts_with("//") {
            rest = tail.find('\n').map_or("", |end| &tail[end..]);
        } else {
            out.push('/');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn collect_headers(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_headers(&path, out);
        } else if path.extension().is_some_and(|e| e == "h") {
            out.push(path);
        }
    }
}

/// Splits `decl` (`ret name ( params )`) into its parts.
fn parse_decl(decl: &str, file: &str) -> Result<Proto, String> {
    let open = decl.find('(').ok_or("no `(`")?;
    let close = decl.rfind(')').ok_or("no `)`")?;
    let head = decl[..open].trim_end();
    let name_start = head
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1);
    let (ret, name) = (head[..name_start].trim(), &head[name_start..]);
    if ret.is_empty() || name.is_empty() {
        return Err(format!("cannot split `{head}`"));
    }
    let args = decl[open + 1..close].trim();
    let mut params = Vec::new();
    if !args.is_empty() && args != "void" {
        for arg in args.split(',') {
            let spaced = arg.replace('*', " * ");
            let mut tokens: Vec<&str> = spaced.split_whitespace().collect();
            let last = tokens.last().copied().unwrap_or("");
            let is_name = tokens.len() >= 2
                && last != "*"
                && last != "const"
                && !last.is_empty()
                && !tokens[..tokens.len() - 1].iter().all(|t| *t == "const");
            if is_name {
                tokens.pop();
            }
            params.push(tokens.join(" "));
        }
    }
    Ok(Proto {
        name: name.to_owned(),
        ret: ret.to_owned(),
        params,
        file: file.to_owned(),
    })
}

/// Every `GHOSTTY_API` declaration under `include/ghostty/vt/`, sorted by name.
pub fn header_protos() -> &'static Vec<Proto> {
    static CELL: OnceLock<Vec<Proto>> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut files = Vec::new();
        collect_headers(&ghostty_dir().join("include/ghostty/vt"), &mut files);
        files.sort();
        let mut protos = Vec::new();
        for path in files {
            let file = path
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned();
            let text = strip_comments(&std::fs::read_to_string(&path).expect("header"));
            let mut rest = text.as_str();
            while let Some(at) = rest.find("GHOSTTY_API") {
                let line_start = rest[..at].rfind('\n').map_or(0, |i| i + 1);
                let after = &rest[at + "GHOSTTY_API".len()..];
                let is_define = rest[line_start..at].trim_start().starts_with('#');
                let end = after.find(';').unwrap_or(after.len());
                let decl = &after[..end];
                rest = &after[end..];
                if is_define || decl.contains('#') || decl.contains('{') {
                    continue;
                }
                match parse_decl(decl, &file) {
                    Ok(p) => protos.push(p),
                    Err(e) => panic!("{file}: unparsable GHOSTTY_API declaration ({e}): {decl}"),
                }
            }
        }
        protos.sort_by(|a, b| a.name.cmp(&b.name));
        protos
    })
}

/// The exported symbol names (`symbols.txt`).
pub fn symbols() -> Vec<String> {
    let path = ghostty_dir().join("src/terminal/c/abi/symbols.txt");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The canonical Rust spelling of C type text (`const uint8_t *`, `GhosttyTerminal`, ..).
pub fn canon_c(ctype: &str) -> Result<String, String> {
    let spaced = ctype.replace('*', " * ");
    let mut tokens = spaced.split_whitespace().peekable();
    let mut leading_const = false;
    while tokens.peek() == Some(&"const") {
        leading_const = true;
        tokens.next();
    }
    let base = tokens
        .next()
        .ok_or_else(|| format!("empty type `{ctype}`"))?;
    let mut stars = 0usize;
    for t in tokens {
        match t {
            "*" => stars += 1,
            other => return Err(format!("unsupported token `{other}` in `{ctype}`")),
        }
    }
    let base_canon = match base {
        "void" if stars == 0 => "()".to_owned(),
        "void" => "c_void".to_owned(),
        "bool" => "bool".to_owned(),
        "char" => "c_char".to_owned(),
        "int" | "int32_t" => "i32".to_owned(),
        "unsigned" | "uint32_t" => "u32".to_owned(),
        "uint8_t" => "u8".to_owned(),
        "uint16_t" => "u16".to_owned(),
        "uint64_t" | "size_t" => "u64".to_owned(),
        "int64_t" => "i64".to_owned(),
        "float" => "f32".to_owned(),
        "double" => "f64".to_owned(),
        other => {
            let canon = manifest().canon_name(other);
            if canon.starts_with('?') {
                return Err(format!("`{other}` is not a manifest type (in `{ctype}`)"));
            }
            canon
        }
    };
    let mut out = base_canon;
    for level in 0..stars {
        let constness = if level == 0 && leading_const {
            "*const "
        } else {
            "*mut "
        };
        out = format!("{constness}{out}");
    }
    Ok(out)
}
