//! Whether the pane can be seen; output is drawn only when it can.

/// The pane's visibility inputs. Holds nothing yet: every pane counts as visible.
#[derive(Debug, Default)]
pub(in crate::terminal_widget) struct VisibilityState {}

impl VisibilityState {
    /// Always `true` until the widget tracks mapping and its toplevel's state.
    fn visible(&self) -> bool {
        true
    }
}

impl super::TerminalWidget {
    /// Whether new output should be drawn now. Visible to `tests.rs`.
    pub(in crate::terminal_widget) fn is_visible(&self) -> bool {
        self.vis.visible()
    }

    /// Construction hook for visibility tracking; called once, from
    /// `constructed`. Nothing is tracked yet, so it connects nothing.
    pub(super) fn install_visibility_tracking(&self) {}
}
