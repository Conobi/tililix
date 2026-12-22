//! Alternate screen switching (modes 47, 1047, 1049) and DECCOLM: which state each mode saves, clears and copies.

use super::cursor;
use super::erase;
use super::modes::{FollowUp, Mode, ModeHost};
use super::reports::{self, HostFacts, ReplyOut};
use super::scroll::{Ctx, GraphicsHook};
use super::state::Term;
use crate::effects::{Effects, Reply};
use crate::parser::{EraseDisplay, EraseOp};
use crate::storage::{Region, ScreenKey, ScreenSet, Semantic, StylePen};

/// The three ways a program asks for the alternate screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alt {
    /// Mode 47: switch only.
    Plain,
    /// Mode 1047: clear the alternate screen when leaving it.
    Clear,
    /// Mode 1049: save the cursor, clear on entry, restore on leaving.
    SaveClear,
}

impl Alt {
    /// The way mode `mode` asks for the alternate screen; `None` for any other mode.
    pub(crate) fn of_mode(mode: Mode) -> Option<Alt> {
        match mode {
            Mode::AltScreenLegacy => Some(Alt::Plain),
            Mode::AltScreen => Some(Alt::Clear),
            Mode::AltScreenSaveCursor => Some(Alt::SaveClear),
            _ => None,
        }
    }
}

/// ED 2 on the active screen: the ordinary erase, so protection, pen background and graphics follow.
fn clear_active(term: &mut Term, screens: &mut ScreenSet, hook: &mut dyn GraphicsHook) {
    let (screen, tables) = screens.split_active();
    let mut cx = Ctx {
        term,
        screen,
        tables,
        hook,
    };
    erase::erase(
        &mut cx,
        EraseOp::Display {
            mode: EraseDisplay::All,
            selective: false,
        },
    );
}

/// Copies position, pending wrap, style (not the link), protection and semantic content.
fn copy_cursor(term: &mut Term, from: ScreenKey, to: ScreenKey) {
    let src = term.state(from);
    let (row, col, pending_wrap) = (src.cursor.row, src.cursor.col, src.cursor.pending_wrap);
    let style = src.pen.style.style();
    let (protected, semantic, clear_eol) = (
        src.pen.protected,
        src.pen.semantic,
        src.pen.semantic_clear_eol,
    );
    let dst = term.state_mut(to);
    dst.cursor.row = row;
    dst.cursor.col = col;
    dst.cursor.pending_wrap = pending_wrap;
    dst.pen.style = StylePen::new(style);
    dst.pen.protected = protected;
    dst.pen.semantic = semantic;
    dst.pen.semantic_clear_eol = clear_eol;
    dst.prompt_seen |= matches!(semantic, Semantic::Prompt | Semantic::Input);
}

/// Makes `to` the active screen; `false` (and nothing else) when it already is.
fn switch(
    term: &mut Term,
    screens: &mut ScreenSet,
    hook: &mut dyn GraphicsHook,
    to: ScreenKey,
) -> bool {
    let from = term.active;
    if from == to {
        return false;
    }
    term.state_mut(from).pen.style.clear_link();
    let charsets = term.state(from).charsets;
    term.state_mut(to).charsets = charsets;
    term.active = to;
    screens.switch_to(to);
    hook.screen_left(from);
    if from == ScreenKey::Alternate {
        hook.alternate_released(screens.get_mut(ScreenKey::Alternate));
    }
    true
}

/// Applies `CSI ? 47 | 1047 | 1049 h|l` in the order the reference terminal uses.
pub(crate) fn switch_mode(
    term: &mut Term,
    screens: &mut ScreenSet,
    hook: &mut dyn GraphicsHook,
    mode: Alt,
    on: bool,
) {
    let from = term.active;
    match (mode, on) {
        (Alt::SaveClear, true) => {
            cursor::save(term);
            if switch(term, screens, hook, ScreenKey::Alternate) {
                clear_active(term, screens, hook);
                copy_cursor(term, from, ScreenKey::Alternate);
            } else {
                clear_active(term, screens, hook);
            }
        }
        (Alt::SaveClear, false) => {
            switch(term, screens, hook, ScreenKey::Primary);
            cursor::restore(term);
        }
        (Alt::Plain | Alt::Clear, true) => {
            if switch(term, screens, hook, ScreenKey::Alternate) {
                copy_cursor(term, from, ScreenKey::Alternate);
            }
        }
        (Alt::Plain | Alt::Clear, false) => {
            if mode == Alt::Clear && from == ScreenKey::Alternate {
                clear_active(term, screens, hook);
            }
            if switch(term, screens, hook, ScreenKey::Primary) {
                copy_cursor(term, from, ScreenKey::Primary);
            }
        }
    }
}

pub(crate) fn deccolm(
    term: &mut Term,
    screens: &mut ScreenSet,
    hook: &mut dyn GraphicsHook,
    fx: &mut Effects,
    wide: bool,
) {
    if !term.modes.get(Mode::EnableMode3) {
        term.modes.set(Mode::Column132, false);
        return;
    }
    term.region = Region::full(term.size);
    clear_active(term, screens, hook);
    cursor::set_pos_1based(term, 1, 1);
    fx.set_column_resize(term.size.rows, if wide { 132 } else { 80 });
}

/// The `ModeHost` of the behaviour layer: turns each follow-up of a mode change into its action.
pub(crate) struct ModeFollower<'a> {
    pub(crate) screens: &'a mut ScreenSet,
    pub(crate) hook: &'a mut dyn GraphicsHook,
    pub(crate) facts: &'a HostFacts,
    pub(crate) out: &'a mut dyn ReplyOut,
    pub(crate) fx: &'a mut Effects,
}

impl ModeHost for ModeFollower<'_> {
    fn follow_up(&mut self, term: &mut Term, up: FollowUp) {
        match up {
            FollowUp::Column132(wide) => deccolm(term, self.screens, self.hook, self.fx, wide),
            FollowUp::AltScreen { mode, on } => {
                if let Some(alt) = Alt::of_mode(mode) {
                    switch_mode(term, self.screens, self.hook, alt, on);
                }
            }
            FollowUp::SyncChanged(_) => self.fx.mark_sync_changed(),
            FollowUp::SizeReports(true) => reports::size_report_2048(term, self.facts, self.out),
            FollowUp::Notifications {
                mode: Mode::ReportVisibility,
                on: true,
            } => self.out.reply(Reply::Visibility(self.facts.visible)),
            FollowUp::FocusEnabled => self.out.reply(Reply::Focus {
                gained: self.facts.focused,
            }),
            FollowUp::SizeReports(false) | FollowUp::Notifications { .. } => {}
        }
    }
}
