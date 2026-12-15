//! The PC-style function-key table: the bytes a key sends, by modifiers and modes.
//!
//! One row here stands for what Ghostty's `function_keys.zig` writes as up to 15 entries:
//! its `pcStyle` helper expands one format string into one entry per non-empty modifier
//! set, and those 15 sets are exactly "every non-empty binding set", so a single
//! [`ModsMatch::NonEmpty`] row with a [`Seq::Pc`] sequence is the same table. Rows keep
//! Ghostty's order because the first match wins within a key.

use super::bytes::{KeyBytes, OutputFull};
use super::key::Key;
use crate::input::Mods;

/// Binding modifier bits, equal to the low four bits of [`Mods`].
const SHIFT: u8 = 1;
const CTRL: u8 = 2;
const ALT: u8 = 4;
const SUPER: u8 = 8;

/// Which binding modifier sets a row accepts (locks and side bits are never compared).
#[derive(Clone, Copy, Debug)]
pub(crate) enum ModsMatch {
    /// Every set, the empty one included (Ghostty's empty-means-any entry).
    Any,
    /// Only the empty set.
    Empty,
    /// Every set except the empty one (the 15 sets of Ghostty's modifier list).
    NonEmpty,
    /// Exactly these bits.
    Exact(u8),
}

impl ModsMatch {
    const fn accepts(self, bits: u8) -> bool {
        match self {
            ModsMatch::Any => true,
            ModsMatch::Empty => bits == 0,
            ModsMatch::NonEmpty => bits != 0,
            ModsMatch::Exact(want) => bits == want,
        }
    }
}

/// The bytes a matching row sends.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Seq {
    /// These bytes as written.
    Fixed(&'static [u8]),
    /// `prefix`, the xterm modifier parameter in decimal, then `suffix`.
    Pc {
        /// Bytes before the parameter.
        prefix: &'static [u8],
        /// Bytes after the parameter.
        suffix: &'static [u8],
    },
}

/// One row: a key, the state it needs and the bytes it sends.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FunctionKey {
    pub(crate) key: Key,
    pub(crate) mods: ModsMatch,
    /// DECCKM requirement: `Some(true)` application, `Some(false)` normal, `None` either.
    pub(crate) cursor: Option<bool>,
    /// Keypad application requirement, after mode 1035 is applied.
    pub(crate) keypad: Option<bool>,
    /// modifyOtherKeys state 2 requirement: `Some(true)` needs it, `Some(false)` forbids it.
    pub(crate) modify_other_keys: Option<bool>,
    pub(crate) seq: Seq,
    /// What DECBKM (Backspace sends 0x08) replaces `seq` with.
    pub(crate) decbkm: Option<&'static [u8]>,
}

impl FunctionKey {
    fn accepts(&self, bits: u8, cursor_app: bool, keypad_app: bool, mok2: bool) -> bool {
        self.mods.accepts(bits)
            && self.cursor.is_none_or(|want| want == cursor_app)
            && self.keypad.is_none_or(|want| want == keypad_app)
            && self.modify_other_keys.is_none_or(|want| want == mok2)
    }

    /// Writes the row's bytes; `mods` is the full set (only its binding bits count).
    pub(crate) fn write(
        &self,
        mods: Mods,
        backarrow_sends_bs: bool,
        out: &mut KeyBytes,
    ) -> Result<(), OutputFull> {
        if backarrow_sends_bs {
            if let Some(bytes) = self.decbkm {
                return out.push_slice(bytes);
            }
        }
        match self.seq {
            Seq::Fixed(bytes) => out.push_slice(bytes),
            Seq::Pc { prefix, suffix } => out.push_pc(prefix, mods, suffix),
        }
    }
}

/// The first row for `key` that accepts the state, in table order.
///
/// `keypad_app` is already reduced by mode 1035 (true only when the keypad is in
/// application mode and 1035 does not ignore it).
pub(crate) fn find(
    key: Key,
    mods: Mods,
    cursor_app: bool,
    keypad_app: bool,
    mok2: bool,
) -> Option<&'static FunctionKey> {
    let bits = u8::try_from(mods.bits() & 0x000F).unwrap_or(0);
    FUNCTION_KEYS
        .iter()
        .find(|row| row.key == key && row.accepts(bits, cursor_app, keypad_app, mok2))
}

