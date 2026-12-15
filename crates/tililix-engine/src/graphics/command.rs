//! The APC `G` control section: one key table, a total parser and typed per-action views.
//!
//! The control section is the bytes before the first `;` of an APC `G`. [`ControlKeys`]
//! reads it into a table of raw values driven by [`KEYS`]; [`Command`] (below) builds the
//! typed view of one action from it. Nothing here panics on any input.

/// How much of its own replies a command asks the terminal to send (`q=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quiet {
    /// `q=0` or absent: every reply.
    No,
    /// `q=1`: replies other than `OK`.
    Ok,
    /// `q>=2`: no reply at all.
    Failures,
}

/// How a key's value is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// Unsigned 32-bit number, or one non-digit character read as its ASCII code.
    U32,
    /// Signed 32-bit number (`z`, `H`, `V`), stored as its bit pattern.
    I32,
    /// A one-character flag (`a`, `t`, `o`, `d`): the character's ASCII code.
    Char,
}

/// The actions of `a=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the protocol's action names
pub enum Action {
    Query,
    Transmit,
    TransmitDisplay,
    Display,
    Delete,
    Frame,
    Animation,
    Compose,
}

impl Action {
    const fn bit(self) -> u8 {
        match self {
            Action::Query => 1,
            Action::Transmit => 2,
            Action::TransmitDisplay => 4,
            Action::Display => 8,
            Action::Delete => 16,
            Action::Frame => 32,
            Action::Animation => 64,
            Action::Compose => 128,
        }
    }

    fn from_char(c: u8) -> Option<Action> {
        match c {
            b'q' => Some(Action::Query),
            b't' => Some(Action::Transmit),
            b'T' => Some(Action::TransmitDisplay),
            b'p' => Some(Action::Display),
            b'd' => Some(Action::Delete),
            b'f' => Some(Action::Frame),
            b'a' => Some(Action::Animation),
            b'c' => Some(Action::Compose),
            _ => None,
        }
    }
}

/// The set of actions that read a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSet(u8);

impl ActionSet {
    /// Whether `action` reads the key.
    pub const fn contains(self, action: Action) -> bool {
        self.0 & action.bit() != 0
    }

    /// Whether no action reads the key.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// The primary meaning of a key. A letter reused by another action (for example `s` is the
/// width of a transmission and the state of an animation control) keeps one row; the typed
/// views give the per-action meaning and [`KeyDef::actions`] lists who reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // one variant per key, named as in the protocol
pub enum Field {
    Action,
    Medium,
    Format,
    Compression,
    MoreChunks,
    Quiet,
    ImageId,
    ImageNumber,
    PlacementId,
    Width,
    Height,
    Size,
    Offset,
    X,
    Y,
    SourceWidth,
    SourceHeight,
    XOffset,
    YOffset,
    Columns,
    Rows,
    CursorMove,
    Virtual,
    ParentId,
    ParentPlacement,
    HOffset,
    VOffset,
    ZIndex,
    Usage,
    DeleteWhat,
}

/// One row of the key table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDef {
    /// The key letter.
    pub key: u8,
    /// How its value is read.
    pub kind: ValueKind,
    /// Its primary meaning.
    pub field: Field,
    /// The actions that read it.
    pub actions: ActionSet,
}

mod bits {
    pub const Q: u8 = 1;
    pub const T: u8 = 2;
    pub const TD: u8 = 4;
    pub const P: u8 = 8;
    pub const D: u8 = 16;
    pub const F: u8 = 32;
    pub const A: u8 = 64;
    pub const C: u8 = 128;
    pub const ALL: u8 = 255;
}

const fn key(key: u8, kind: ValueKind, field: Field, actions: u8) -> KeyDef {
    KeyDef {
        key,
        kind,
        field,
        actions: ActionSet(actions),
    }
}

