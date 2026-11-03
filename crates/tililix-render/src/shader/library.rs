//! Shader programs on one GL context, shared by every pane: one entry per source content,
//! refcounted. A Ghostty shader is one pass program; a Tililix shader one program per function
//! its file defines, each linked with `Globals`, `TililixPane` and `TililixShader` at their
//! bindings and its samplers at fixed texture units.
//!
//! Compiles never run inside a frame. On an EGL context the first start makes a worker thread
//! (`worker`) whose own library, on a context sharing this one, compiles, links and warms each
//! shader off the main thread; `poll` installs what it hands back. Without a worker (GLX, or
//! one that could not start or died), with `KHR_parallel_shader_compile` (or its ARB alias)
//! `request` only starts the compiles and `poll` reads `GL_COMPLETION_STATUS` before any
//! status query that could wait; without either `request` compiles and links at once, so call
//! it from an idle. Owner thread; the context is current for every call taking `&Gl`. No GL
//! call on drop: `release` frees, `context_lost` forgets. Retiring a worker never waits; the
//! library's drop closes every channel and joins every worker it started (after a link in
//! progress), so each tears down its EGL context while EGL is alive.

mod worker;

use std::collections::{BTreeMap, HashMap};
use std::marker::PhantomData;
use std::sync::mpsc::TryRecvError;
use std::sync::Arc;

use crate::ffi::epoxy_gl::{RawGl, TexelFormat};
use crate::gl::{Gl, GlCaps};
use crate::shader::dialect::{assemble_fragment, pass_vertex, select_dialect, ShaderDialect};
use crate::shader::inputs::{TILILIX_PANE_SIZE, TILILIX_SHADER_SIZE};
use crate::shader::source::ShaderSource;
use crate::shader::tililix::{
    assemble_tililix, ImageFormat, ShaderImage, TililixFunction, TililixLayout, MAX_IMAGES,
    TILILIX_PANE_BINDING, TILILIX_SHADER_BINDING,
};
use crate::shader::uniforms::STD140_SIZE;
use crate::types::GlError;

/// Test seam: a block's data size and, per queried name, (offset, array stride).
#[cfg(feature = "test-egl")]
#[doc(hidden)]
pub type BlockLayout = (i32, Vec<Option<(i32, i32)>>);

/// Uniform-block binding point of `Globals` in every pass program.
pub(crate) const GLOBALS_BINDING: u32 = 1;
/// Texture unit of every sampler a Tililix program declares, by GLSL name.
pub(crate) const TILILIX_SAMPLERS: [(&str, u32); 13] = [
    ("tililixPicture", 0),
    ("tililixText", 1),
    ("tililixCursor", 2),
    ("tililixCursorLayer", 3),
    ("tililixGrid", 4),
    ("BufferA", 5),
    ("BufferB", 6),
    ("BufferC", 7),
    ("BufferD", 8),
    ("_tl_limit", 9),
    ("_tl_shift_in", 10),
    ("_tl_warp_text", 11),
    ("_tl_warp_cursor", 12),
];
/// Texture units of a Tililix shader's embedded images, in declaration order.
pub(crate) const IMAGE_UNITS: [u32; MAX_IMAGES] = [13, 14];
/// The log line of a shader refused for want of float render targets.
const NEEDS_FLOAT_TARGETS: &str = "needs float render targets, which this context does not offer";
/// Longest driver log kept per failure, in bytes.
const MAX_LOG_BYTES: usize = 8 * 1024;

/// One shader of this library: one per source content while referenced; never reused within
/// a library, so a re-request after the last release gets a new id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShaderId(u32);

impl ShaderId {
    /// Any id, for unit tests of other modules.
    #[cfg(test)]
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

/// Why a shader cannot run on this context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureKind {
    /// The driver refused one of its programs; the log is the driver's.
    Compile,
    /// It has buffers or letter moves and the context cannot render into float textures.
    NeedsFloatBuffers,
    /// Tililix's own composite or stack programs cannot be built on this context; only a new
    /// context can fix it.
    Composite,
}

/// A failed shader: why, and the lines to show (at most 8 KiB in total).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderFailure {
    pub kind: FailureKind,
    pub log: Vec<String>,
}

/// Where a shader stands on this context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShaderStatus {
    Compiling,
    Ready,
    Failed(ShaderFailure),
}

/// One linked pass program: Ghostty's (`Globals` at binding 1, `iChannel0` at unit 0) or one
/// Tililix function's. A copyable handle, valid while its shader lives on the current context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassProgram {
    program: glow::NativeProgram,
    /// `tililixPassSize`, set per draw (Tililix programs only).
    pass_size: Option<glow::NativeUniformLocation>,
}

impl PassProgram {
    /// The GL program the pass loop binds.
    pub(crate) fn program(self) -> glow::NativeProgram {
        self.program
    }

    /// Location of `tililixPassSize`; None for a Ghostty pass.
    pub(crate) fn pass_size(self) -> Option<glow::NativeUniformLocation> {
        self.pass_size
    }
}

/// A linked Tililix shader: its layout and one pass program per function it defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TililixProgram {
    layout: TililixLayout,
    /// Indexed by `TililixFunction as usize`.
    passes: [Option<PassProgram>; 9],
    /// The library entry's image textures, for `IMAGE_UNITS`; None past the file's images.
    images: [Option<glow::NativeTexture>; MAX_IMAGES],
}