const ROWS: usize = 184;

const BLANK: FunctionKey = FunctionKey {
    key: Key::Unidentified,
    mods: ModsMatch::Any,
    cursor: None,
    keypad: None,
    modify_other_keys: None,
    seq: Seq::Fixed(b""),
    decbkm: None,
};

/// The rows under construction; `const fn` builders chain, an overrun fails the build.
struct Table {
    rows: [FunctionKey; ROWS],
    len: usize,
}

impl Table {
    const fn new() -> Table {
        Table {
            rows: [BLANK; ROWS],
            len: 0,
        }
    }

    #[allow(
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "const-evaluated: running past ROWS fails the build, never a run"
    )]
    const fn push(mut self, row: FunctionKey) -> Table {
        self.rows[self.len] = row;
        self.len += 1;
        self
    }

    /// Fixed bytes for exactly these modifier bits, optionally tied to modifyOtherKeys state.
    const fn exact(self, key: Key, bits: u8, mok2: Option<bool>, seq: &'static [u8]) -> Table {
        self.push(FunctionKey {
            key,
            mods: ModsMatch::Exact(bits),
            modify_other_keys: mok2,
            seq: Seq::Fixed(seq),
            ..BLANK
        })
    }

    /// `prefix` + modifier parameter + `suffix` for every non-empty set (Ghostty's `pcStyle`).
    const fn pc(self, key: Key, prefix: &'static [u8], suffix: &'static [u8]) -> Table {
        self.push(FunctionKey {
            key,
            mods: ModsMatch::NonEmpty,
            seq: Seq::Pc { prefix, suffix },
            ..BLANK
        })
    }

    /// Fixed bytes for whatever the earlier rows of the key did not take.
    const fn plain(self, key: Key, seq: &'static [u8]) -> Table {
        self.push(FunctionKey {
            key,
            seq: Seq::Fixed(seq),
            ..BLANK
        })
    }

    /// Cursor-key rows (Ghostty's `cursorKey`): CSI form in normal mode, SS3 in application.
    const fn cursor(self, key: Key, normal: &'static [u8], application: &'static [u8]) -> Table {
        self.push(FunctionKey {
            key,
            cursor: Some(false),
            seq: Seq::Fixed(normal),
            ..BLANK
        })
        .push(FunctionKey {
            key,
            cursor: Some(true),
            seq: Seq::Fixed(application),
            ..BLANK
        })
    }

    /// A `CSI n ~` key: the modified form `pc_prefix`+param+`~`, then the plain form.
    const fn tilde(self, key: Key, pc_prefix: &'static [u8], plain: &'static [u8]) -> Table {
        self.pc(key, pc_prefix, b"~").plain(key, plain)
    }

    /// Keypad rows (Ghostty's `kpKeys`): application bytes with no modifier, the modified
    /// application form, then the numeric-mode bytes for everything else.
    const fn keypad(
        self,
        key: Key,
        application: &'static [u8],
        prefix: &'static [u8],
        suffix: &'static [u8],
        normal: &'static [u8],
    ) -> Table {
        self.push(FunctionKey {
            key,
            mods: ModsMatch::Empty,
            keypad: Some(true),
            seq: Seq::Fixed(application),
            ..BLANK
        })
        .push(FunctionKey {
            key,
            mods: ModsMatch::NonEmpty,
            keypad: Some(true),
            seq: Seq::Pc { prefix, suffix },
            ..BLANK
        })
        .push(FunctionKey {
            key,
            keypad: Some(false),
            seq: Seq::Fixed(normal),
            ..BLANK
        })
    }
}

