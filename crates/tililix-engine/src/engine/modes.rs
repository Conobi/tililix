//! Terminal modes: one table generates the enum, the numbers, the defaults and the bit set.

use super::cursor;
use super::region;
use super::state::Term;
use crate::parser::{ModeOp, ModeState, ModeVerb};

/// Rows: `Name = (ansi, number, default, configurable)`, in libghostty's `entries` order.
macro_rules! mode_table {
    ($($name:ident = ($ansi:literal, $num:literal, $default:literal, $cfg:literal)),+ $(,)?) => {
        /// A mode with a number the engine knows; unknown numbers never become a `Mode`.
        ///
        /// The variants are named after the mode (`Wraparound`, `GraphemeCluster`); the numbers and
        /// defaults are the table above.
        #[allow(missing_docs)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Mode { $($name),+ }

        #[allow(dead_code)] // table helpers read by tests only
        impl Mode {
            /// Every mode, in table order.
            pub(crate) const ALL: &'static [Mode] = &[$(Mode::$name),+];
            /// Number of modes; at most 64 so a `ModeSet` fits a `u64`.
            pub(crate) const COUNT: usize = Mode::ALL.len();

            /// ANSI (`CSI h`) rather than DEC private (`CSI ? h`).
            pub(crate) const fn ansi(self) -> bool {
                match self { $(Mode::$name => $ansi),+ }
            }
            /// The number a program writes.
            pub(crate) const fn number(self) -> u16 {
                match self { $(Mode::$name => $num),+ }
            }
            /// The value after a reset.
            pub(crate) const fn default_on(self) -> bool {
                match self { $(Mode::$name => $default),+ }
            }
            /// Whether the host may change the default.
            pub(crate) const fn configurable(self) -> bool {
                match self { $(Mode::$name => $cfg),+ }
            }
            /// The mode for a wire number, `None` for numbers the table does not know.
            pub(crate) const fn from_number(ansi: bool, n: u16) -> Option<Mode> {
                match (ansi, n) { $(($ansi, $num) => Some(Mode::$name),)+ _ => None }
            }
        }

        impl ModeSet {
            /// The table defaults.
            pub(crate) const DEFAULT: ModeSet =
                ModeSet(0 $(| (($default as u64).wrapping_shl(Mode::$name as u32)))+);
        }
    };
}

mode_table! {
    DisableKeyboard = (true, 2, false, true),
    Insert = (true, 4, false, true),
    SendReceive = (true, 12, true, true),
    Linefeed = (true, 20, false, true),
    CursorKeys = (false, 1, false, true),
    Column132 = (false, 3, false, false),
    SlowScroll = (false, 4, false, true),
    ReverseColors = (false, 5, false, true),
    Origin = (false, 6, false, false),
    Wraparound = (false, 7, true, true),
    Autorepeat = (false, 8, false, true),
    MouseX10 = (false, 9, false, false),
    CursorBlinking = (false, 12, false, false),
    CursorVisible = (false, 25, true, true),
    EnableMode3 = (false, 40, false, true),
    ReverseWrap = (false, 45, false, true),
    AltScreenLegacy = (false, 47, false, false),
    KeypadKeys = (false, 66, false, true),
    BackarrowKey = (false, 67, false, true),
    LeftRightMargins = (false, 69, false, false),
    MouseNormal = (false, 1000, false, false),
    MouseButton = (false, 1002, false, false),
    MouseAny = (false, 1003, false, false),
    FocusEvents = (false, 1004, false, true),
    MouseUtf8 = (false, 1005, false, false),
    MouseSgr = (false, 1006, false, false),
    AltScroll = (false, 1007, true, true),
    MouseUrxvt = (false, 1015, false, false),
    MouseSgrPixels = (false, 1016, false, false),
    IgnoreKeypadWithNumlock = (false, 1035, true, true),
    AltEscPrefix = (false, 1036, true, true),
    AltSendsEscape = (false, 1039, false, true),
    ReverseWrapExtended = (false, 1045, false, true),
    AltScreen = (false, 1047, false, false),
    SaveCursor = (false, 1048, false, false),
    AltScreenSaveCursor = (false, 1049, false, false),
    BracketedPaste = (false, 2004, false, true),
    SyncOutput = (false, 2026, false, false),
    GraphemeCluster = (false, 2027, false, true),
    ReportColourScheme = (false, 2031, false, true),
    ReportVisibility = (false, 2033, false, false),
    SizeReports = (false, 2048, false, true),
    KittyPasteEvents = (false, 5522, false, true),
}