impl TililixProgram {
    /// What the file defines and declares, as `validate` found it.
    pub fn layout(&self) -> &TililixLayout {
        &self.layout
    }

    /// The program running `function`; None when the file does not define it.
    pub(crate) fn pass(&self, function: TililixFunction) -> Option<PassProgram> {
        self.passes.get(function as usize).copied().flatten()
    }

    /// The textures every pass binds at `IMAGE_UNITS`.
    pub(crate) fn images(&self) -> [Option<glow::NativeTexture>; MAX_IMAGES] {
        self.images
    }
}

/// A ready shader's programs, as one step of a stack runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackProgram {
    Ghostty(PassProgram),
    Tililix(TililixProgram),
}

/// One program's compile state.
enum ProgramState {
    /// Compile and link issued; both shaders still attached.
    Pending {
        vs: glow::NativeShader,
        fs: glow::NativeShader,
        program: glow::NativeProgram,
        tililix: bool,
    },
    Linked(PassProgram),
    /// The driver's log (or why GL refused to create an object), capped.
    Failed(Vec<String>),
    /// No GL object yet: requested while the context was lost; the restart starts it.
    Unstarted,
    /// Sent to the worker as this ticket; its result replaces the state.
    Preparing(u64),
}

/// The driver's log as lines, blank lines dropped, at most `MAX_LOG_BYTES` in total: the line
/// that crosses the limit is cut at a char boundary and the rest dropped.
fn cap_log(log: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut left = MAX_LOG_BYTES;
    for line in log.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        if left == 0 {
            break;
        }
        let mut end = line.len().min(left);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        out.push(line[..end].to_owned());
        left -= end;
    }
    out
}

/// A shader's status from a refusal made before compiling, its programs' states, and the
/// failure log of the built-in programs it needs (None when they build): a refusal wins, then
/// the first failed program, then compiling until every program linked; a fully linked shader
/// fails as `Composite` while its built-ins cannot be built.
fn entry_status<'a>(
    refused: Option<&ShaderFailure>,
    states: impl IntoIterator<Item = &'a ProgramState>,
    builtin: Option<&[String]>,
) -> ShaderStatus {
    if let Some(failure) = refused {
        return ShaderStatus::Failed(failure.clone());
    }
    let mut linked = true;
    for state in states {
        match state {
            ProgramState::Failed(log) => {
                return ShaderStatus::Failed(ShaderFailure {
                    kind: FailureKind::Compile,
                    log: log.clone(),
                })
            }
            ProgramState::Linked(_) => {}
            ProgramState::Pending { .. } | ProgramState::Unstarted | ProgramState::Preparing(_) => {
                linked = false
            }
        }
    }
    match (linked, builtin) {
        (false, _) => ShaderStatus::Compiling,
        (true, Some(log)) => ShaderStatus::Failed(ShaderFailure {
            kind: FailureKind::Composite,
            log: log.to_vec(),
        }),
        (true, None) => ShaderStatus::Ready,
    }
}

/// Buffers and letter moves draw into float textures.
fn needs_float(layout: &TililixLayout) -> bool {
    layout.buffers.iter().any(Option::is_some) || layout.functions.has(TililixFunction::MoveLetter)
}

/// One source content and its users.
struct Entry {
    source: Arc<ShaderSource>,
    refs: u32,
    held: bool,
    /// Ghostty: one program (no function). Tililix: one per function the layout lists.
    programs: Vec<(Option<TililixFunction>, ProgramState)>,
    /// Failed before any compile.
    refused: Option<ShaderFailure>,
    /// One texture per `source.images()`, uploaded with the programs; empty while lost.
    images: Vec<glow::NativeTexture>,
    /// The status `poll` last reported.
    reported: ShaderStatus,
}

impl Entry {
    /// Every program linked (none refused, none missing).
    fn linked(&self) -> bool {
        self.refused.is_none()
            && !self.programs.is_empty()
            && self
                .programs
                .iter()
                .all(|(_, state)| matches!(state, ProgramState::Linked(_)))
    }
}

/// GL objects a constructor made before it may still fail; `free` undoes them.
#[derive(Default)]
struct Made {
    textures: Vec<glow::NativeTexture>,
    buffers: Vec<glow::NativeBuffer>,
    framebuffers: Vec<glow::NativeFramebuffer>,
}

impl Made {
    /// Deletes everything recorded; the context must be current.
    fn free(self, raw: &RawGl) {
        self.framebuffers
            .into_iter()
            .for_each(|f| raw.framebuffer_delete(f));
        self.textures
            .into_iter()
            .for_each(|t| raw.texture_delete(t));
        self.buffers.into_iter().for_each(|b| raw.buffer_delete(b));
    }
}

/// A 1×1 target, stand-in textures and zeroed uniform buffers for warm-up draws; kept for the
/// context's life.
struct Warmup {
    framebuffer: glow::NativeFramebuffer,
    input: glow::NativeTexture,
    grid: glow::NativeTexture,
    /// `Globals`, `TililixPane`, `TililixShader`.
    blocks: [glow::NativeBuffer; 3],
}

