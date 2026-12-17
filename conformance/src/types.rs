//! Engine-neutral value types that every subject, dump and corpus shares.

/// A grid size in cells; both sides are at least 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

impl Size {
    /// `rows` by `cols`.
    pub const fn new(rows: u16, cols: u16) -> Self {
        Self { rows, cols }
    }
}

/// How much state a dump reads, cheapest first: L0 text and cursor, L1 every cell and colour,
/// L2 the probes read through the reply path on a replayed instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    L0,
    L1,
    L2,
}

/// What the deterministic host answers to a clipboard read (OSC 52 `?`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerPolicy {
    /// The empty answer.
    Deny,
    /// An answer carrying these bytes (as lossy UTF-8).
    AnswerWith(Vec<u8>),
    /// No answer at all.
    CancelAll,
}

/// An sRGB colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// The pane colours a subject starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultColours {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Option<Rgb>,
}

impl Default for DefaultColours {
    fn default() -> Self {
        Self {
            foreground: Rgb(0xdd, 0xdd, 0xdd),
            background: Rgb(0x11, 0x11, 0x11),
            cursor: None,
        }
    }
}

/// Which device-attributes profile a subject answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DaProfile {
    /// What the product answers today (a VT220 profile).
    Product,
}

/// The configuration both subjects of a comparison share.
#[derive(Clone, Debug)]
pub struct SubjectConfig {
    /// History lines kept; `None` means libghostty's unlimited mode.
    pub scrollback: Option<u64>,
    pub colours: DefaultColours,
    pub da: DaProfile,
    /// The XTGETTCAP `TN` answer.
    pub terminfo: String,
    /// Grapheme clustering (mode 2027) at start.
    pub modes_2027: bool,
    /// Oracle only: answer DECRQCRA with these XTCHECKSUM bits (`None` = never answer).
    pub xt_checksum_extension: Option<u8>,
    /// Engine only: whether growing the grid pulls history lines into view (the product's setting).
    pub resize_pull_history: bool,
    /// Kitty graphics on in both subjects: they store images and every dump lists the placements and
    /// the images they show.
    pub graphics: bool,
}

impl Default for SubjectConfig {
    fn default() -> Self {
        Self {
            scrollback: Some(1000),
            colours: DefaultColours::default(),
            da: DaProfile::Product,
            terminfo: "xterm-tililix-256color".to_owned(),
            modes_2027: true,
            xt_checksum_extension: None,
            resize_pull_history: true,
            graphics: false,
        }
    }
}

/// A host-visible effect, in the engine-neutral form both subjects are compared in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NormEvent {
    Bell,
    Title(String),
    Pwd(Vec<u8>),
    Notification {
        title: String,
        body: String,
    },
    /// `Debug` text of the progress state.
    Progress(String),
    ClipboardWrite {
        target: String,
        text: Option<String>,
    },
}

/// Coalesces a batch of effects the way the engine does: the bell once, the last title, pwd and
/// progress and the last clipboard write per location (`Effects::set_clipboard_write` keeps one per
/// location), in the engine's delivery order, then notifications in arrival order.
pub fn normalise_events(events: Vec<NormEvent>) -> Vec<NormEvent> {
    let (mut bell, mut title, mut pwd, mut progress) = (false, None, None, None);
    let mut clips: Vec<(String, Option<String>)> = Vec::new();
    let mut rest = Vec::new();
    for event in events {
        match event {
            NormEvent::Bell => bell = true,
            NormEvent::Title(t) => title = Some(t),
            NormEvent::Pwd(p) => pwd = Some(p),
            NormEvent::Progress(p) => progress = Some(p),
            NormEvent::ClipboardWrite { target, text } => {
                // Last write per target wins, as `Effects` coalesces; the slot keeps its first position.
                match clips.iter_mut().find(|c| c.0 == target) {
                    Some(slot) => slot.1 = text,
                    None => clips.push((target, text)),
                }
            }
            other => rest.push(other),
        }
    }
    let mut out = Vec::new();
    if bell {
        out.push(NormEvent::Bell);
    }
    out.extend(title.map(NormEvent::Title));
    out.extend(pwd.map(NormEvent::Pwd));
    out.extend(progress.map(NormEvent::Progress));
    out.extend(rest);
    // Standard, selection, primary: the order `Effects::drain` delivers them.
    let rank = |target: &str| match target {
        "Standard" => 0,
        "Selection" => 1,
        "Primary" => 2,
        _ => 3,
    };
    clips.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0)));
    out.extend(
        clips
            .into_iter()
            .map(|(target, text)| NormEvent::ClipboardWrite { target, text }),
    );
    out
}

/// Decodes `AB 0c ...` (hex pairs, ASCII whitespace ignored).
pub fn from_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !digits.len().is_multiple_of(2) {
        return Err("odd number of hex digits".to_owned());
    }
    digits
        .chunks(2)
        .map(|p| {
            let s = std::str::from_utf8(p).map_err(|e| e.to_string())?;
            u8::from_str_radix(s, 16).map_err(|e| format!("bad hex pair {s:?}: {e}"))
        })
        .collect()
}

/// Lower-case hex, two digits per byte, no separators.
pub fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