/// A set of modes, one bit per `Mode` in table order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModeSet(u64);

#[allow(dead_code)] // `bits` is read by tests only
impl ModeSet {
    /// No mode set.
    pub(crate) const EMPTY: ModeSet = ModeSet(0);

    const fn bit(mode: Mode) -> u64 {
        1u64.wrapping_shl(mode as u32)
    }

    /// Whether `mode` is in the set.
    #[must_use]
    pub(crate) const fn get(self, mode: Mode) -> bool {
        self.0 & Self::bit(mode) != 0
    }

    /// The set with `mode` forced to `on`.
    #[must_use]
    pub(crate) const fn with(self, mode: Mode, on: bool) -> ModeSet {
        if on {
            ModeSet(self.0 | Self::bit(mode))
        } else {
            ModeSet(self.0 & !Self::bit(mode))
        }
    }

    /// The raw bits.
    #[must_use]
    pub(crate) const fn bits(self) -> u64 {
        self.0
    }
}

/// Why a default could not be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeError {
    /// The mode's default is fixed by the engine.
    NotConfigurable(Mode),
}

/// The values a reset restores; the table's unless the host changed a configurable one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeDefaults(ModeSet);

impl Default for ModeDefaults {
    fn default() -> Self {
        Self::new()
    }
}

impl ModeDefaults {
    /// The table defaults.
    #[must_use]
    pub const fn new() -> Self {
        ModeDefaults(ModeSet::DEFAULT)
    }

    /// The defaults with `mode` changed; refuses modes the engine owns.
    pub fn with(self, mode: Mode, on: bool) -> Result<Self, ModeError> {
        if !mode.configurable() {
            return Err(ModeError::NotConfigurable(mode));
        }
        Ok(ModeDefaults(self.0.with(mode, on)))
    }

    /// The default set.
    #[must_use]
    pub(crate) const fn set(self) -> ModeSet {
        self.0
    }
}

/// Current, saved (XTSAVE) and default modes of one terminal.
///
/// Invariant: a bit in `saved` counts only when the same bit is in `saved_valid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Modes {
    now: ModeSet,
    saved: ModeSet,
    saved_valid: ModeSet,
    defaults: ModeDefaults,
}

#[allow(dead_code)] // read by tests only
impl Modes {
    /// All modes at the defaults, nothing saved.
    #[must_use]
    pub(crate) const fn new(defaults: ModeDefaults) -> Self {
        Modes {
            now: defaults.set(),
            saved: ModeSet::EMPTY,
            saved_valid: ModeSet::EMPTY,
            defaults,
        }
    }

    /// Current value.
    #[must_use]
    pub(crate) const fn get(&self, mode: Mode) -> bool {
        self.now.get(mode)
    }

    /// Stores a value; true when it changed.
    pub(crate) fn set(&mut self, mode: Mode, on: bool) -> bool {
        let changed = self.now.get(mode) != on;
        self.now = self.now.with(mode, on);
        changed
    }

    /// XTSAVE.
    pub(crate) fn save(&mut self, mode: Mode) {
        self.saved = self.saved.with(mode, self.now.get(mode));
        self.saved_valid = self.saved_valid.with(mode, true);
    }

    /// XTRESTORE: the saved value, `None` when nothing was saved. The caller applies it through `set_mode`.
    #[must_use]
    pub(crate) fn restore(&self, mode: Mode) -> Option<bool> {
        self.saved_valid.get(mode).then(|| self.saved.get(mode))
    }

    /// Every mode back to its default; saved values are forgotten.
    pub(crate) fn reset_to_defaults(&mut self) {
        self.now = self.defaults.set();
        self.saved = ModeSet::EMPTY;
        self.saved_valid = ModeSet::EMPTY;
    }

    /// The configured defaults.
    #[must_use]
    pub(crate) const fn defaults(&self) -> ModeDefaults {
        self.defaults
    }

    /// The raw current set (for dumps and key encoders).
    #[must_use]
    pub(crate) const fn current(&self) -> ModeSet {
        self.now
    }
}

