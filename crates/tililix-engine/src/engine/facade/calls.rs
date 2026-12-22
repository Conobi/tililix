//! Host calls: resize, reset, live host values, focus, visibility and colour scheme.

use super::host::{HostError, HostLive};
use super::machine::da1_for;
use super::Engine;
use crate::effects::{Effects, HostText, Reply, Scheme};
use crate::engine::modes::Mode;
use crate::engine::reports;
use crate::engine::resize::{self, ResizePolicy};
use crate::engine::state::CursorDefault;
use crate::storage::{ResizeError, ResizeReport, Size};

impl Engine {
    /// Resizes both screens. A refused size changes nothing, not even a suspended request; otherwise the
    /// suspended request is cancelled and a synchronized-output hold ends before the grid changes.
    ///
    /// # Errors
    ///
    /// [`ResizeError::TooLarge`] when the grid would exceed the cell cap.
    pub fn resize(&mut self, size: Size, fx: &mut Effects) -> Result<ResizeReport, ResizeError> {
        let size = resize::validate(size)?;
        self.m.on_resize(fx);
        let policy = ResizePolicy {
            pull_history: self.m.resize.pull_history,
        };
        let m = &mut self.m;
        resize::resize(
            &mut m.term,
            &mut m.screens,
            size,
            policy,
            &m.facts,
            &mut m.queue,
        )
    }

    /// RIS from the host: cancels requests, resets the terminal, both screens, graphics and the view, and
    /// drops a half-received sequence or string.
    pub fn reset(&mut self, fx: &mut Effects) {
        self.parser.reset_stream();
        self.m.ris(fx);
    }

    /// The host's 1 s call after a synchronized-output hold: resets mode 2026.
    pub fn sync_timeout(&mut self, fx: &mut Effects) {
        self.m.sync_timeout(fx);
    }

    /// Replaces the live host values; never replies, and leaves the engine unchanged on `Err`.
    /// Colours a program set survive; the rest follow the new defaults.
    ///
    /// # Errors
    ///
    /// [`HostError::Absurd`] for a cell side over the cap.
    pub fn update_host(&mut self, live: HostLive) -> Result<(), HostError> {
        let live = live.validated()?;
        let m = &mut self.m;
        m.facts.cell_px = live.cell_px;
        m.graphics.cell_px = live.cell_px;
        m.graphics.mediums = live.file_mediums;
        m.policy = live.clipboard;
        m.facts.da1 = da1_for(m.host_da1, live.clipboard);
        m.cfg.colours = live.colours;
        m.term.colours.set_defaults(live.colours);
        m.live = live;
        Ok(())
    }

    /// Renames the terminfo entry XTGETTCAP reports from now on; never replies.
    pub fn set_terminfo_name(&mut self, name: HostText) {
        self.m.facts.set_terminfo(&name);
    }

    /// Replaces the cursor DECSCUSR 0 and RIS return to, effective now unless a program chose its own
    /// style with DECSCUSR (that style stays until the program resets it). Never replies.
    pub fn set_default_cursor(&mut self, default: CursorDefault) {
        self.m.cfg.cursor = default;
        self.m.term.set_default_cursor(default);
    }

    /// The pane gained or lost focus; replies `CSI I`/`CSI O` only on a change while mode 1004 is set.
    pub fn set_focused(&mut self, focused: bool) {
        let changed = self.m.facts.focused != focused;
        self.m.facts.focused = focused;
        if changed && self.m.term.modes.get(Mode::FocusEvents) {
            self.m.reply(Reply::Focus { gained: focused });
        }
    }

    /// The pane's visibility changed; mode 2033 reports a change.
    pub fn set_visible(&mut self, visible: bool) {
        let m = &mut self.m;
        reports::visibility_changed(&m.term, &mut m.facts, visible, &mut m.queue);
    }

    /// The host's colour scheme changed; mode 2031 reports a change.
    pub fn color_scheme_changed(&mut self, scheme: Scheme) {
        let m = &mut self.m;
        reports::scheme_changed(&m.term, &mut m.facts, scheme, &mut m.queue);
    }
}
