//! The process behind a pane: the sandbox's own child, or one the host agent owns.

use std::os::unix::io::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use crate::spawn::{ForegroundJob, LocalProcess};
use crate::PtyError;

/// The process behind one pane. Every variant answers the same questions; the
/// agent variant answers them from a cache refreshed in the background.
pub enum PtyProcess {
    /// A child forked by this process (every non-Flatpak run, and the Flatpak fallback).
    Local(LocalProcess),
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
        }
    }

    /// The directory of the job in the foreground, or of the pane's own process.
    /// May name a deleted directory; callers check.
    pub fn cwd(&self) -> Option<PathBuf> {
        match self {
            Self::Local(p) => p.cwd(),
        }
    }

    /// The job holding the foreground when it is not the pane's own process.
    pub fn foreground_job(&self) -> Option<ForegroundJob> {
        match self {
            Self::Local(p) => p.foreground_job(),
        }
    }

    /// The command name of the pane's own process, which follows an `exec`.
    pub fn child_name(&self) -> Option<String> {
        match self {
            Self::Local(p) => p.child_name(),
        }
    }

    /// The child's pid in this process's namespace; `None` when the agent owns it.
    pub fn child_pid(&self) -> Option<libc::pid_t> {
        match self {
            Self::Local(p) => Some(p.child_pid()),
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
        }
    }
}