impl Warmup {
    /// Everything a warm-up draw binds; nothing is left allocated on failure.
    fn new(raw: &RawGl) -> Result<Self, GlError> {
        let mut made = Made::default();
        let built = (|| -> Result<Self, GlError> {
            let target =
                raw.texture_new(glow::SRGB8_ALPHA8, glow::RGBA, (1, 1), glow::NEAREST, None)?;
            made.textures.push(target);
            let framebuffer = raw.framebuffer_for(target)?;
            made.framebuffers.push(framebuffer);
            let input = raw.texture_new(
                glow::RGBA8,
                glow::RGBA,
                (1, 1),
                glow::NEAREST,
                Some(&[0u8; 4][..]),
            )?;
            made.textures.push(input);
            let grid = raw.texture_new_typed(
                TexelFormat::RGBA32UI,
                (1, 1),
                glow::NEAREST,
                Some(&[0u8; 16][..]),
            )?;
            made.textures.push(grid);
            let mut blocks = Vec::with_capacity(3);
            for size in [STD140_SIZE, TILILIX_PANE_SIZE, TILILIX_SHADER_SIZE] {
                let ubo = raw.uniform_buffer_new(size)?;
                made.buffers.push(ubo);
                raw.uniform_buffer_write(ubo, &vec![0u8; size]);
                blocks.push(ubo);
            }
            let blocks = <[glow::NativeBuffer; 3]>::try_from(blocks)
                .map_err(|_| GlError::Other("warm-up blocks missing".to_owned()))?;
            Ok(Self {
                framebuffer,
                input,
                grid,
                blocks,
            })
        })();
        if built.is_err() {
            made.free(raw);
        }
        built
    }
}

/// This library's worker thread on the current context.
enum WorkerSlot {
    /// Not tried on this context yet: its first start tries.
    Untried,
    Running(worker::Worker),
    /// Could not be made, or died: today's path until the context is replaced.
    Off,
    /// This library is a worker's own: it never makes a worker nor builds the built-ins.
    Inside,
}

/// Programs keyed by source content, refcounted. Owner thread; the context is current for
/// every call taking `&Gl`.
pub struct ShaderLibrary {
    dialect: ShaderDialect,
    parallel: bool,
    float_targets: bool,
    /// `glMaxShaderCompilerThreads` was called on this context.
    threads_asked: bool,
    /// `context_lost` ran and no `poll` has restarted the entries yet.
    lost: bool,
    /// The composite program's build failure on this context (cached by `Gl`).
    composite_error: Option<Vec<String>>,
    /// The stack programs' build failure on this context (cached by `Gl`).
    stack_error: Option<Vec<String>>,
    entries: BTreeMap<u32, Entry>,
    by_sha: HashMap<[u8; 32], ShaderId>,
    next_id: u32,
    warmup: Option<Warmup>,
    to_warm: Vec<PassProgram>,
    worker: WorkerSlot,
    /// Retired workers, joined on drop; finished ones are pruned at each retirement.
    retired: Vec<std::thread::JoinHandle<()>>,
    _owner_thread: PhantomData<*const ()>,
}

impl ShaderLibrary {
    /// Picks the dialect, compile path and float support from `caps`; holds no GL object yet.
    pub fn new(caps: &GlCaps) -> Self {
        Self {
            dialect: select_dialect(caps.api, caps.version, &caps.shader_extensions),
            parallel: caps.shader_extensions.parallel_compile,
            float_targets: caps.float_targets,
            threads_asked: false,
            lost: false,
            composite_error: None,
            stack_error: None,
            entries: BTreeMap::new(),
            by_sha: HashMap::new(),
            next_id: 0,
            warmup: None,
            to_warm: Vec::new(),
            worker: WorkerSlot::Untried,
            retired: Vec::new(),
            _owner_thread: PhantomData,
        }
    }

    /// One id per source content; refcounted (each call takes a reference). Starts the
    /// compiles: sent to the worker, else only issued with parallel compile, else compiled and
    /// linked here, so call it from an idle, never inside a frame. A `Failed` entry whose
    /// programs failed compiles again on request (holders see `Compiling` until it settles);
    /// refusals and built-in failures do not change by asking again.
    pub fn request(&mut self, gl: &Gl, source: &Arc<ShaderSource>) -> ShaderId {
        let sha = source.sha256();
        if let Some(&id) = self.by_sha.get(&sha) {
            let retry = matches!(
                self.status(id),
                ShaderStatus::Failed(ShaderFailure {
                    kind: FailureKind::Compile,
                    ..
                })
            );
            if let Some(entry) = self.entries.get_mut(&id.0) {
                entry.refs += 1;
            }
            if retry {
                self.start_entry(gl, id.0);
            }
            return id;
        }
        let id = ShaderId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.insert(
            id.0,
            Entry {
                source: Arc::clone(source),
                refs: 1,
                held: false,
                programs: Vec::new(),
                refused: None,
                images: Vec::new(),
                reported: ShaderStatus::Compiling,
            },
        );
        self.by_sha.insert(sha, id);
        self.start_entry(gl, id.0);
        self.check_builtins(gl);
        id
    }

    /// Drops one reference; the last one deletes the shader's programs and images and forgets
    /// its id.
    pub fn release(&mut self, gl: &Gl, shader: ShaderId) {
        let Some(entry) = self.entries.get_mut(&shader.0) else {
            return;
        };
        entry.refs = entry.refs.saturating_sub(1);
        if entry.refs > 0 {
            return;
        }
        let Some(entry) = self.entries.remove(&shader.0) else {
            return;
        };
        if self.by_sha.get(&entry.source.sha256()) == Some(&shader) {
            self.by_sha.remove(&entry.source.sha256());
        }
        if !self.lost {
            self.delete_objects(gl.raw(), entry);
        }
    }

