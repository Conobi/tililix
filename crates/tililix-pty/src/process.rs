//! The process behind a pane: the sandbox's own child, or one the host agent owns.

use std::os::unix::io::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use crate::agent_process::AgentProcess;
use crate::spawn::{ForegroundJob, ForegroundState, LocalProcess};
use crate::PtyError;

/// The process behind one pane. Every variant answers the same questions; the
/// agent variant answers them from a cache refreshed in the background.
pub enum PtyProcess {
    /// A child forked by this process (every non-Flatpak run, and the Flatpak fallback).
    Local(LocalProcess),
    /// A child the host agent owns.
    Agent(AgentProcess),
}

impl From<AgentProcess> for PtyProcess {
    fn from(process: AgentProcess) -> Self {
        Self::Agent(process)
    }
}

impl From<LocalProcess> for PtyProcess {
    fn from(process: LocalProcess) -> Self {
        Self::Local(process)
    }
}

impl PtyProcess {
    /// The master fd shared with the reader and the writer; it closes when the last holder drops.
    pub fn master(&self) -> Arc<OwnedFd> {
        match self {
            Self::Local(p) => p.master(),
            Self::Agent(p) => p.master(),
        }
    }

    /// Resizes the PTY; see [`LocalProcess::resize`].
    ///
    /// # Errors
    ///
    /// [`PtyError::Ioctl`] if the ioctl fails.
    pub fn resize(
        &self,
        cols: u16,
        rows: u16,
        x_pixels: u16,
        y_pixels: u16,
    ) -> Result<(), PtyError> {
        match self {
            Self::Local(p) => p.resize(cols, rows, x_pixels, y_pixels),
            Self::Agent(p) => p.resize(cols, rows, x_pixels, y_pixels),
        }
    }

    /// The directory of the job in the foreground, or of the pane's own process.
    /// May name a deleted directory; callers check.
    pub fn cwd(&self) -> Option<PathBuf> {
        match self {
            Self::Local(p) => p.cwd(),
            Self::Agent(p) => p.cwd(),
        }
    }

    /// The job holding the foreground when it is not the pane's own process.
    pub fn foreground_job(&self) -> Option<ForegroundJob> {
        match self {
            Self::Local(p) => p.foreground_job(),
            Self::Agent(p) => p.foreground_job(),
        }
    }

    /// Who holds the foreground; `Unreadable` when it cannot be told (an agent
    /// pane with no snapshot yet, a local pane whose PTY has no foreground group).
    pub fn foreground_state(&self) -> ForegroundState {
        match self {
            Self::Local(p) => p.foreground_state(),
            Self::Agent(p) => p.foreground_state(),
        }
    }

    /// The command name of the pane's own process, which follows an `exec`.
    pub fn child_name(&self) -> Option<String> {
        match self {
            Self::Local(p) => p.child_name(),
            Self::Agent(p) => p.child_name(),
        }
    }

    /// The child's pid in this process's namespace; `None` when the agent owns it.
    pub fn child_pid(&self) -> Option<libc::pid_t> {
        match self {
            Self::Local(p) => Some(p.child_pid()),
            Self::Agent(_) => None,
        }
    }

    /// Sends `signal` to the pane's process.
    ///
    /// # Errors
    ///
    /// [`PtyError::Ioctl`] if the process is gone or the signal cannot be sent.
    pub fn kill(&self, signal: libc::c_int) -> Result<(), PtyError> {
        match self {
            Self::Local(p) => p.kill(signal),
            Self::Agent(p) => p.kill(signal),
        }
    }

    /// Runs `handler` when what `cwd`/`foreground_job`/`child_name` return changed
    /// (agent panes only; a local pane's answers are always live). Called on a background thread.
    pub fn set_info_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
        if let Self::Agent(p) = self {
            p.set_info_handler(handler);
        }
    }

    /// Runs `handler` when the agent that owns this pane dies (agent panes only).
    /// Called on a background thread, possibly at once.
    pub fn set_lost_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
        if let Self::Agent(p) = self {
            p.set_lost_handler(handler);
        }
    }
}