/// What a mode change leaves for the layer that owns screens, sizes and replies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowUp {
    /// DECCOLM (mode 3) was set or reset.
    Column132(bool),
    /// Mode 47, 1047 or 1049 was set or reset.
    AltScreen { mode: Mode, on: bool },
    /// Synchronized output really changed value.
    SyncChanged(bool),
    /// Mode 2048 was set or reset (the host answers with a report when set).
    SizeReports(bool),
    /// Mode 2033 or 2031 was set or reset.
    Notifications { mode: Mode, on: bool },
    /// Focus events (1004) went from off to on: the host answers with the current focus.
    FocusEnabled,
}

/// Receives the follow-ups of `apply_op`; the facade and the host bridge implement it.
pub(crate) trait ModeHost {
    /// Called after the mode bit is stored and the in-term side effects ran.
    fn follow_up(&mut self, term: &mut Term, up: FollowUp);
}

/// A host that ignores every follow-up (tests, and any caller that handles none).
#[allow(dead_code)] // the host stand-in of the mode tests
pub(crate) struct NoHost;

impl ModeHost for NoHost {
    fn follow_up(&mut self, _term: &mut Term, _up: FollowUp) {}
}

/// Stores one mode and runs its side effect. The side effect runs on every set, as in libghostty,
/// except synchronized output (reported only on a real change) and mode 12 while the host fixed the blink.
pub(crate) fn set_mode(term: &mut Term, host: &mut dyn ModeHost, mode: Mode, on: bool) {
    if mode == Mode::CursorBlinking && term.cursor_style.default.blink.is_some() {
        return;
    }
    let changed = term.modes.set(mode, on);
    match mode {
        Mode::Origin => cursor::set_pos_1based(term, 1, 1),
        Mode::LeftRightMargins if !on => region::on_mode69_reset(term),
        Mode::SaveCursor if on => cursor::save(term),
        Mode::SaveCursor => cursor::restore(term),
        Mode::SyncOutput if changed => host.follow_up(term, FollowUp::SyncChanged(on)),
        Mode::Column132 => host.follow_up(term, FollowUp::Column132(on)),
        Mode::AltScreenLegacy | Mode::AltScreen | Mode::AltScreenSaveCursor => {
            host.follow_up(term, FollowUp::AltScreen { mode, on });
        }
        Mode::SizeReports => host.follow_up(term, FollowUp::SizeReports(on)),
        Mode::FocusEvents if changed && on => host.follow_up(term, FollowUp::FocusEnabled),
        Mode::ReportVisibility | Mode::ReportColourScheme => {
            host.follow_up(term, FollowUp::Notifications { mode, on });
        }
        _ => {}
    }
}

/// Applies a mode list in order; numbers the table does not know are skipped.
pub(crate) fn apply_op(term: &mut Term, op: ModeOp<'_>, host: &mut dyn ModeHost) {
    for &n in op.modes {
        let Some(mode) = Mode::from_number(op.ansi, n) else {
            continue;
        };
        match op.op {
            ModeVerb::Set => set_mode(term, host, mode, true),
            ModeVerb::Reset => set_mode(term, host, mode, false),
            ModeVerb::Save => term.modes.save(mode),
            ModeVerb::Restore => {
                if let Some(on) = term.modes.restore(mode) {
                    set_mode(term, host, mode, on);
                }
            }
        }
    }
}

/// DECRQM answer for one number: mode 3 follows the width, the rest the stored bit.
#[must_use]
pub(crate) fn decrqm(term: &Term, ansi: bool, n: u16) -> ModeState {
    // Erase colour (DEC 117) is fixed reset here, and so are the ANSI modes xterm lists as
    // unimplemented (GATM, SRTM, VEM, HEM, PUM, FEAM, FETM, MATM, TTM, SATM, TSM, EBM): a program
    // hears "unsupported", not "unknown".
    if ((!ansi && n == 117) || (ansi && matches!(n, 1 | 5 | 7 | 10 | 11 | 13..=19)))
        && Mode::from_number(ansi, n).is_none()
    {
        return ModeState::PermReset;
    }
    let Some(mode) = Mode::from_number(ansi, n) else {
        return ModeState::NotRecognised;
    };
    let on = if mode == Mode::Column132 {
        term.size.cols == 132
    } else {
        term.modes.get(mode)
    };
    if on {
        ModeState::Set
    } else {
        ModeState::Reset
    }
}