    /// Never blocks with a worker or parallel compile. Installs the worker's results (deleting
    /// those nobody waits for), settles finished compiles, runs the 1×1 warm-up draw of newly
    /// linked programs, builds the built-ins a newly ready shader needs, and returns the
    /// shaders whose status moved since the last poll. After `context_lost`, first restarts
    /// every entry on `gl`'s context (its caps pick the dialect and float support again).
    pub fn poll(&mut self, gl: &Gl) -> Vec<(ShaderId, ShaderStatus)> {
        if self.lost {
            self.restart(gl);
        }
        self.drain(gl);
        let raw = gl.raw();
        let parallel = self.parallel;
        for entry in self.entries.values_mut() {
            let images = entry.source.images();
            for (_, state) in &mut entry.programs {
                let ProgramState::Pending {
                    vs,
                    fs,
                    program,
                    tililix,
                } = state
                else {
                    continue;
                };
                let (vs, fs, program, tililix) = (*vs, *fs, *program, *tililix);
                if parallel
                    && !(raw.shader_done(vs) && raw.shader_done(fs) && raw.program_done(program))
                {
                    continue;
                }
                *state = settle(raw, vs, fs, program, tililix.then_some(images));
                if let ProgramState::Linked(pass) = state {
                    self.to_warm.push(*pass);
                }
            }
        }
        self.warm_up(gl);
        self.check_builtins(gl);
        let ids: Vec<u32> = self.entries.keys().copied().collect();
        let mut changes = Vec::new();
        for id in ids {
            let status = self.status(ShaderId(id));
            if let Some(entry) = self.entries.get_mut(&id) {
                if entry.reported != status {
                    entry.reported = status.clone();
                    changes.push((ShaderId(id), status));
                }
            }
        }
        changes
    }

    /// `Failed` (`Compile`, "unknown shader") for an id no live entry has.
    pub fn status(&self, shader: ShaderId) -> ShaderStatus {
        let Some(entry) = self.entries.get(&shader.0) else {
            return ShaderStatus::Failed(ShaderFailure {
                kind: FailureKind::Compile,
                log: vec!["unknown shader".to_owned()],
            });
        };
        if entry.held || self.lost {
            return ShaderStatus::Compiling;
        }
        let builtin = match entry.source.tililix() {
            Some(_) => self.composite_error.as_ref().or(self.stack_error.as_ref()),
            None => self.composite_error.as_ref(),
        };
        entry_status(
            entry.refused.as_ref(),
            entry.programs.iter().map(|(_, state)| state),
            builtin.map(Vec::as_slice),
        )
    }

    /// The shader's programs; Some only when `Ready`.
    pub fn program(&self, shader: ShaderId) -> Option<StackProgram> {
        if self.status(shader) != ShaderStatus::Ready {
            return None;
        }
        let entry = self.entries.get(&shader.0)?;
        let linked = |state: &ProgramState| match state {
            ProgramState::Linked(pass) => Some(*pass),
            _ => None,
        };
        match entry.source.tililix() {
            None => entry
                .programs
                .first()
                .and_then(|(_, state)| linked(state))
                .map(StackProgram::Ghostty),
            Some(layout) => {
                let mut passes = [None; 9];
                for (function, state) in &entry.programs {
                    let (Some(function), Some(pass)) = (function, linked(state)) else {
                        return None;
                    };
                    if let Some(slot) = passes.get_mut(*function as usize) {
                        *slot = Some(pass);
                    }
                }
                let mut images = [None; MAX_IMAGES];
                for (slot, texture) in images.iter_mut().zip(&entry.images) {
                    *slot = Some(*texture);
                }
                Some(StackProgram::Tililix(TililixProgram {
                    layout: *layout,
                    passes,
                    images,
                }))
            }
        }
    }

    /// True while any shader waits for a compile or a restart, or any sent job for its result,
    /// released ones included (the caller keeps a poll tick, which drains late results).
    pub fn is_compiling(&self) -> bool {
        self.lost
            || matches!(&self.worker, WorkerSlot::Running(running) if running.in_flight > 0)
            || self.entries.values().any(|entry| {
                entry.held
                    || entry.programs.iter().any(|(_, state)| {
                        matches!(
                            state,
                            ProgramState::Pending { .. } | ProgramState::Unstarted
                        )
                    })
            })
    }

    /// The context is gone: forgets every GL handle without a GL call and drops the worker
    /// (its channels close, so no result from before the loss is read); entries keep their
    /// sources, ids and references and report `Compiling` until a `poll` on the new context
    /// restarts them, on a new worker.
    pub fn context_lost(&mut self) {
        self.set_worker(WorkerSlot::Untried);
        for entry in self.entries.values_mut() {
            entry.programs.clear();
            entry.images.clear();
        }
        self.composite_error = None;
        self.stack_error = None;
        self.warmup = None;
        self.to_warm.clear();
        self.lost = true;
    }

