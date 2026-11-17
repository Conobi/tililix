//! Lazy reflow: a column resize reflows only the newest history, and bounded
//! steps reflow the rest later, newest first.
//!
//! Until a step reaches them, older rows keep the width they had (the snapshot
//! shows them clipped or padded). Row coordinates stay physical rows, so
//! the scrollbar total moves as steps run.

use crate::ffi;
use crate::terminal::Terminal;
use crate::VtError;

/// What one [`Terminal::reflow_step`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReflowStep {
    /// Stale history remains: step again while the terminal stays idle.
    pub pending: bool,
    /// Stale rows the step consumed.
    pub rows_reflowed: u64,
    /// Change in the total row count; reflowing narrower produces more rows.
    pub rows_delta: i64,
    /// The step replaced rows the viewport shows, or showed before it: redraw.
    pub viewport_changed: bool,
}

/// The primary screen's lazy reflow state, read in O(1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReflowState {
    /// Rows at the top of the history still at their old width; zero when nothing is stale.
    pub stale_rows: u64,
    /// Changes when a resize laid the rows out again. Equal readings mean the rows
    /// below the stale ones kept their content and order.
    pub resize_generation: u64,
    /// Changes with every resize and every step that reflowed rows. Different while
    /// `resize_generation` is equal means only rows above the stale boundary changed.
    pub layout_generation: u64,
    /// The viewport shows at least one stale row.
    pub viewport_stale: bool,
}

impl Terminal {
    /// Turns lazy reflow on or off. On by default; off makes the next resize reflow
    /// everything (also any stale history), as an eager terminal does.
    pub fn set_lazy_reflow(&mut self, lazy: bool) {
        let rc = ffi::terminal_opt_lazy_reflow(self.raw_handle_mut(), Some(&lazy));
        if rc != ffi::GHOSTTY_SUCCESS {
            log::warn!("libghostty-vt refused the lazy reflow option: code {rc}");
        }
    }

    /// The stale-history counters. All zero if the library refuses.
    pub fn reflow_state(&self) -> ReflowState {
        let Ok(raw) = ffi::terminal_data_reflow_state(
            self.raw_handle(),
            ffi::GhosttyTerminalReflowState::init_sized(),
        ) else {
            return ReflowState::default();
        };
        ReflowState {
            stale_rows: raw.stale_rows,
            resize_generation: raw.resize_generation,
            layout_generation: raw.layout_generation,
            viewport_stale: raw.viewport_stale,
        }
    }

    /// Reflows the newest stale pages: about `max_rows` rows (1..=65536) or `max_pages`
    /// pages (1..=64), then to the next line start. A step completes or changes nothing,
    /// and does not count as compression activity.
    ///
    /// # Errors
    /// [`VtError::ReflowFailed`] for limits outside the ranges or on allocation failure.
    pub fn reflow_step(
        &mut self,
        max_rows: usize,
        max_pages: usize,
    ) -> Result<ReflowStep, VtError> {
        let raw = ffi::terminal_reflow_step(self.raw_handle_mut(), max_rows, max_pages)
            .map_err(VtError::ReflowFailed)?;
        Ok(ReflowStep {
            pending: raw.state == ffi::GHOSTTY_TERMINAL_REFLOW_STEP_STATE_PENDING,
            rows_reflowed: raw.rows_reflowed,
            rows_delta: raw.rows_delta,
            viewport_changed: raw.viewport_changed,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::Terminal;

    /// Numbered lines, every third one long enough to wrap at 80 columns.
    fn history(lines: usize) -> Terminal {
        let mut term = Terminal::new(24, 80, 0).expect("terminal");
        let mut chunk = String::new();
        for n in 0..lines {
            if n % 3 == 0 {
                chunk.push_str(&format!("{n:07} {}\r\n", "w".repeat(110)));
            } else {
                chunk.push_str(&format!("{n:07} the quick brown fox\r\n"));
            }
            if chunk.len() > (1 << 19) {
                term.feed(chunk.as_bytes());
                chunk.clear();
            }
        }
        term.feed(chunk.as_bytes());
        term
    }

    #[test]
    fn reflow_state_is_zero_without_a_resize() {
        let mut term = history(30_000);
        let state = term.reflow_state();
        assert_eq!(state.stale_rows, 0);
        assert!(!state.viewport_stale);
        let step = term.reflow_step(2_000, 6).expect("step");
        assert!(!step.pending);
        assert_eq!((step.rows_reflowed, step.rows_delta), (0, 0));
    }

    #[test]
    fn a_lazy_resize_leaves_stale_rows_and_a_step_reduces_them() {
        let mut term = history(60_000);
        let before = term.reflow_state();
        term.resize(24, 60).expect("resize");
        let after = term.reflow_state();
        assert!(after.stale_rows > 0, "the resize reflowed everything");
        assert_ne!(after.resize_generation, before.resize_generation);

        let step = term.reflow_step(2_000, 6).expect("step");
        assert!(step.pending);
        assert!(step.rows_reflowed > 0);
        let stepped = term.reflow_state();
        assert!(stepped.stale_rows < after.stale_rows);
        assert_eq!(stepped.resize_generation, after.resize_generation);
        assert_ne!(stepped.layout_generation, after.layout_generation);

        let mut steps = 0;
        while term.reflow_step(2_000, 6).expect("step").pending {
            steps += 1;
            assert!(steps < 100_000, "the reflow never ended");
        }
        assert_eq!(term.reflow_state().stale_rows, 0);
    }

    #[test]
    fn the_step_limits_are_checked_by_the_library() {
        let mut term = history(1_000);
        assert!(term.reflow_step(0, 6).is_err());
        assert!(term.reflow_step(2_000, 65).is_err());
    }
}
