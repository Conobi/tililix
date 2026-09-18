//! Process-wide shared tokio runtime for async PTY I/O.

use std::sync::OnceLock;

/// Process-wide tokio runtime shared by all terminal widgets.
static SHARED_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Returns the shared tokio runtime, creating it on first access.
///
/// Two worker threads handle all PTY read/write tasks across every terminal
/// pane. Individual widgets obtain a `Handle` via `.handle().clone()`.
pub(crate) fn shared_runtime() -> &'static tokio::runtime::Runtime {
    SHARED_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("tililix-pty-io")
            .build()
            .expect("shared tokio runtime creation should succeed")
    })
}