const fn build() -> Table {
    Table::new()
        .pc(Key::ArrowUp, b"\x1b[1;", b"A")
        .cursor(Key::ArrowUp, b"\x1b[A", b"\x1bOA")
        .pc(Key::ArrowDown, b"\x1b[1;", b"B")
        .cursor(Key::ArrowDown, b"\x1b[B", b"\x1bOB")
        .pc(Key::ArrowRight, b"\x1b[1;", b"C")
        .cursor(Key::ArrowRight, b"\x1b[C", b"\x1bOC")
        .pc(Key::ArrowLeft, b"\x1b[1;", b"D")
        .cursor(Key::ArrowLeft, b"\x1b[D", b"\x1bOD")
        .pc(Key::Home, b"\x1b[1;", b"H")
        .cursor(Key::Home, b"\x1b[H", b"\x1bOH")
        .pc(Key::End, b"\x1b[1;", b"F")
        .cursor(Key::End, b"\x1b[F", b"\x1bOF")
        .tilde(Key::Insert, b"\x1b[2;", b"\x1b[2~")
        .tilde(Key::Delete, b"\x1b[3;", b"\x1b[3~")
        .tilde(Key::PageUp, b"\x1b[5;", b"\x1b[5~")
        .tilde(Key::PageDown, b"\x1b[6;", b"\x1b[6~")
        .tilde(Key::Help, b"\x1b[28;", b"\x1b[28~")
        .tilde(Key::ContextMenu, b"\x1b[29;", b"\x1b[29~")
        // Function keys: F1 to F4 are SS3 plain, F3 is the odd one out when modified.
        .pc(Key::F1, b"\x1b[1;", b"P")
        .plain(Key::F1, b"\x1bOP")
        .pc(Key::F2, b"\x1b[1;", b"Q")
        .plain(Key::F2, b"\x1bOQ")
        .tilde(Key::F3, b"\x1b[13;", b"\x1bOR")
        .pc(Key::F4, b"\x1b[1;", b"S")
        .plain(Key::F4, b"\x1bOS")
        .tilde(Key::F5, b"\x1b[15;", b"\x1b[15~")
        .tilde(Key::F6, b"\x1b[17;", b"\x1b[17~")
        .tilde(Key::F7, b"\x1b[18;", b"\x1b[18~")
        .tilde(Key::F8, b"\x1b[19;", b"\x1b[19~")
        .tilde(Key::F9, b"\x1b[20;", b"\x1b[20~")
        .tilde(Key::F10, b"\x1b[21;", b"\x1b[21~")
        .tilde(Key::F11, b"\x1b[23;", b"\x1b[23~")
        .tilde(Key::F12, b"\x1b[24;", b"\x1b[24~")
        .tilde(Key::F13, b"\x1b[25;", b"\x1b[25~")
        .tilde(Key::F14, b"\x1b[26;", b"\x1b[26~")
        .tilde(Key::F15, b"\x1b[28;", b"\x1b[28~")
        .tilde(Key::F16, b"\x1b[29;", b"\x1b[29~")
        .tilde(Key::F17, b"\x1b[31;", b"\x1b[31~")
        .tilde(Key::F18, b"\x1b[32;", b"\x1b[32~")
        .tilde(Key::F19, b"\x1b[33;", b"\x1b[33~")
        .tilde(Key::F20, b"\x1b[34;", b"\x1b[34~")
        .tilde(Key::F21, b"\x1b[42;", b"\x1b[42~")
        .tilde(Key::F22, b"\x1b[43;", b"\x1b[43~")
        .tilde(Key::F23, b"\x1b[44;", b"\x1b[44~")
        .tilde(Key::F24, b"\x1b[45;", b"\x1b[45~")
        .tilde(Key::F25, b"\x1b[46;", b"\x1b[46~")
        // Keypad keys.
        .keypad(Key::Numpad0, b"\x1bOp", b"\x1bO", b"p", b"0")
        .keypad(Key::Numpad1, b"\x1bOq", b"\x1bO", b"q", b"1")
        .keypad(Key::Numpad2, b"\x1bOr", b"\x1bO", b"r", b"2")
        .keypad(Key::Numpad3, b"\x1bOs", b"\x1bO", b"s", b"3")
        .keypad(Key::Numpad4, b"\x1bOt", b"\x1bO", b"t", b"4")
        .keypad(Key::Numpad5, b"\x1bOu", b"\x1bO", b"u", b"5")
        .keypad(Key::Numpad6, b"\x1bOv", b"\x1bO", b"v", b"6")
        .keypad(Key::Numpad7, b"\x1bOw", b"\x1bO", b"w", b"7")
        .keypad(Key::Numpad8, b"\x1bOx", b"\x1bO", b"x", b"8")
        .keypad(Key::Numpad9, b"\x1bOy", b"\x1bO", b"y", b"9")
        .keypad(Key::NumpadDecimal, b"\x1bOn", b"\x1bO", b"n", b".")
        .keypad(Key::NumpadDivide, b"\x1bOo", b"\x1bO", b"o", b"/")
        .keypad(Key::NumpadMultiply, b"\x1bOj", b"\x1bO", b"j", b"*")
        .keypad(Key::NumpadSubtract, b"\x1bOm", b"\x1bO", b"m", b"-")
        .keypad(Key::NumpadAdd, b"\x1bOk", b"\x1bO", b"k", b"+")
        .keypad(Key::NumpadEnter, b"\x1bOM", b"\x1bO", b"M", b"\r")
        .pc(Key::NumpadUp, b"\x1b[1;", b"A")
        .cursor(Key::NumpadUp, b"\x1b[A", b"\x1bOA")
        .pc(Key::NumpadDown, b"\x1b[1;", b"B")
        .cursor(Key::NumpadDown, b"\x1b[B", b"\x1bOB")
        .pc(Key::NumpadRight, b"\x1b[1;", b"C")
        .cursor(Key::NumpadRight, b"\x1b[C", b"\x1bOC")
        .pc(Key::NumpadLeft, b"\x1b[1;", b"D")
        .cursor(Key::NumpadLeft, b"\x1b[D", b"\x1bOD")
        .pc(Key::NumpadBegin, b"\x1b[1;", b"E")
        .cursor(Key::NumpadBegin, b"\x1b[E", b"\x1bOE")
        .pc(Key::NumpadHome, b"\x1b[1;", b"H")
        .cursor(Key::NumpadHome, b"\x1b[H", b"\x1bOH")
        .pc(Key::NumpadEnd, b"\x1b[1;", b"F")
        .cursor(Key::NumpadEnd, b"\x1b[F", b"\x1bOF")
        .tilde(Key::NumpadInsert, b"\x1b[2;", b"\x1b[2~")
        .tilde(Key::NumpadDelete, b"\x1b[3;", b"\x1b[3~")
        .tilde(Key::NumpadPageUp, b"\x1b[5;", b"\x1b[5~")
        .tilde(Key::NumpadPageDown, b"\x1b[6;", b"\x1b[6~")
        // Backspace: with modifyOtherKeys state 2 off, one row per combination; with it on,
        // `CSI 27 ; m ; 127 ~`. Ctrl alone and no modifier honour DECBKM.
        .exact(Key::Backspace, SHIFT, Some(false), b"\x7f")
        .exact(Key::Backspace, ALT, Some(false), b"\x1b\x7f")
        .exact(Key::Backspace, ALT | SHIFT, Some(false), b"\x1b\x7f")
        .exact(Key::Backspace, CTRL | SHIFT, Some(false), b"\x08")
        .exact(Key::Backspace, ALT | CTRL, Some(false), b"\x1b\x08")
        .exact(Key::Backspace, ALT | SHIFT | CTRL, Some(false), b"\x1b\x08")
        .exact(Key::Backspace, SUPER, Some(false), b"\x7f")
        .exact(Key::Backspace, SUPER | SHIFT, Some(false), b"\x7f")
        .exact(Key::Backspace, ALT | SUPER, Some(false), b"\x1b\x7f")
        .exact(
            Key::Backspace,
            ALT | SUPER | SHIFT,
            Some(false),
            b"\x1b\x7f",
        )
        .exact(Key::Backspace, SUPER | CTRL, Some(false), b"\x08")
        .exact(Key::Backspace, SUPER | CTRL | SHIFT, Some(false), b"\x08")
        .exact(Key::Backspace, ALT | SUPER | CTRL, Some(false), b"\x1b\x08")
        .exact(
            Key::Backspace,
            ALT | SUPER | CTRL | SHIFT,
            Some(false),
            b"\x1b\x08",
        )
        .push(FunctionKey {
            key: Key::Backspace,
            mods: ModsMatch::Exact(CTRL),
            seq: Seq::Fixed(b"\x08"),
            decbkm: Some(b"\x7f"),
            ..BLANK
        })
        .push(FunctionKey {
            key: Key::Backspace,
            mods: ModsMatch::NonEmpty,
            modify_other_keys: Some(true),
            seq: Seq::Pc {
                prefix: b"\x1b[27;",
                suffix: b";127~",
            },
            ..BLANK
        })
        .push(FunctionKey {
            key: Key::Backspace,
            seq: Seq::Fixed(b"\x7f"),
            decbkm: Some(b"\x08"),
            ..BLANK
        })
        // Tab, Enter, Escape: the odd modified forms first, then `CSI 27 ; m ; code ~`.
        .exact(Key::Tab, SHIFT, Some(false), b"\x1b[Z")
        .exact(Key::Tab, ALT, Some(false), b"\x1b\t")
        .pc(Key::Tab, b"\x1b[27;", b";9~")
        .plain(Key::Tab, b"\t")
        .exact(Key::Enter, ALT, Some(false), b"\x1b\r")
        .pc(Key::Enter, b"\x1b[27;", b";13~")
        .plain(Key::Enter, b"\r")
        .exact(Key::Escape, ALT, Some(false), b"\x1b\x1b")
        .pc(Key::Escape, b"\x1b[27;", b";27~")
        .plain(Key::Escape, b"\x1b")
}