    /// Test seam: keeps `shader` reported as `Compiling` whatever the driver says.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn hold_compiling(&mut self, shader: ShaderId, hold: bool) {
        if let Some(entry) = self.entries.get_mut(&shader.0) {
            entry.held = hold;
        }
    }

    /// Test seam: a worker thread prepares this library's programs.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn worker_running(&self) -> bool {
        matches!(self.worker, WorkerSlot::Running(_))
    }

    /// Test seam: state the worker thread holds until it ends (no strong reference after).
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn worker_probe(&self) -> Option<std::sync::Weak<impl Sized>> {
        match &self.worker {
            WorkerSlot::Running(running) => Some(Arc::downgrade(&running.cancelled)),
            _ => None,
        }
    }

    /// Test seam: no worker on this context, as under GLX; call before the first request.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn refuse_worker(&mut self) {
        self.worker = WorkerSlot::Off;
    }

    /// Test seam: programs holding a GL object (compiling, preparing or linked).
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn live_programs(&self) -> usize {
        self.entries
            .values()
            .flat_map(|entry| &entry.programs)
            .filter(|(_, state)| {
                matches!(
                    state,
                    ProgramState::Pending { .. }
                        | ProgramState::Linked(_)
                        | ProgramState::Preparing(_)
                )
            })
            .count()
    }

    /// Test seam: image textures held across every shader.
    #[doc(hidden)]
    pub fn live_images(&self) -> usize {
        self.entries.values().map(|entry| entry.images.len()).sum()
    }

    /// Test seam: GL's view of uniform block `block` in `shader`'s first program (a Tililix
    /// shader's first function in `TililixFunction` order): its data size and, per name,
    /// (offset, array stride); None while the shader is not ready or the block is inactive.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn block_layout(
        &self,
        gl: &Gl,
        shader: ShaderId,
        block: &str,
        names: &[&str],
    ) -> Option<BlockLayout> {
        let pass = match self.program(shader)? {
            StackProgram::Ghostty(pass) => pass,
            StackProgram::Tililix(tililix) => tililix.passes.iter().flatten().next().copied()?,
        };
        let raw = gl.raw();
        let size = raw.uniform_block_size(pass.program, block)?;
        Some((size, raw.uniform_layout(pass.program, names)))
    }

    /// (Re)starts every program of entry `id`: old GL objects are deleted (unless the context
    /// is lost) or its job on the worker cancelled, and the layout is checked against the
    /// context's float support. With a worker, the worker uploads the images and builds the
    /// programs, which wait as `Preparing`; else the images are uploaded and one program per
    /// function (or the single Ghostty pass) starts compiling here. A failed upload fails the
    /// shader as `Compile`, so a new request tries again.
    fn start_entry(&mut self, gl: &Gl, id: u32) {
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let old = std::mem::take(&mut entry.programs);
        let old_images = std::mem::take(&mut entry.images);
        let source = Arc::clone(&entry.source);
        if !self.lost {
            for (_, state) in old {
                self.delete_state(gl.raw(), state);
            }
            for texture in old_images {
                gl.raw().texture_delete(texture);
            }
        }
        let layout = source.tililix().copied();
        let mut refused = layout
            .filter(|layout| needs_float(layout) && !self.float_targets)
            .map(|_| ShaderFailure {
                kind: FailureKind::NeedsFloatBuffers,
                log: vec![NEEDS_FLOAT_TARGETS.to_owned()],
            });
        let functions: Vec<Option<TililixFunction>> = match layout {
            None => vec![None],
            Some(layout) => layout.functions.iter().map(Some).collect(),
        };
        let ticket = if refused.is_none() && !self.lost {
            self.send_job(gl, &source)
        } else {
            None
        };
        if let (Some(ticket), Some(entry)) = (ticket, self.entries.get_mut(&id)) {
            entry.programs = functions
                .into_iter()
                .map(|function| (function, ProgramState::Preparing(ticket)))
                .collect();
            entry.refused = None;
            return;
        }
        let mut images = Vec::new();
        if refused.is_none() && !self.lost {
            match upload_images(gl.raw(), source.images()) {
                Ok(uploaded) => images = uploaded,
                Err(log) => {
                    refused = Some(ShaderFailure {
                        kind: FailureKind::Compile,
                        log: vec![log],
                    })
                }
            }
        }
        let programs = if refused.is_some() {
            Vec::new()
        } else {
            functions
                .into_iter()
                .map(|function| (function, self.start(gl, &source, function)))
                .collect()
        };
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.programs = programs;
            entry.refused = refused;
            entry.images = images;
        }
    }

    /// `source`'s ticket on this context's worker, which the context's first start tries to
    /// make; None without a worker.
    fn send_job(&mut self, gl: &Gl, source: &Arc<ShaderSource>) -> Option<u64> {
        if matches!(self.worker, WorkerSlot::Untried) {
            self.worker =
                worker::start(gl, self.dialect).map_or(WorkerSlot::Off, WorkerSlot::Running);
        }
        let WorkerSlot::Running(running) = &mut self.worker else {
            return None;
        };
        let ticket = running.next_ticket;
        running.next_ticket = ticket.wrapping_add(1);
        running.in_flight += 1;
        // Fails only if the worker died: `drain` then finds the results disconnected.
        let _ = running.jobs.send((ticket, Arc::clone(source)));
        Some(ticket)
    }

    /// Installs each worker result whose entry still waits for its ticket and deletes any
    /// other (its entry released or restarted); a skipped job its entry still waits on
    /// restarts that entry. Never waits; a worker found gone is retired.
    fn drain(&mut self, gl: &Gl) {
        loop {
            let WorkerSlot::Running(running) = &mut self.worker else {
                return;
            };
            let (ticket, prepared) = match running.results.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => return self.worker_gone(gl),
            };
            running.in_flight = running.in_flight.saturating_sub(1);
            let cancelled = Arc::clone(&running.cancelled);
            let waiting = self.entries.iter().find(|(_, entry)| {
                matches!(entry.programs.first(),
                    Some((_, ProgramState::Preparing(t))) if *t == ticket)
            });
            match (prepared, waiting.map(|(&id, _)| id)) {
                (Some(done), Some(id)) => {
                    if let Some(entry) = self.entries.get_mut(&id) {
                        entry.programs = done.programs;
                        entry.images = done.images;
                        entry.refused = done.refused;
                    }
                }
                (Some(done), None) => self.delete_objects(gl.raw(), done),
                // Skipped, yet its entry still waits on it: never left preparing.
                (None, Some(id)) => self.start_entry(gl, id),
                (None, None) => {}
            }
            worker::lock(&cancelled).remove(&ticket);
        }
    }

    /// Replaces the worker slot without waiting: a running worker's channels close and its
    /// thread joins the retired ones.
    fn set_worker(&mut self, next: WorkerSlot) {
        if let WorkerSlot::Running(old) = std::mem::replace(&mut self.worker, next) {
            self.retired.retain(|thread| !thread.is_finished());
            self.retired.push(old.thread);
        }
    }

    /// The worker died: logged, and every entry it was preparing starts again on this
    /// thread, today's path until the context is replaced.
    fn worker_gone(&mut self, gl: &Gl) {
        log::warn!("the shader worker stopped; custom shaders link on the main thread");
        self.set_worker(WorkerSlot::Off);
        let waiting: Vec<u32> = self
            .entries
            .iter()
            .filter(|(_, e)| matches!(e.programs.first(), Some((_, ProgramState::Preparing(_)))))
            .map(|(id, _)| *id)
            .collect();
        for id in waiting {
            self.start_entry(gl, id);
        }
    }

    /// Issues one program's compile and link; settles it at once without parallel compile.
    fn start(
        &mut self,
        gl: &Gl,
        source: &ShaderSource,
        function: Option<TililixFunction>,
    ) -> ProgramState {
        if self.lost {
            return ProgramState::Unstarted;
        }
        let raw = gl.raw();
        if self.parallel && !self.threads_asked {
            raw.max_shader_compiler_threads(u32::MAX);
            self.threads_asked = true;
        }
        let fragment = match function {
            None => assemble_fragment(self.dialect, source),
            Some(function) => assemble_tililix(self.dialect, source, function),
        };
        let tililix = function.is_some();
        let state = match start_program(raw, self.dialect, &fragment) {
            Ok((vs, fs, program)) if self.parallel => ProgramState::Pending {
                vs,
                fs,
                program,
                tililix,
            },
            Ok((vs, fs, program)) => {
                settle(raw, vs, fs, program, tililix.then_some(source.images()))
            }
            Err(err) => ProgramState::Failed(cap_log(&err.to_string())),
        };
        if let ProgramState::Linked(pass) = &state {
            self.to_warm.push(*pass);
        }
        state
    }

    /// Deletes the GL objects of `state`, or cancels its job on the worker; the context must be
    /// current.
    fn delete_state(&mut self, raw: &RawGl, state: ProgramState) {
        match state {
            ProgramState::Pending {
                vs, fs, program, ..
            } => {
                for shader in [vs, fs] {
                    raw.program_detach(program, shader);
                    raw.shader_delete(shader);
                }
                raw.program_delete(program);
            }
            ProgramState::Linked(pass) => {
                self.to_warm.retain(|p| *p != pass);
                raw.program_delete(pass.program);
            }
            ProgramState::Preparing(ticket) => {
                if let WorkerSlot::Running(running) = &self.worker {
                    worker::lock(&running.cancelled).insert(ticket);
                }
            }
            ProgramState::Failed(_) | ProgramState::Unstarted => {}
        }
    }

    /// Deletes `entry`'s programs and images (or cancels its job); the context must be
    /// current.
    fn delete_objects(&mut self, raw: &RawGl, entry: Entry) {
        for (_, state) in entry.programs {
            self.delete_state(raw, state);
        }
        for texture in entry.images {
            raw.texture_delete(texture);
        }
    }

    /// Worker side: forgets `shader` without deleting anything; its programs, images and
    /// refusal are the caller's from now on.
    fn surrender(&mut self, shader: ShaderId) -> Option<Entry> {
        let entry = self.entries.remove(&shader.0)?;
        self.by_sha.remove(&entry.source.sha256());
        Some(entry)
    }

    /// After a loss: the dialect, compile path and float support of the new context, then
    /// every entry started again.
    fn restart(&mut self, gl: &Gl) {
        let caps = gl.caps();
        self.dialect = select_dialect(caps.api, caps.version, &caps.shader_extensions);
        self.parallel = caps.shader_extensions.parallel_compile;
        self.float_targets = caps.float_targets;
        self.threads_asked = false;
        self.lost = false;
        let ids: Vec<u32> = self.entries.keys().copied().collect();
        for id in ids {
            self.start_entry(gl, id);
        }
    }

    /// Once any shader's programs all linked, builds the composite program (and, for a Tililix
    /// shader, the stack programs) outside any frame; a failure is kept and fails every ready
    /// shader that needs it.
    fn check_builtins(&mut self, gl: &Gl) {
        if matches!(self.worker, WorkerSlot::Inside) {
            return;
        }
        let any = self.entries.values().any(Entry::linked);
        let any_tililix = self
            .entries
            .values()
            .any(|entry| entry.linked() && entry.source.tililix().is_some());
        if any && self.composite_error.is_none() {
            if let Err(err) = gl.composite_program() {
                self.composite_error = Some(cap_log(&err.to_string()));
            }
        }
        if any_tililix && self.stack_error.is_none() {
            if let Err(err) = gl.stack_programs() {
                self.stack_error = Some(cap_log(&err.to_string()));
            }
        }
    }

    /// One draw of each newly linked program, outside any frame, every block and sampler
    /// bound, so a driver that defers backend compilation to the first draw does it now. The
    /// draws are scissored to nothing: no fragment of user code runs here, so a shader that
    /// never returns cannot hang a compile. Errors are logged and drained.
    fn warm_up(&mut self, gl: &Gl) {
        if self.to_warm.is_empty() {
            return;
        }
        let raw = gl.raw();
        if self.warmup.is_none() {
            match Warmup::new(raw) {
                Ok(warmup) => self.warmup = Some(warmup),
                Err(err) => {
                    log::debug!("shader warm-up skipped: {err}");
                    self.to_warm.clear();
                    return;
                }
            }
        }
        let Some(warmup) = &self.warmup else {
            return;
        };
        raw.bind_framebuffer(Some(warmup.framebuffer));
        raw.viewport((1, 1));
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        for (binding, ubo) in [
            GLOBALS_BINDING,
            TILILIX_PANE_BINDING,
            TILILIX_SHADER_BINDING,
        ]
        .into_iter()
        .zip(warmup.blocks)
        {
            raw.bind_uniform_buffer(binding, Some(ubo));
        }
        for unit in TILILIX_SAMPLERS
            .map(|(_, unit)| unit)
            .into_iter()
            .chain(IMAGE_UNITS)
        {
            raw.bind_texture_unit(unit, warmup.input);
        }
        raw.bind_texture_unit(4, warmup.grid);
        raw.scissor_nothing();
        for pass in self.to_warm.drain(..) {
            raw.use_program(Some(pass.program));
            raw.draw_fullscreen_triangle();
        }
        raw.disable(glow::SCISSOR_TEST);
        raw.use_program(None);
        for binding in [
            GLOBALS_BINDING,
            TILILIX_PANE_BINDING,
            TILILIX_SHADER_BINDING,
        ] {
            raw.bind_uniform_buffer(binding, None);
        }
        raw.bind_vertex_array(None);
        raw.bind_framebuffer(None);
        if let Err(err) = gl.check_error() {
            log::debug!("shader warm-up: {err}");
        }
    }
}

