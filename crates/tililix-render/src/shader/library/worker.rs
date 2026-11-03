//! A library's worker thread: a context sharing the app's, made on the main thread, and a
//! second `ShaderLibrary` on it, on the synchronous path, which compiles, links, settles and
//! warms each shader sent to it, then surrenders the entry. GL names are valid on every
//! context of the share group; the main context binds each object before use, as every frame
//! does. Dropping the `Worker` closes both channels: the thread ends after its job, tearing
//! down its own context; the library joins it on drop.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use super::{Entry, ShaderLibrary, WorkerSlot};
use crate::ffi::{share_current, WorkerContext};
use crate::gl::{Gl, GlApi};
use crate::shader::dialect::ShaderDialect;
use crate::shader::source::ShaderSource;
use crate::types::GlError;

/// The main thread's side of one worker.
pub(super) struct Worker {
    /// (ticket, source): one shader to prepare.
    pub(super) jobs: Sender<(u64, Arc<ShaderSource>)>,
    /// (ticket, the worker library's entry); no entry for a skipped job.
    pub(super) results: Receiver<(u64, Option<Entry>)>,
    /// Tickets released or restarted before their result came back, shared with the thread.
    pub(super) cancelled: Arc<Mutex<HashSet<u64>>>,
    pub(super) next_ticket: u64,
    /// Jobs sent and not answered yet, cancelled ones included.
    pub(super) in_flight: usize,
    pub(super) thread: JoinHandle<()>,
}

/// Makes a context sharing the current one and starts the thread on it, its library compiling
/// in `dialect`. None on any failure, logged at warning level; the caller asks once per
/// context.
pub(super) fn start(gl: &Gl, dialect: ShaderDialect) -> Option<Worker> {
    let (jobs, queue) = mpsc::channel();
    let (sender, results) = mpsc::channel();
    let cancelled: Arc<Mutex<HashSet<u64>>> = Arc::default();
    let shared = Arc::clone(&cancelled);
    let api = gl.caps().api;
    let started = share_current(gl.caps(), gl.raw()).and_then(|context| {
        std::thread::Builder::new()
            .name("tililix-shaders".to_owned())
            .spawn(move || work(context, api, dialect, &queue, &sender, &shared))
            .map_err(|e| GlError::Other(format!("shader worker thread: {e}")))
    });
    let thread = started
        .inspect_err(|err| log::warn!("custom shaders link on the main thread: {err}"))
        .ok()?;
    Some(Worker {
        jobs,
        results,
        cancelled,
        next_ticket: 0,
        in_flight: 0,
        thread,
    })
}

/// The cancelled tickets, poisoned or not (a set of integers stays consistent).
pub(super) fn lock(cancelled: &Mutex<HashSet<u64>>) -> MutexGuard<'_, HashSet<u64>> {
    cancelled.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The thread: a `Gl` on the shared context (entry points from `eglGetProcAddress`, checked as
/// `Gl::load` checks them) and a library on the synchronous path: `request` compiles, links
/// and settles, `poll` runs the warm-up draw. A job cancelled before it starts is skipped; each
/// entry is surrendered after `glFinish`, so the main context draws it at once. A result
/// nobody receives is deleted here.
fn work(
    context: WorkerContext,
    api: GlApi,
    dialect: ShaderDialect,
    jobs: &Receiver<(u64, Arc<ShaderSource>)>,
    results: &Sender<(u64, Option<Entry>)>,
    cancelled: &Mutex<HashSet<u64>>,
) {
    let ran = context.run(|lookup| {
        let gl = Gl::load_with(api, lookup)?;
        let mut library = ShaderLibrary::new(gl.caps());
        library.dialect = dialect;
        library.parallel = false;
        library.worker = WorkerSlot::Inside;
        for (ticket, source) in jobs {
            let entry = if lock(cancelled).contains(&ticket) {
                None
            } else {
                let id = library.request(&gl, &source);
                library.poll(&gl);
                gl.raw().finish();
                library.surrender(id)
            };
            if let Err(SendError((_, unread))) = results.send((ticket, entry)) {
                if let Some(entry) = unread {
                    library.delete_objects(gl.raw(), entry);
                }
                break;
            }
        }
        Ok::<(), GlError>(())
    });
    if let Err(err) = ran.and_then(|done| done) {
        log::warn!("the shader worker stopped: {err}");
    }
}
