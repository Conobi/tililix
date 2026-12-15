//! Focus-in and focus-out reports.

/// `ESC [ I` when the pane gained focus, `ESC [ O` when it lost it.
///
/// No mode check: the engine decides whether to report (mode 1004 set and the focus value
/// changed, or the program just turned 1004 on) and queues these bytes as `Reply::Focus`.
pub fn encode(gained: bool) -> &'static [u8] {
    if gained {
        b"\x1b[I"
    } else {
        b"\x1b[O"
    }
}
