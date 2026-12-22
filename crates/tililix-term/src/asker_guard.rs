//! Cancels a pending clipboard read when the program that asked leaves the foreground.
//!
//! The approval dialog names the asking program. If another program takes the terminal while the
//! dialog is open, approving would hand the clipboard to a program the user never saw named, so the
//! read is cancelled instead.

use tililix_engine::effects::RequestId;
use tililix_pty::ForegroundState;

/// Who holds a pane's foreground: the shell, or a job by process group and command name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Identity {
    /// The pane's own process.
    Shell,
    /// Another job.
    Job {
        /// Process group id.
        pgid: libc::pid_t,
        /// The leader's command name, when `/proc` shows it.
        name: Option<String>,
    },
}

impl Identity {
    /// The identity of a foreground; `None` when it cannot be read, which never equals anything.
    pub fn of(state: &ForegroundState) -> Option<Identity> {
        match state {
            ForegroundState::Shell => Some(Identity::Shell),
            ForegroundState::Job(job) => Some(Identity::Job {
                pgid: job.pgid,
                name: job.name.clone(),
            }),
            ForegroundState::Unreadable => None,
        }
    }
}

/// The pending clipboard reads of one pane and who asked each.
#[derive(Debug, Default)]
pub struct AskerGuard {
    /// `None` identity: the asker could not be identified, so any change cancels.
    pending: Vec<(RequestId, Option<Identity>)>,
}

impl AskerGuard {
    /// Remembers that `id` was asked by `asker`.
    pub fn ask(&mut self, id: RequestId, asker: Option<Identity>) {
        self.pending.push((id, asker));
    }

    /// Forgets `id` (answered or cancelled elsewhere).
    pub fn resolved(&mut self, id: RequestId) {
        self.pending.retain(|(p, _)| *p != id);
    }

    /// The reads to cancel now that the foreground is `now`: every one whose asker is not it. An
    /// unreadable foreground or asker counts as a change. The returned reads are forgotten.
    pub fn foreground_changed(&mut self, now: Option<&Identity>) -> Vec<RequestId> {
        let mut cancelled = Vec::new();
        self.pending.retain(|(id, asker)| {
            let same = matches!((asker, now), (Some(a), Some(n)) if a == n);
            if !same {
                cancelled.push(*id);
            }
            same
        });
        cancelled
    }

    /// Whether any read is pending.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}
