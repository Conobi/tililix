//! How a parse thread tells its owner that a batch is ready, without knowing about GTK.

/// Posts the pane's apply callback to the main loop. Called at most once per
/// false→true flip of wake_pending.
///
/// Runs on the parse thread with no lock held. It must only schedule the work
/// (the GTK impl posts at `G_PRIORITY_HIGH_IDLE`), never run it inline.
pub trait WakeSink: Send + Sync + 'static {
    fn wake(&self);
}
