//! GPU frame time from `GL_TIME_ELAPSED` queries, read one frame late so nothing waits.

use crate::ffi::epoxy_gl::RawGl;

use super::GlApi;

/// One query per frame: `active` while drawing, `pending` until the next frame reads it,
/// `spare` for reuse.
#[derive(Default)]
pub(crate) struct Timer {
    active: Option<glow::NativeQuery>,
    pending: Option<glow::NativeQuery>,
    spare: Vec<glow::NativeQuery>,
    /// Queries begun on this context (test seam).
    #[cfg(feature = "test-egl")]
    pub(crate) begun: u32,
}

impl Timer {
    /// Starts timing a frame; returns the previous frame's GPU time when the driver already has
    /// it. On GLES a disjoint event (EXT_disjoint_timer_query) voids the result. A query still
    /// active (a frame abandoned before `end`) is ended first and its time discarded: GL allows
    /// one active TIME_ELAPSED query, and only ended queries are ever read.
    pub(crate) fn begin(&mut self, raw: &RawGl, api: GlApi) -> Option<u64> {
        if let Some(abandoned) = self.active.take() {
            raw.query_end_elapsed();
            self.spare.push(abandoned);
        }
        let previous = self.pending.take().and_then(|query| {
            let ns = raw.query_result(query);
            self.spare.push(query);
            ns
        });
        let disjoint = api == GlApi::Gles30 && raw.gpu_disjoint();
        let query = match self.spare.pop() {
            Some(query) => Some(query),
            None => raw.query_new().ok(),
        };
        if let Some(query) = query {
            raw.query_begin_elapsed(query);
            self.active = Some(query);
            #[cfg(feature = "test-egl")]
            {
                self.begun = self.begun.saturating_add(1);
            }
        }
        if disjoint {
            None
        } else {
            previous
        }
    }

    /// Ends the frame's query; the next `begin` reads it.
    pub(crate) fn end(&mut self, raw: &RawGl) {
        if let Some(query) = self.active.take() {
            raw.query_end_elapsed();
            self.pending = Some(query);
        }
    }
}