/// The control keys, each declared once. The parser, the documentation and the conformance
/// matrix are generated from this table.
pub const KEYS: &[KeyDef] = &[
    key(b'a', ValueKind::Char, Field::Action, bits::ALL),
    key(
        b't',
        ValueKind::Char,
        Field::Medium,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(
        b'f',
        ValueKind::U32,
        Field::Format,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(
        b'o',
        ValueKind::Char,
        Field::Compression,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(
        b'm',
        ValueKind::U32,
        Field::MoreChunks,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(b'q', ValueKind::U32, Field::Quiet, bits::ALL),
    key(b'i', ValueKind::U32, Field::ImageId, bits::ALL),
    key(b'I', ValueKind::U32, Field::ImageNumber, bits::ALL),
    key(b'p', ValueKind::U32, Field::PlacementId, bits::ALL),
    key(
        b's',
        ValueKind::U32,
        Field::Width,
        bits::Q | bits::T | bits::TD | bits::F | bits::A,
    ),
    key(
        b'v',
        ValueKind::U32,
        Field::Height,
        bits::Q | bits::T | bits::TD | bits::F | bits::A,
    ),
    key(
        b'S',
        ValueKind::U32,
        Field::Size,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(
        b'O',
        ValueKind::U32,
        Field::Offset,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(
        b'x',
        ValueKind::U32,
        Field::X,
        bits::TD | bits::P | bits::D | bits::F | bits::C,
    ),
    key(
        b'y',
        ValueKind::U32,
        Field::Y,
        bits::TD | bits::P | bits::D | bits::F | bits::C,
    ),
    key(
        b'w',
        ValueKind::U32,
        Field::SourceWidth,
        bits::TD | bits::P | bits::C,
    ),
    key(
        b'h',
        ValueKind::U32,
        Field::SourceHeight,
        bits::TD | bits::P | bits::C,
    ),
    key(
        b'X',
        ValueKind::U32,
        Field::XOffset,
        bits::TD | bits::P | bits::F | bits::C,
    ),
    key(
        b'Y',
        ValueKind::U32,
        Field::YOffset,
        bits::TD | bits::P | bits::F | bits::C,
    ),
    key(
        b'c',
        ValueKind::U32,
        Field::Columns,
        bits::TD | bits::P | bits::F | bits::A | bits::C,
    ),
    key(
        b'r',
        ValueKind::U32,
        Field::Rows,
        bits::TD | bits::P | bits::D | bits::F | bits::A | bits::C,
    ),
    key(
        b'C',
        ValueKind::U32,
        Field::CursorMove,
        bits::TD | bits::P | bits::C,
    ),
    key(b'U', ValueKind::U32, Field::Virtual, bits::TD | bits::P),
    key(b'P', ValueKind::U32, Field::ParentId, bits::TD | bits::P),
    key(
        b'Q',
        ValueKind::U32,
        Field::ParentPlacement,
        bits::TD | bits::P,
    ),
    key(b'H', ValueKind::I32, Field::HOffset, bits::TD | bits::P),
    key(b'V', ValueKind::I32, Field::VOffset, bits::TD | bits::P),
    key(
        b'z',
        ValueKind::I32,
        Field::ZIndex,
        bits::TD | bits::P | bits::D | bits::F | bits::A,
    ),
    key(
        b'N',
        ValueKind::U32,
        Field::Usage,
        bits::Q | bits::T | bits::TD | bits::F,
    ),
    key(b'd', ValueKind::Char, Field::DeleteWhat, bits::D),
];

/// Why a control section cannot become a command. None of these gets a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlError {
    /// The last segment has no `=` (`a=1,b`, `a=1,`).
    Malformed,
    /// `a=` is not one of `q t T p d f a c`.
    UnknownAction,
    /// `t=` is not one of `d f t s`.
    UnknownMedium,
    /// `d=` is not a delete selector.
    UnknownDelete,
}

/// The raw values of a control section, one slot per row of [`KEYS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlKeys {
    values: [Option<u32>; KEYS.len()],
}

impl ControlKeys {
    /// Reads a control section (the bytes before the first `;`). Unknown keys, keys longer
    /// than one byte and values that do not parse are ignored, and parsing resumes at the
    /// next `,`. Fails only when the last segment has no `=`; an empty section is valid.
    pub fn parse(control: &[u8]) -> Result<ControlKeys, ControlError> {
        let mut keys = ControlKeys {
            values: [None; KEYS.len()],
        };
        if control.is_empty() {
            return Ok(keys);
        }
        let mut last_has_value = false;
        for segment in control.split(|b| *b == b',') {
            let Some(eq) = segment.iter().position(|b| *b == b'=') else {
                last_has_value = false;
                continue;
            };
            last_has_value = true;
            let (name, rest) = segment.split_at(eq);
            let value = rest.get(1..).unwrap_or(&[]);
            if let [key] = name {
                keys.store(*key, value);
            }
        }
        if last_has_value {
            Ok(keys)
        } else {
            Err(ControlError::Malformed)
        }
    }

    /// The value of `key` as read, or `None` when absent, ignored or not a table key. A
    /// signed key's value is its bit pattern; use [`ControlKeys::get_i32`].
    pub fn get(&self, key: u8) -> Option<u32> {
        let pos = KEYS.iter().position(|def| def.key == key)?;
        self.values.get(pos).copied().flatten()
    }

    /// The value of a signed key (`z`, `H`, `V`).
    pub fn get_i32(&self, key: u8) -> Option<i32> {
        self.get(key).map(|v| i32::from_ne_bytes(v.to_ne_bytes()))
    }

    fn store(&mut self, key: u8, value: &[u8]) {
        let Some(pos) = KEYS.iter().position(|def| def.key == key) else {
            return;
        };
        let Some(def) = KEYS.get(pos) else {
            return;
        };
        let Some(parsed) = parse_value(def.kind, value) else {
            return;
        };
        if let Some(slot) = self.values.get_mut(pos) {
            *slot = Some(parsed);
        }
    }
}

fn parse_value(kind: ValueKind, value: &[u8]) -> Option<u32> {
    if let [only] = value {
        if !only.is_ascii_digit() {
            return Some(u32::from(*only));
        }
    }
    if value.is_empty() || value.len() > 11 {
        return None;
    }
    match kind {
        ValueKind::I32 => parse_i32(value).map(|v| u32::from_ne_bytes(v.to_ne_bytes())),
        ValueKind::U32 | ValueKind::Char => parse_u32(value),
    }
}

fn parse_u32(digits: &[u8]) -> Option<u32> {
    let mut acc: u32 = 0;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        let value = u32::from(*digit).saturating_sub(u32::from(b'0'));
        acc = acc.checked_mul(10)?.checked_add(value)?;
    }
    Some(acc)
}

fn parse_i32(text: &[u8]) -> Option<i32> {
    let (negative, digits) = match text.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, text),
    };
    if digits.is_empty() {
        return None;
    }
    let mut acc: i64 = 0;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        let value = i64::from(*digit).saturating_sub(i64::from(b'0'));
        acc = acc.checked_mul(10)?.checked_add(value)?;
    }
    let signed = if negative { acc.checked_neg()? } else { acc };
    i32::try_from(signed).ok()
}