const BUILT: Table = build();
const _: () = assert!(
    BUILT.len == ROWS,
    "ROWS must equal the number of rows `build` pushes"
);

static ROW_STORE: [FunctionKey; ROWS] = BUILT.rows;

/// Every row, grouped by key in Ghostty's order; first match wins within a key.
pub(crate) static FUNCTION_KEYS: &[FunctionKey] = &ROW_STORE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_184_rows() {
        assert_eq!(FUNCTION_KEYS.len(), 184);
    }

    #[test]
    fn a_key_with_rows_finds_one_in_every_state() {
        for key in Key::ALL {
            if !FUNCTION_KEYS.iter().any(|row| row.key == key) {
                continue;
            }
            for bits in 0..16u16 {
                for state in 0..8u8 {
                    let mods = Mods::from_bits_truncate(bits);
                    let found = find(key, mods, state & 1 != 0, state & 2 != 0, state & 4 != 0);
                    assert!(found.is_some(), "{key:?} mods {bits} state {state}");
                }
            }
        }
    }

    #[test]
    fn the_last_row_of_every_key_takes_whatever_is_left() {
        for key in Key::ALL {
            if let Some(last) = FUNCTION_KEYS.iter().rev().find(|row| row.key == key) {
                assert!(matches!(last.mods, ModsMatch::Any), "{key:?}");
            }
        }
    }

    #[test]
    fn keys_without_rows_find_nothing() {
        let none = Mods::from_bits_truncate(0);
        for key in [
            Key::Unidentified,
            Key::KeyA,
            Key::Space,
            Key::ShiftLeft,
            Key::Digit1,
            Key::Fn,
        ] {
            assert!(find(key, none, false, false, false).is_none(), "{key:?}");
        }
    }

    #[test]
    fn the_first_matching_row_wins_for_one_key() {
        let none = Mods::from_bits_truncate(0);
        let modified = find(Key::ArrowUp, Mods::CTRL, true, false, false).unwrap();
        assert!(matches!(modified.seq, Seq::Pc { .. }));
        let plain = find(Key::ArrowUp, none, true, false, false).unwrap();
        assert!(matches!(plain.seq, Seq::Fixed(b"\x1bOA")));
        let normal = find(Key::ArrowUp, none, false, false, false).unwrap();
        assert!(matches!(normal.seq, Seq::Fixed(b"\x1b[A")));
    }

    #[test]
    fn backspace_rows_follow_the_modify_other_keys_state() {
        let off = find(Key::Backspace, Mods::SHIFT, false, false, false).unwrap();
        assert!(matches!(off.seq, Seq::Fixed(b"\x7f")));
        let on = find(Key::Backspace, Mods::SHIFT, false, false, true).unwrap();
        assert!(matches!(on.seq, Seq::Pc { .. }));
        let ctrl = find(Key::Backspace, Mods::CTRL, false, false, true).unwrap();
        assert_eq!(ctrl.decbkm, Some(&b"\x7f"[..]));
    }
}
