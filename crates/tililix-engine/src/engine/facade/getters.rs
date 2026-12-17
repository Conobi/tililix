//! Read-side getters and libghostty's single-value mouse rule.

use super::Engine;
use crate::engine::cursor;
use crate::engine::modes::{Mode, Modes};
use crate::engine::state::{Colours, CursorView};
use crate::input::{AltScrollModes, KeyModes, KittyFlags, MouseFormat, MouseModes, MouseTracking};
use crate::parser::{ModeOp, ModeVerb};
use crate::storage::{ScreenKey, ScreenSet};

/// The mouse tracking and format in force: libghostty keeps one of each, so the last mode enabled wins and
/// disabling any mode of a family clears it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MouseValue {
    pub(crate) tracking: MouseTracking,
    pub(crate) format: MouseFormat,
}

/// The tracking a DEC mode number selects.
fn tracking_of(mode: Mode) -> Option<MouseTracking> {
    match mode {
        Mode::MouseX10 => Some(MouseTracking::X10),
        Mode::MouseNormal => Some(MouseTracking::Normal),
        Mode::MouseButton => Some(MouseTracking::Button),
        Mode::MouseAny => Some(MouseTracking::Any),
        _ => None,
    }
}

/// The format a DEC mode number selects.
fn format_of(mode: Mode) -> Option<MouseFormat> {
    match mode {
        Mode::MouseUtf8 => Some(MouseFormat::Utf8),
        Mode::MouseSgr => Some(MouseFormat::Sgr),
        Mode::MouseUrxvt => Some(MouseFormat::Urxvt),
        Mode::MouseSgrPixels => Some(MouseFormat::SgrPixels),
        _ => None,
    }
}

impl MouseValue {
    /// Applies the mouse rule of every mode in `op`, in list order. `saved` answers XTRESTORE.
    pub(crate) fn observe(&mut self, op: &ModeOp<'_>, saved: &Modes) {
        if op.ansi {
            return;
        }
        for &n in op.modes {
            let Some(mode) = Mode::from_number(false, n) else {
                continue;
            };
            let on = match op.op {
                ModeVerb::Set => true,
                ModeVerb::Reset => false,
                ModeVerb::Save => continue,
                ModeVerb::Restore => match saved.restore(mode) {
                    Some(on) => on,
                    None => continue,
                },
            };
            if let Some(t) = tracking_of(mode) {
                self.tracking = if on { t } else { MouseTracking::None };
            } else if let Some(f) = format_of(mode) {
                self.format = if on { f } else { MouseFormat::X10 };
            }
        }
    }

    /// RIS only: DECSTR keeps the mouse modes, as libghostty does.
    pub(crate) fn clear(&mut self) {
        *self = MouseValue::default();
    }
}

impl Engine {
    /// The screen the cursor is on.
    pub fn active_screen(&self) -> ScreenKey {
        self.m.term.active
    }

    /// The cursor as the renderer draws it.
    pub fn cursor(&self) -> CursorView {
        cursor::view(&self.m.term)
    }

    /// The colours in force.
    pub fn colours(&self) -> &Colours {
        &self.m.term.colours
    }

    /// The title, stored as received (valid UTF-8, at most 1,024 bytes): consumers clean it for display.
    pub fn title(&self) -> &str {
        &self.m.term.title
    }

    /// The raw working-directory report, `None` while none was set.
    pub fn pwd(&self) -> Option<&[u8]> {
        let pwd = &self.m.term.pwd;
        (!pwd.is_empty()).then_some(pwd.as_slice())
    }

    /// One mode's current value.
    pub fn mode(&self, mode: Mode) -> bool {
        self.m.term.modes.get(mode)
    }

    /// What the key encoder reads of the terminal.
    pub fn key_modes(&self) -> KeyModes {
        let t = &self.m.term;
        KeyModes {
            cursor_keys_application: t.modes.get(Mode::CursorKeys),
            keypad_application: t.modes.get(Mode::KeypadKeys),
            backarrow_sends_bs: t.modes.get(Mode::BackarrowKey),
            ignore_keypad_with_numlock: t.modes.get(Mode::IgnoreKeypadWithNumlock),
            alt_sends_escape_prefix: t.modes.get(Mode::AltEscPrefix),
            modify_other_keys_2: t.modify_other_keys_2,
            kitty: t.screen_state().kitty.current(),
        }
    }

    /// The mouse tracking and format: libghostty's single-value rule (last enabled wins).
    pub fn mouse_modes(&self) -> MouseModes {
        MouseModes {
            tracking: self.m.mouse.tracking,
            format: self.m.mouse.format,
        }
    }

    /// What the alternate-scroll encoder reads.
    pub fn alt_scroll_modes(&self) -> AltScrollModes {
        let t = &self.m.term;
        AltScrollModes {
            alternate_screen: t.active == ScreenKey::Alternate,
            mouse_tracking: self.m.mouse.tracking != MouseTracking::None,
            alternate_scroll: t.modes.get(Mode::AltScroll),
            cursor_keys_application: t.modes.get(Mode::CursorKeys),
        }
    }

    /// Whether bracketed paste (mode 2004) is on.
    pub fn is_bracketed_paste(&self) -> bool {
        self.m.term.modes.get(Mode::BracketedPaste)
    }

    /// The active Kitty keyboard flags.
    pub fn kitty_flags(&self) -> KittyFlags {
        self.m.term.screen_state().kitty.current()
    }

    /// Both screens and their tables.
    pub fn screens(&self) -> &ScreenSet {
        &self.m.screens
    }

    /// Both screens, mutably: for the host's own reads and settings under its lock.
    pub fn screens_mut(&mut self) -> &mut ScreenSet {
        &mut self.m.screens
    }
}