/// Pixel format of a transmission (`f=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // 24, 32 (or 0) and 100; `Unknown` carries any other value
pub enum Format {
    Rgb,
    Rgba,
    Png,
    Unknown,
}

/// Transmission medium (`t=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // `d`, `f`, `t`, `s`
pub enum Medium {
    Direct,
    File,
    TempFile,
    SharedMemory,
}

/// Compression (`o=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // `Unknown` carries any value other than `z`
pub enum Compression {
    None,
    Zlib,
    Unknown,
}

/// Cursor movement after a placement (`C=`): only the value 1 keeps the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum CursorMove {
    After,
    None,
}

/// How a frame or compose pixel combines with the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Composition {
    AlphaBlend,
    Overwrite,
}

/// The `s=` of `a=a`: what to do with the animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // 1 stop, 2 run and wait, 3 run; anything else is `Invalid` (ignored)
pub enum AnimationAction {
    Invalid,
    Stop,
    RunWait,
    Run,
}

/// The transmission keys of `a=t`, `a=T`, `a=q` and `a=f`: `f t o m s v S O i I p N`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct Transmission {
    pub format: Format,
    pub medium: Medium,
    pub compression: Compression,
    pub width: u32,
    pub height: u32,
    pub size: u32,
    pub offset: u32,
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub more_chunks: bool,
    pub transient: bool,
}