impl Drop for ShaderLibrary {
    /// Closes every worker's channels and joins each worker; no GL call on this thread.
    fn drop(&mut self) {
        self.set_worker(WorkerSlot::Off);
        for _panicked in self.retired.drain(..).filter_map(|t| t.join().err()) {
            log::debug!("a shader worker panicked");
        }
    }
}

/// One tiling texture per image, in order; on a failure, deletes the ones made and returns
/// the line to log.
fn upload_images(raw: &RawGl, images: &[ShaderImage]) -> Result<Vec<glow::NativeTexture>, String> {
    let mut made = Vec::with_capacity(images.len());
    for image in images {
        let texel = match image.format() {
            ImageFormat::R8 => TexelFormat::R8,
            ImageFormat::Rgba8 => TexelFormat::SRGB8_ALPHA8,
        };
        match raw.texture_new_tiling(texel, image.size(), image.texels()) {
            Ok(texture) => made.push(texture),
            Err(err) => {
                made.into_iter().for_each(|t| raw.texture_delete(t));
                return Err(format!("image {}: {err}", image.name()));
            }
        }
    }
    Ok(made)
}

/// Issues one program's compiles and link; no status is read.
fn start_program(
    raw: &RawGl,
    dialect: ShaderDialect,
    fragment: &str,
) -> Result<(glow::NativeShader, glow::NativeShader, glow::NativeProgram), GlError> {
    let vs = raw.shader_start(glow::VERTEX_SHADER, &pass_vertex(dialect))?;
    let fs = match raw.shader_start(glow::FRAGMENT_SHADER, fragment) {
        Ok(fs) => fs,
        Err(err) => {
            raw.shader_delete(vs);
            return Err(err);
        }
    };
    match raw.program_start(vs, fs) {
        Ok(program) => Ok((vs, fs, program)),
        Err(err) => {
            raw.shader_delete(vs);
            raw.shader_delete(fs);
            Err(err)
        }
    }
}

