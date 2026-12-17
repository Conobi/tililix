//! RIS, DECSTR and DECALN. Each reset lists every `Term` and `ScreenState` field by exhaustive
//! destructuring, so a new field cannot be added without choosing its reset behaviour.

use super::charset::CharsetState;
use super::modes::Mode;
use super::state::{Colours, ProtectedMode, ScreenState, Term, TermConfig};
use crate::parser::StatusDisplay;
use crate::storage::{Attrs, CellAttrs, Fill, Region, ScreenKey, ScreenSet, Style};

/// What the facade must still do after the state half of RIS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RisReport {
    /// Synchronized output was on: end the frame hold.
    pub(crate) sync_changed: bool,
    /// A title was set: the host must be told it is empty.
    pub(crate) title_cleared: bool,
    /// A working directory was set: the host must be told it is empty.
    pub(crate) pwd_cleared: bool,
    /// A progress bar was shown: the host must be told to remove it.
    pub(crate) progress_removed: bool,
}

/// RIS, state half: the primary screen, every mode at its default, default margins and tab stops,
/// no title, pwd or saved cursor, the host's cursor style, and the palette reset (its generation moves
/// only if something was set). The size stays. The facade also resets storage, cancels requests and
/// graphics, and sends `set_title("")`.
pub(crate) fn ris(term: &mut Term, cfg: &TermConfig) -> RisReport {
    let report = RisReport {
        sync_changed: term.modes.get(Mode::SyncOutput),
        title_cleared: !term.title.is_empty(),
        pwd_cleared: !term.pwd.is_empty(),
        progress_removed: term.progress_shown,
    };
    let mut colours = core::mem::replace(&mut term.colours, Colours::new(cfg.colours));
    colours.reset_to(cfg.colours);
    let size = term.size;
    *term = Term::new(&TermConfig { size, ..*cfg });
    term.colours = colours;
    report
}

/// DECSTR: the soft reset list. The cursor does not move; on both screens a pending wrap survives only on the limit.
pub(crate) fn decstr(term: &mut Term) {
    let key = term.active;
    let size = term.size;
    let Term {
        size: _,
        active: _,
        primary: _,
        alternate: _,
        modes,
        region,
        tabs: _, // DECSTR leaves tab stops alone.
        cursor_style,
        colours,
        title: _,
        title_stack: _,
        pwd: _,
        status_display,
        shell_redraws_prompt: _, // DECSTR keeps the OSC 133 redraw option.
        modify_other_keys_2,
        previous_char: _,
        progress_shown: _, // DECSTR leaves a progress bar shown.
        scratch: _,
    } = term;
    let defaults = modes.defaults().set();
    for m in [
        Mode::CursorVisible,
        Mode::Insert,
        Mode::Origin,
        Mode::Wraparound,
        Mode::ReverseWrap,
        Mode::ReverseWrapExtended,
        Mode::DisableKeyboard,
        Mode::CursorKeys,
        Mode::KeypadKeys,
        Mode::LeftRightMargins,
    ] {
        modes.set(m, defaults.get(m));
    }
    *region = Region::full(size);
    *status_display = StatusDisplay::Main;
    *modify_other_keys_2 = false;
    cursor_style.shape = cursor_style.default.shape;
    cursor_style.is_default = true;
    modes.set(
        Mode::CursorBlinking,
        cursor_style.default.blink.unwrap_or(true),
    );
    colours.reset_palette();
    let st = match key {
        ScreenKey::Primary => &mut term.primary,
        ScreenKey::Alternate => &mut term.alternate,
    };
    reset_screen_state(st);
    super::cursor::revalidate_pending_wrap(term);
}

fn reset_screen_state(st: &mut ScreenState) {
    let ScreenState {
        cursor: _, // DECSTR keeps the cursor; `revalidate_pending_wrap` checks its wrap flag.
        pen,
        saved,
        charsets,
        kitty: _, // Kitty keyboard flags have their own reset (CSI = u).
        protected_mode,
        prompt_seen: _, // Prompt marks are screen history, not terminal modes.
    } = st;
    pen.style.set(|s| *s = Style::default());
    pen.protected = false;
    *protected_mode = ProtectedMode::Off;
    *saved = None;
    *charsets = CharsetState::default();
}

const E_ROW: [u8; 256] = [b'E'; 256];

/// DECALN: margins full, origin off, pen attributes cleared (colours kept), the screen erased
/// whatever its protection, every cell an unprotected `E` in the pen style, cursor home.
pub(crate) fn decaln(term: &mut Term, screens: &mut ScreenSet) {
    let size = term.size;
    term.region = Region::full(size);
    term.modes.set(Mode::Origin, false);
    term.screen_state_mut()
        .pen
        .style
        .set(|s| s.attrs = Attrs::default());
    let style = term.screen_state_mut().pen.style.id(screens.tables_mut());
    let grid = screens.get_mut(term.active).grid_mut(); // the active screen: DECALN fills what the cursor is on
    grid.erase_rows(0..size.rows, Fill::BLANK);
    for row in 0..size.rows {
        for col in (0..size.cols).step_by(E_ROW.len()) {
            let n = usize::from(size.cols.saturating_sub(col)).min(E_ROW.len());
            if let Some(chunk) = E_ROW.get(..n) {
                grid.put_ascii(row, col, chunk, style, CellAttrs::default());
            }
        }
    }
    super::cursor::set(term, 0, 0);
}