/// The display keys of `a=p` and `a=T`: `i I p x y w h X Y c r C U P Q H V z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct Display {
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub columns: u32,
    pub rows: u32,
    pub cursor_move: CursorMove,
    pub virtual_placement: bool,
    pub parent_id: u32,
    pub parent_placement: u32,
    pub h_offset: i32,
    pub v_offset: i32,
    pub z: i32,
}

/// What `a=d` selects (`d=`): the lowercase letter keeps the image data, the uppercase one
/// frees it (`Delete::free`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the variants follow the selector letters, the fields the keys
pub enum DeleteTarget {
    All,
    Id {
        image_id: u32,
        placement_id: u32,
    },
    Newest {
        image_number: u32,
        placement_id: u32,
    },
    AtCursor,
    Frames {
        image_id: u32,
        image_number: u32,
        frame: u32,
    },
    AtCell {
        x: u32,
        y: u32,
    },
    AtCellZ {
        x: u32,
        y: u32,
        z: i32,
    },
    Range {
        first: u32,
        last: u32,
    },
    Column {
        x: u32,
    },
    Row {
        y: u32,
    },
    ZIndex {
        z: i32,
    },
}

/// `a=d`: a selector, whether it frees image data, and the raw `i I p` the exclusion check
/// of ids reads whatever the selector is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct Delete {
    pub target: DeleteTarget,
    pub free: bool,
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
}

/// `a=f`: a transmission plus the frame keys `x y c r z X Y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct FrameLoad {
    pub transmission: Transmission,
    pub x: u32,
    pub y: u32,
    pub create_frame: u32,
    pub edit_frame: u32,
    pub gap_ms: i32,
    pub composition: Composition,
    /// `0xRRGGBBAA` of `Y=` as `[r, g, b, a]`.
    pub background: [u8; 4],
}

/// `a=a`: `i I p s r z c v`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct AnimationControl {
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub action: AnimationAction,
    pub frame: u32,
    pub gap_ms: i32,
    pub current_frame: u32,
    pub loops: u32,
}

/// `a=c`: `i I p c r x y w h X Y C`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the field names follow the keys
pub struct Compose {
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
    pub dest_frame: u32,
    pub source_frame: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub left: u32,
    pub top: u32,
    pub composition: Composition,
}

/// The typed keys of one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // one variant per action
pub enum Control {
    Query(Transmission),
    Transmit(Transmission),
    TransmitDisplay {
        transmission: Transmission,
        display: Display,
    },
    Display(Display),
    Delete(Delete),
    Frame(FrameLoad),
    Animation(AnimationControl),
    Compose(Compose),
}

/// The image and placement ids a command names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // 0 means absent
pub struct Identifiers {
    pub image_id: u32,
    pub image_number: u32,
    pub placement_id: u32,
}

/// The data a command carries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[allow(missing_docs)] // `Staged` is the decoded payload
pub enum Payload {
    None,
    Staged(Vec<u8>),
}

/// One APC `G` command: typed keys, the quiet level and the payload. Unknown or `Invalid`
/// commands never exist as a `Command`: they fail to parse and get no reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The typed keys of the action.
    pub control: Control,
    /// The `q=` level.
    pub quiet: Quiet,
    /// The decoded payload, if any.
    pub payload: Payload,
}

impl Command {
    /// Reads a control section (bytes before the first `;`) and attaches `payload`.
    pub fn parse(control: &[u8], payload: Payload) -> Result<Command, ControlError> {
        let keys = ControlKeys::parse(control)?;
        Command::from_keys(&keys, payload)
    }

    /// Builds the typed view of the action named by `a=` (default `t`).
    pub fn from_keys(keys: &ControlKeys, payload: Payload) -> Result<Command, ControlError> {
        let action = match keys.get(b'a') {
            None => Action::Transmit,
            Some(value) => u8::try_from(value)
                .ok()
                .and_then(Action::from_char)
                .ok_or(ControlError::UnknownAction)?,
        };
        let control = match action {
            Action::Query => Control::Query(Transmission::from_keys(keys)?),
            Action::Transmit => Control::Transmit(Transmission::from_keys(keys)?),
            Action::TransmitDisplay => Control::TransmitDisplay {
                transmission: Transmission::from_keys(keys)?,
                display: Display::from_keys(keys),
            },
            Action::Display => Control::Display(Display::from_keys(keys)),
            Action::Delete => Control::Delete(Delete::from_keys(keys)?),
            Action::Frame => Control::Frame(FrameLoad::from_keys(keys)?),
            Action::Animation => Control::Animation(AnimationControl::from_keys(keys)),
            Action::Compose => Control::Compose(Compose::from_keys(keys)),
        };
        let quiet = match keys.get(b'q') {
            None | Some(0) => Quiet::No,
            Some(1) => Quiet::Ok,
            Some(_) => Quiet::Failures,
        };
        Ok(Command {
            control,
            quiet,
            payload,
        })
    }

