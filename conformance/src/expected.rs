//! Hand-written expected dumps: a stream, a level and the flattened keys a correct terminal shows.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use serde::Deserialize;

use crate::dump::{attr, CellDump, Colour, RowDump, ScreenProbe, StateDump, Width};
use crate::subject::SubjectNew;
use crate::types::{from_hex, Level, NormEvent, Size, SubjectConfig};

/// One expected dump.
#[derive(Clone, Debug, Deserialize)]
pub struct Expected {
    pub name: String,
    pub rows: u16,
    pub cols: u16,
    /// `L0`, `L1` or `L2`; `L1` when omitted.
    #[serde(default = "default_level")]
    pub level: String,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub input_hex: Option<String>,
    /// Flattened key to canonical value; only these keys are checked (none: the stream is only compared).
    #[serde(default)]
    pub expect: BTreeMap<String, String>,
    /// Where the case came from.
    #[serde(default)]
    pub note: String,
    /// Registry row ids the case exercises, beyond what its stream shows.
    #[serde(default)]
    pub covers: Vec<String>,
    /// The test the stream was ported from.
    #[serde(default)]
    pub source: String,
    /// The licence of the ported test.
    #[serde(default)]
    pub licence: String,
    /// Who decided the expected behaviour: `ghostty`, `xterm`, `hand`.
    #[serde(default)]
    pub authority: String,
    /// `same` (the engine equals the oracle) or `differs:<divergence id>`.
    #[serde(default)]
    pub oracle: String,
    /// Both subjects run with Kitty graphics on, and the dump lists placements and images.
    #[serde(default)]
    pub graphics: bool,
}

fn default_level() -> String {
    "L1".to_owned()
}

#[derive(Deserialize)]
struct File {
    dump: Vec<Expected>,
}

/// Reads every `*.toml` of `dir`, in name order.
pub fn load_dir(dir: &Path) -> Result<Vec<Expected>, String> {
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
        let file: File = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        out.extend(file.dump);
    }
    Ok(out)
}

impl Expected {
    /// The stream bytes (`input` as UTF-8, or `input_hex`).
    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        match (&self.input, &self.input_hex) {
            (Some(t), None) => Ok(t.as_bytes().to_vec()),
            (None, Some(h)) => from_hex(h),
            _ => Err(format!("{}: exactly one of input and input_hex", self.name)),
        }
    }

    fn level(&self) -> Result<Level, String> {
        match self.level.as_str() {
            "L0" => Ok(Level::L0),
            "L1" => Ok(Level::L1),
            "L2" => Ok(Level::L2),
            other => Err(format!("{}: unknown level {other}", self.name)),
        }
    }
}

/// Bytes as `\x1b`-style text: printable ASCII as is, backslash doubled, the rest `\xNN`.
pub fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(b)),
            _ => {
                let _ = write!(out, "\\x{b:02x}");
            }
        }
    }
    out
}