/// Reads a finished compile and link (may wait without parallel compile), frees the shaders,
/// and binds a linked program's blocks and samplers: `Globals` and `iChannel0` for Ghostty;
/// `Globals`, `TililixPane`, `TililixShader`, every Tililix sampler and the file's image
/// samplers (`IMAGE_UNITS`) when `tililix` holds the file's images. A failure keeps the
/// fragment log (the user's code), else the vertex or link log.
fn settle(
    raw: &RawGl,
    vs: glow::NativeShader,
    fs: glow::NativeShader,
    program: glow::NativeProgram,
    tililix: Option<&[ShaderImage]>,
) -> ProgramState {
    let failure = (!raw.program_linked(program)).then(|| {
        if !raw.shader_compiled(fs) {
            raw.shader_log(fs)
        } else if !raw.shader_compiled(vs) {
            format!("vertex shader: {}", raw.shader_log(vs))
        } else {
            raw.program_log(program)
        }
    });
    for shader in [vs, fs] {
        raw.program_detach(program, shader);
        raw.shader_delete(shader);
    }
    if let Some(log) = failure {
        raw.program_delete(program);
        return ProgramState::Failed(cap_log(&log));
    }
    raw.uniform_block_bind(program, "Globals", GLOBALS_BINDING);
    raw.use_program(Some(program));
    let pass_size = if let Some(images) = tililix {
        raw.uniform_block_bind(program, "TililixPane", TILILIX_PANE_BINDING);
        raw.uniform_block_bind(program, "TililixShader", TILILIX_SHADER_BINDING);
        let names = images.iter().map(ShaderImage::name).zip(IMAGE_UNITS);
        for (name, unit) in TILILIX_SAMPLERS.into_iter().chain(names) {
            raw.uniform_i32(raw.uniform_location(program, name).as_ref(), unit as i32);
        }
        raw.uniform_location(program, "tililixPassSize")
    } else {
        raw.uniform_i32(raw.uniform_location(program, "iChannel0").as_ref(), 0);
        None
    };
    raw.use_program(None);
    ProgramState::Linked(PassProgram { program, pass_size })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::shader::source::validate;

    /// A linked state around a made-up program name (never sent to GL).
    fn linked() -> ProgramState {
        ProgramState::Linked(PassProgram {
            program: glow::NativeProgram(NonZeroU32::new(7).expect("non-zero")),
            pass_size: None,
        })
    }

    fn failed(line: &str) -> ProgramState {
        ProgramState::Failed(vec![line.to_owned()])
    }

    /// The layout `validate` finds in `text` (a marked file).
    fn layout(text: &str) -> TililixLayout {
        *validate(text.as_bytes().to_vec())
            .expect("valid Tililix text")
            .tililix()
            .expect("marked")
    }

    #[test]
    fn logs_are_split_into_lines_without_blanks() {
        assert_eq!(
            cap_log("0:3(1): error: x\n\n0:4(2): error: y  \n"),
            vec!["0:3(1): error: x", "0:4(2): error: y"]
        );
    }

    #[test]
    fn logs_are_capped_at_8_kib_on_a_char_boundary() {
        let capped = cap_log(&format!("{}\nnext", "é".repeat(5_000)));
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].len(), MAX_LOG_BYTES);
        let many = cap_log(&"abcdefgh\n".repeat(2_000));
        assert_eq!(many.iter().map(String::len).sum::<usize>(), MAX_LOG_BYTES);
    }

    #[test]
    fn a_shader_is_ready_only_when_every_program_linked() {
        let ready = entry_status(None, [&linked(), &linked()], None);
        assert_eq!(ready, ShaderStatus::Ready);
        let waiting = entry_status(None, [&linked(), &ProgramState::Unstarted], None);
        assert_eq!(waiting, ShaderStatus::Compiling);
    }

    #[test]
    fn a_failing_program_fails_the_shader_with_its_log() {
        let status = entry_status(
            None,
            [&ProgramState::Unstarted, &failed("boom"), &linked()],
            None,
        );
        assert_eq!(
            status,
            ShaderStatus::Failed(ShaderFailure {
                kind: FailureKind::Compile,
                log: vec!["boom".to_owned()],
            })
        );
    }

    #[test]
    fn built_ins_fail_only_a_shader_whose_programs_linked() {
        let log = ["no composite".to_owned()];
        let linked_one = entry_status(None, [&linked()], Some(&log[..]));
        assert_eq!(
            linked_one,
            ShaderStatus::Failed(ShaderFailure {
                kind: FailureKind::Composite,
                log: log.to_vec(),
            })
        );
        let compiling = entry_status(None, [&ProgramState::Unstarted], Some(&log[..]));
        assert_eq!(compiling, ShaderStatus::Compiling);
    }

    #[test]
    fn a_refusal_wins_over_any_program_state() {
        let refusal = ShaderFailure {
            kind: FailureKind::NeedsFloatBuffers,
            log: vec![NEEDS_FLOAT_TARGETS.to_owned()],
        };
        assert_eq!(
            entry_status(Some(&refusal), [&linked()], None),
            ShaderStatus::Failed(refusal.clone())
        );
    }

    #[test]
    fn buffers_and_letter_moves_need_float_targets() {
        let plain = layout("#pragma tililix\nvec4 background(vec2 p, vec4 c) { return c; }\n");
        assert!(!needs_float(&plain));
        let buffered = layout(
            "#pragma tililix\n#pragma tililix buffer A size 2x2\n\
             vec4 bufferA(vec2 p) { return vec4(0.0); }\n\
             vec4 background(vec2 p, vec4 c) { return c; }\n",
        );
        assert!(needs_float(&buffered));
        let moving = layout("#pragma tililix\nvec2 moveLetter(ivec2 cell) { return vec2(0.0); }\n");
        assert!(needs_float(&moving));
    }
}