    /// The action this command performs.
    pub fn action(&self) -> Action {
        match self.control {
            Control::Query(_) => Action::Query,
            Control::Transmit(_) => Action::Transmit,
            Control::TransmitDisplay { .. } => Action::TransmitDisplay,
            Control::Display(_) => Action::Display,
            Control::Delete(_) => Action::Delete,
            Control::Frame(_) => Action::Frame,
            Control::Animation(_) => Action::Animation,
            Control::Compose(_) => Action::Compose,
        }
    }

    /// The ids the command names, whatever its action.
    pub fn identifiers(&self) -> Identifiers {
        let ids = |image_id, image_number, placement_id| Identifiers {
            image_id,
            image_number,
            placement_id,
        };
        match self.control {
            Control::Query(t)
            | Control::Transmit(t)
            | Control::TransmitDisplay {
                transmission: t, ..
            } => ids(t.image_id, t.image_number, t.placement_id),
            Control::Display(d) => ids(d.image_id, d.image_number, d.placement_id),
            Control::Delete(d) => ids(d.image_id, d.image_number, d.placement_id),
            Control::Frame(f) => ids(
                f.transmission.image_id,
                f.transmission.image_number,
                f.transmission.placement_id,
            ),
            Control::Animation(a) => ids(a.image_id, a.image_number, a.placement_id),
            Control::Compose(c) => ids(c.image_id, c.image_number, c.placement_id),
        }
    }
}

fn number(keys: &ControlKeys, key: u8) -> u32 {
    keys.get(key).unwrap_or(0)
}

fn signed(keys: &ControlKeys, key: u8) -> i32 {
    keys.get_i32(key).unwrap_or(0)
}

impl Transmission {
    fn from_keys(keys: &ControlKeys) -> Result<Transmission, ControlError> {
        let format = match keys.get(b'f') {
            None | Some(0 | 32) => Format::Rgba,
            Some(24) => Format::Rgb,
            Some(100) => Format::Png,
            Some(_) => Format::Unknown,
        };
        let medium = match keys.get(b't') {
            None => Medium::Direct,
            Some(value) => match u8::try_from(value) {
                Ok(b'd') => Medium::Direct,
                Ok(b'f') => Medium::File,
                Ok(b't') => Medium::TempFile,
                Ok(b's') => Medium::SharedMemory,
                _ => return Err(ControlError::UnknownMedium),
            },
        };
        let compression = match keys.get(b'o') {
            None => Compression::None,
            Some(value) if value == u32::from(b'z') => Compression::Zlib,
            Some(_) => Compression::Unknown,
        };
        Ok(Transmission {
            format,
            medium,
            compression,
            width: number(keys, b's'),
            height: number(keys, b'v'),
            size: number(keys, b'S'),
            offset: number(keys, b'O'),
            image_id: number(keys, b'i'),
            image_number: number(keys, b'I'),
            placement_id: number(keys, b'p'),
            more_chunks: medium == Medium::Direct && number(keys, b'm') > 0,
            transient: number(keys, b'N') & 1 == 1,
        })
    }
}

impl Display {
    fn from_keys(keys: &ControlKeys) -> Display {
        Display {
            image_id: number(keys, b'i'),
            image_number: number(keys, b'I'),
            placement_id: number(keys, b'p'),
            x: number(keys, b'x'),
            y: number(keys, b'y'),
            width: number(keys, b'w'),
            height: number(keys, b'h'),
            x_offset: number(keys, b'X'),
            y_offset: number(keys, b'Y'),
            columns: number(keys, b'c'),
            rows: number(keys, b'r'),
            cursor_move: if keys.get(b'C') == Some(1) {
                CursorMove::None
            } else {
                CursorMove::After
            },
            virtual_placement: number(keys, b'U') != 0,
            parent_id: number(keys, b'P'),
            parent_placement: number(keys, b'Q'),
            h_offset: signed(keys, b'H'),
            v_offset: signed(keys, b'V'),
            z: signed(keys, b'z'),
        }
    }
}

