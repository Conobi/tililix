//! A pane on the host agent: its cached process state and its handlers.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::client::lock;
use crate::wire::QueryReply;

/// Called when something a pane's owner cares about changed or happened.
pub type Handler = Arc<dyn Fn() + Send + Sync>;

/// The last answer to `Query` and how it is being refreshed.
#[derive(Default)]
pub(crate) struct Cache {
    pub(crate) snapshot: Option<QueryReply>,
    pub(crate) fetched: Option<Instant>,
    pub(crate) in_flight: bool,
    /// The pane's process exited or the agent died: no more queries.
    pub(crate) finished: bool,
}

#[derive(Default)]
struct LostState {
    lost: bool,
    handler: Option<Handler>,
}

/// What the reader thread updates and the pane's owner reads.
#[derive(Default)]
pub(crate) struct PaneState {
    pub(crate) cache: Mutex<Cache>,
    on_change: Mutex<Option<Handler>>,
    lost: Mutex<LostState>,
}

impl PaneState {
    /// The pane's process exited: forget its state, tell the owner.
    pub(crate) fn exited(&self) {
        self.finish();
        self.notify_change();
    }

    /// The agent died: as `exited`, and run the lost handler (now or when it is set).
    pub(crate) fn lost(&self) {
        self.finish();
        let handler = {
            let mut lost = lock(&self.lost);
            lost.lost = true;
            lost.handler.clone()
        };
        if let Some(handler) = handler {
            handler();
        }
    }

    fn finish(&self) {
        let mut cache = lock(&self.cache);
        cache.finished = true;
        cache.snapshot = None;
    }

    pub(crate) fn notify_change(&self) {
        let handler = lock(&self.on_change).clone();
        if let Some(handler) = handler {
            handler();
        }
    }

    pub(crate) fn set_info_handler(&self, handler: Handler) {
        *lock(&self.on_change) = Some(handler);
    }

    pub(crate) fn set_lost_handler(&self, handler: Handler) {
        let already = {
            let mut lost = lock(&self.lost);
            lost.handler = Some(handler.clone());
            lost.lost
        };
        if already {
            handler();
        }
    }
}