fn colour(c: Colour) -> String {
    match c {
        Colour::Default => "default".to_owned(),
        Colour::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn rgb(c: Option<(u8, u8, u8)>) -> String {
    c.map_or_else(
        || "none".to_owned(),
        |(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}"),
    )
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "none".to_owned(), |x| x.to_string())
}

fn opt_bytes(v: &Option<Vec<u8>>) -> String {
    v.as_deref().map_or_else(|| "none".to_owned(), escape)
}

/// The event as one line.
pub fn event_text(e: &NormEvent) -> String {
    match e {
        NormEvent::Bell => "bell".to_owned(),
        NormEvent::Title(t) => format!("title:{t}"),
        NormEvent::Pwd(p) => format!("pwd:{}", escape(p)),
        NormEvent::Notification { title, body } => format!("notify:{title}|{body}"),
        NormEvent::Progress(p) => format!("progress:{p}"),
        NormEvent::ClipboardWrite { target, text } => {
            format!(
                "clipboard-write:{target}:{}",
                text.as_deref().unwrap_or("none")
            )
        }
    }
}

fn cell_keys(out: &mut BTreeMap<String, String>, base: &str, c: &CellDump) {
    let width = match c.width {
        Width::Narrow => "narrow",
        Width::Wide => "wide",
        Width::SpacerTail => "tail",
        Width::SpacerHead => "head",
    };
    out.insert(format!("{base}.text"), c.text.clone());
    out.insert(format!("{base}.width"), width.to_owned());
    out.insert(format!("{base}.fg"), colour(c.fg));
    out.insert(format!("{base}.bg"), colour(c.bg));
    out.insert(
        format!("{base}.underline_colour"),
        colour(c.underline_colour),
    );
    out.insert(format!("{base}.underline"), c.underline.to_string());
    out.insert(format!("{base}.attrs"), c.attrs.to_string());
    out.insert(
        format!("{base}.link"),
        c.link.as_deref().map(escape).unwrap_or_default(),
    );
}

fn row_keys(out: &mut BTreeMap<String, String>, base: &str, rows: &[RowDump]) {
    out.insert(format!("{base}.len"), rows.len().to_string());
    for (r, row) in rows.iter().enumerate() {
        out.insert(format!("{base}.{r}.text"), row.text.clone());
        out.insert(format!("{base}.{r}.wrapped"), row.wrapped.to_string());
        for (c, cell) in row.cells.iter().enumerate() {
            cell_keys(out, &format!("{base}.{r}.cells.{c}"), cell);
        }
    }
}

fn screen_probe_keys(out: &mut BTreeMap<String, String>, base: &str, p: &ScreenProbe) {
    out.insert(format!("{base}.pen"), opt_bytes(&p.pen));
    out.insert(
        format!("{base}.saved_cursor"),
        p.saved_cursor
            .map_or_else(|| "none".to_owned(), |(r, c)| format!("{r},{c}")),
    );
    out.insert(format!("{base}.charsets"), p.charsets.clone());
    out.insert(format!("{base}.kitty_flags"), opt(p.kitty_flags));
    row_keys(out, &format!("{base}.cells"), &p.cells);
}

/// Every field of a dump as a `key -> canonical text` pair; the vocabulary of the expected files.
pub fn flatten(d: &StateDump) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    out.insert("size".into(), format!("{}x{}", d.size.rows, d.size.cols));
    out.insert("screen_key".into(), d.screen_key.clone());
    row_keys(&mut out, "screen", &d.screen);
    out.insert("history.len".into(), d.history.len().to_string());
    for (i, l) in d.history.iter().enumerate() {
        out.insert(format!("history.{i}"), l.clone());
    }
    out.insert("cursor.row".into(), opt(d.cursor.row));
    out.insert("cursor.col".into(), opt(d.cursor.col));
    out.insert(
        "cursor.pending_wrap".into(),
        d.cursor.pending_wrap.to_string(),
    );
    out.insert("cursor.shape".into(), d.cursor.shape.clone());
    out.insert("cursor.visible".into(), d.cursor.visible.to_string());
    out.insert("cursor.blinking".into(), d.cursor.blinking.to_string());
    out.insert("title".into(), d.title.clone());
    out.insert("pwd".into(), opt_bytes(&d.pwd));
    out.insert("colours.fg".into(), rgb(d.colours.fg));
    out.insert("colours.bg".into(), rgb(d.colours.bg));
    out.insert("colours.cursor".into(), rgb(d.colours.cursor));
    out.insert(
        "modes.reverse_video".into(),
        d.modes.reverse_video.to_string(),
    );
    out.insert(
        "modes.mouse_tracking".into(),
        d.modes.mouse_tracking.to_string(),
    );
    out.insert("modes.alt_screen".into(), d.modes.alt_screen.to_string());
    out.insert("replies.len".into(), d.replies.len().to_string());
    for (i, r) in d.replies.iter().enumerate() {
        out.insert(format!("replies.{i}"), escape(r));
    }
    out.insert("events.len".into(), d.events.len().to_string());
    for (i, e) in d.events.iter().enumerate() {
        out.insert(format!("events.{i}"), event_text(e));
    }
    if let Some(p) = &d.probes {
        for m in &p.modes {
            let key = if m.ansi {
                format!("probes.modes.ansi.{}", m.number)
            } else {
                format!("probes.modes.{}", m.number)
            };
            out.insert(key, opt(m.state));
        }
        out.insert("probes.modes.len".into(), p.modes.len().to_string());
        out.insert("probes.margins.top_bottom".into(), opt_bytes(&p.top_bottom));
        out.insert("probes.margins.left_right".into(), opt_bytes(&p.left_right));
        out.insert("probes.cursor_style".into(), opt_bytes(&p.cursor_style));
        out.insert(
            "probes.tabs".into(),
            p.tabs
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
        screen_probe_keys(&mut out, "probes.active", &p.active);
        screen_probe_keys(&mut out, "probes.inactive", &p.inactive);
    }
    out
}

/// Builds a subject of type `S`, feeds the case and compares the listed keys.
pub fn check<S: SubjectNew>(case: &Expected) -> Result<(), String> {
    let cfg = SubjectConfig {
        graphics: case.graphics,
        ..SubjectConfig::default()
    };
    let mut subject = S::new(Size::new(case.rows, case.cols), &cfg);
    subject.feed(&case.bytes()?);
    let flat = flatten(&subject.dump(case.level()?));
    let mut errors = Vec::new();
    for (key, want) in &case.expect {
        match flat.get(key) {
            None => errors.push(format!("{key}: the dump has no such key")),
            Some(got) if got != want => {
                errors.push(format!("{key}: expected {want:?}, got {got:?}"))
            }
            Some(_) => {}
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[allow(dead_code)]
const _ATTR_BITS: [u8; 6] = [
    attr::BOLD,
    attr::ITALIC,
    attr::STRIKE,
    attr::INVERSE,
    attr::DIM,
    attr::INVISIBLE,
];