impl Delete {
    fn from_keys(keys: &ControlKeys) -> Result<Delete, ControlError> {
        let what = match keys.get(b'd') {
            None => b'a',
            Some(value) => u8::try_from(value).map_err(|_| ControlError::UnknownDelete)?,
        };
        let free = what.is_ascii_uppercase();
        let target = match what.to_ascii_lowercase() {
            b'a' => DeleteTarget::All,
            b'i' => DeleteTarget::Id {
                image_id: number(keys, b'i'),
                placement_id: number(keys, b'p'),
            },
            b'n' => DeleteTarget::Newest {
                image_number: number(keys, b'I'),
                placement_id: number(keys, b'p'),
            },
            b'c' => DeleteTarget::AtCursor,
            b'f' => DeleteTarget::Frames {
                image_id: number(keys, b'i'),
                image_number: number(keys, b'I'),
                frame: number(keys, b'r'),
            },
            b'p' => DeleteTarget::AtCell {
                x: number(keys, b'x'),
                y: number(keys, b'y'),
            },
            b'q' => DeleteTarget::AtCellZ {
                x: number(keys, b'x'),
                y: number(keys, b'y'),
                z: signed(keys, b'z'),
            },
            b'r' => DeleteTarget::Range {
                first: number(keys, b'x'),
                last: number(keys, b'y'),
            },
            b'x' => DeleteTarget::Column {
                x: number(keys, b'x'),
            },
            b'y' => DeleteTarget::Row {
                y: number(keys, b'y'),
            },
            b'z' => DeleteTarget::ZIndex {
                z: signed(keys, b'z'),
            },
            _ => return Err(ControlError::UnknownDelete),
        };
        Ok(Delete {
            target,
            free,
            image_id: number(keys, b'i'),
            image_number: number(keys, b'I'),
            placement_id: number(keys, b'p'),
        })
    }
}

impl FrameLoad {
    fn from_keys(keys: &ControlKeys) -> Result<FrameLoad, ControlError> {
        Ok(FrameLoad {
            transmission: Transmission::from_keys(keys)?,
            x: number(keys, b'x'),
            y: number(keys, b'y'),
            create_frame: number(keys, b'c'),
            edit_frame: number(keys, b'r'),
            gap_ms: signed(keys, b'z'),
            composition: if keys.get(b'X') == Some(1) {
                Composition::Overwrite
            } else {
                Composition::AlphaBlend
            },
            background: number(keys, b'Y').to_be_bytes(),
        })
    }
}

impl AnimationControl {
    fn from_keys(keys: &ControlKeys) -> AnimationControl {
        AnimationControl {
            image_id: number(keys, b'i'),
            image_number: number(keys, b'I'),
            placement_id: number(keys, b'p'),
            action: match keys.get(b's') {
                Some(1) => AnimationAction::Stop,
                Some(2) => AnimationAction::RunWait,
                Some(3) => AnimationAction::Run,
                _ => AnimationAction::Invalid,
            },
            frame: number(keys, b'r'),
            gap_ms: signed(keys, b'z'),
            current_frame: number(keys, b'c'),
            loops: number(keys, b'v'),
        }
    }
}

impl Compose {
    fn from_keys(keys: &ControlKeys) -> Compose {
        Compose {
            image_id: number(keys, b'i'),
            image_number: number(keys, b'I'),
            placement_id: number(keys, b'p'),
            dest_frame: number(keys, b'c'),
            source_frame: number(keys, b'r'),
            x: number(keys, b'x'),
            y: number(keys, b'y'),
            width: number(keys, b'w'),
            height: number(keys, b'h'),
            left: number(keys, b'X'),
            top: number(keys, b'Y'),
            composition: if number(keys, b'C') == 0 {
                Composition::AlphaBlend
            } else {
                Composition::Overwrite
            },
        }
    }
}
