//! Ghostty custom-shader programs on one GL context, shared by every pane: one program per
//! (source content, dialect), refcounted across chains; a chain is a source list.
//!
//! Compiles never run inside a frame. With `KHR_parallel_shader_compile` (or its ARB alias)
//! `request_chain` only starts them and `poll` reads `GL_COMPLETION_STATUS` before any status
//! query that could wait; without it `request_chain` compiles and links at once, so call it
//! from an idle. Owner thread; the context is current for every call taking `&Gl`. No `Drop`:
//! `release_chain` frees, `context_lost` forgets.

use std::collections::{BTreeMap, HashMap};
use std::marker::PhantomData;
use std::sync::Arc;

use crate::ffi::epoxy_gl::RawGl;
use crate::gl::{Gl, GlCaps};
use crate::shader::dialect::{assemble_fragment, pass_vertex, select_dialect, ShaderDialect};
use crate::shader::source::ShaderSource;
use crate::shader::tililix::{TililixFunction, TililixLayout};
use crate::shader::uniforms::STD140_SIZE;
use crate::types::GlError;

/// Test seam: `Globals`'s data size and, per queried name, (offset, array stride).
#[cfg(feature = "test-egl")]
#[doc(hidden)]
pub type BlockLayout = (i32, Vec<Option<(i32, i32)>>);

/// Uniform-block binding point of `Globals` in every pass program.
pub(crate) const GLOBALS_BINDING: u32 = 1;
/// Most files one chain may list.
const MAX_PASSES: usize = 16;

/// Internal compile handle; identity, failure state and notices use the gtk side's chain key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChainId(u32);

impl ChainId {
    /// Any id, for unit tests of other modules.
    #[cfg(test)]
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

/// Where a chain's compiles stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainStatus {
    Compiling,
    Ready,
    /// `file` indexes the sources given to `request_chain`; `log` is the driver's raw info
    /// log in lines, at most 8 KiB (the caller maps it with the file name).
    Failed {
        file: usize,
        log: Vec<String>,
    },
}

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

/// A linked Tililix shader: its layout and one pass program per function it defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TililixProgram {
    layout: TililixLayout,
    /// Indexed by `TililixFunction as usize`.
    passes: [Option<PassProgram>; 9],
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
}

/// A ready shader's programs, as one step of a stack runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackProgram {
    Ghostty(PassProgram),
    Tililix(TililixProgram),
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

/// Longest driver log kept per failure, in bytes.
const MAX_LOG_BYTES: usize = 8 * 1024;

/// One program's compile state.
enum ProgramState {
    /// Compile and link issued; both shaders still attached.
    Pending {
        vs: glow::NativeShader,
        fs: glow::NativeShader,
        program: glow::NativeProgram,
    },
    Linked(PassProgram),
    /// The driver's log (or why GL refused to create an object), capped.
    Failed(Vec<String>),
    /// No GL object yet (requested while the context was lost). The next `poll` drops every
    /// entry and starts each live chain's programs from scratch, so this state never outlives
    /// it.
    Unstarted,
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

/// A chain's status from its passes' program states in order (None = no entry): the first
/// failure fails it (Ghostty's all-or-nothing), ready once every pass linked.
fn aggregate<'a>(states: impl IntoIterator<Item = Option<&'a ProgramState>>) -> ChainStatus {
    let mut ready = true;
    for (file, state) in states.into_iter().enumerate() {
        match state {
            Some(ProgramState::Failed(log)) => {
                return ChainStatus::Failed {
                    file,
                    log: log.clone(),
                }
            }
            Some(ProgramState::Linked(_)) => {}
            _ => ready = false,
        }
    }
    if ready {
        ChainStatus::Ready
    } else {
        ChainStatus::Compiling
    }
}

/// A program's identity: the source's SHA-256 and the dialect it compiled under.
type ProgramKey = ([u8; 32], ShaderDialect);

/// One program and the number of chain slots listing it.
struct ProgramEntry {
    refs: u32,
    state: ProgramState,
}

/// One source list and its users.
struct ChainEntry {
    shas: Vec<[u8; 32]>,
    /// Kept to recompile after a context loss.
    sources: Vec<Arc<ShaderSource>>,
    refs: u32,
    held: bool,
    /// Refused before any compile (no file, or more than `MAX_PASSES`).
    invalid: Option<Vec<String>>,
    /// The pass programs while ready; empty otherwise.
    ready: Vec<PassProgram>,
    /// The status `poll` last reported.
    reported: ChainStatus,
}

/// A 1×1 target, a stand-in `iChannel0` and a zeroed `Globals` buffer for warm-up draws; kept
/// for the context's life.
struct Warmup {
    framebuffer: glow::NativeFramebuffer,
    input: glow::NativeTexture,
    ubo: glow::NativeBuffer,
}

impl Warmup {
    /// The 1×1 target, input and zeroed buffer; nothing is left allocated on failure.
    fn new(raw: &RawGl) -> Result<Self, GlError> {
        let texture =
            raw.texture_new(glow::SRGB8_ALPHA8, glow::RGBA, (1, 1), glow::NEAREST, None)?;
        let framebuffer = match raw.framebuffer_for(texture) {
            Ok(framebuffer) => framebuffer,
            Err(err) => {
                raw.texture_delete(texture);
                return Err(err);
            }
        };
        let made = raw
            .texture_new(
                glow::RGBA8,
                glow::RGBA,
                (1, 1),
                glow::NEAREST,
                Some(&[0u8; 4][..]),
            )
            .and_then(|input| match raw.uniform_buffer_new(STD140_SIZE) {
                Ok(ubo) => Ok((input, ubo)),
                Err(err) => {
                    raw.texture_delete(input);
                    Err(err)
                }
            });
        match made {
            Ok((input, ubo)) => {
                raw.uniform_buffer_write(ubo, &[0u8; STD140_SIZE]);
                Ok(Self {
                    framebuffer,
                    input,
                    ubo,
                })
            }
            Err(err) => {
                raw.framebuffer_delete(framebuffer);
                raw.texture_delete(texture);
                Err(err)
            }
        }
    }
}

/// Programs keyed by (source SHA-256, dialect), refcounted across chains; chains keyed by their
/// source list. Owner thread; the context is current for every call taking `&Gl`.
pub struct ShaderLibrary {
    dialect: ShaderDialect,
    parallel: bool,
    /// `glMaxShaderCompilerThreads` was called on this context.
    threads_asked: bool,
    /// `context_lost` ran and no `poll` has restarted the chains yet.
    lost: bool,
    /// The composite program's build failure on this context (cached by `Gl`, never retried).
    composite_error: Option<Vec<String>>,
    programs: HashMap<ProgramKey, ProgramEntry>,
    chains: BTreeMap<u32, ChainEntry>,
    by_sources: HashMap<Vec<[u8; 32]>, ChainId>,
    next_id: u32,
    warmup: Option<Warmup>,
    to_warm: Vec<PassProgram>,
    _owner_thread: PhantomData<*const ()>,
}

impl ShaderLibrary {
    /// Picks the dialect and compile path from `caps`; holds no GL object yet.
    pub fn new(caps: &GlCaps) -> Self {
        Self {
            dialect: select_dialect(caps.api, caps.version, &caps.shader_extensions),
            parallel: caps.shader_extensions.parallel_compile,
            threads_asked: false,
            lost: false,
            composite_error: None,
            programs: HashMap::new(),
            chains: BTreeMap::new(),
            by_sources: HashMap::new(),
            next_id: 0,
            warmup: None,
            to_warm: Vec::new(),
            _owner_thread: PhantomData,
        }
    }

    /// Pre: 1 ≤ `sources.len()` ≤ 16 (otherwise the chain is `Failed` at once, nothing
    /// compiled). Starts the compiles: with parallel compile only issued, else compiled and
    /// linked here, so call it from an idle, never inside a frame. The same source list
    /// returns the same id and takes one more reference while that chain has not failed. A
    /// `Failed` one is never handed out again: the request gets a new chain whose failed
    /// programs compile again (a reload retries), while the old holders keep their id until
    /// they release it; a recompiled program they share moves their status too.
    pub fn request_chain(&mut self, gl: &Gl, sources: &[Arc<ShaderSource>]) -> ChainId {
        let shas: Vec<[u8; 32]> = sources.iter().map(|s| s.sha256()).collect();
        if let Some(&id) = self.by_sources.get(&shas) {
            if !matches!(self.status(id), ChainStatus::Failed { .. }) {
                if let Some(chain) = self.chains.get_mut(&id.0) {
                    chain.refs += 1;
                }
                return id;
            }
            self.by_sources.remove(&shas);
        }
        let id = ChainId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        let invalid = (!(1..=MAX_PASSES).contains(&sources.len())).then(|| {
            vec![format!(
                "a shader chain takes 1 to {MAX_PASSES} files, not {}",
                sources.len()
            )]
        });
        if invalid.is_none() {
            for source in sources {
                self.acquire_program(gl, source);
            }
        }
        self.by_sources.insert(shas.clone(), id);
        self.chains.insert(
            id.0,
            ChainEntry {
                shas,
                sources: sources.to_vec(),
                refs: 1,
                held: false,
                invalid,
                ready: Vec::new(),
                reported: ChainStatus::Compiling,
            },
        );
        self.check_composite(gl);
        self.refresh(id.0);
        id
    }

    /// Never blocks when parallel compile is available. Settles finished compiles, runs the
    /// 1×1 warm-up draw of newly linked programs, and returns the chains whose status moved
    /// since the last poll. After `context_lost`, first restarts every live chain on `gl`'s
    /// context (its caps pick the dialect again).
    pub fn poll(&mut self, gl: &Gl) -> Vec<(ChainId, ChainStatus)> {
        if self.lost {
            self.restart(gl);
        }
        let raw = gl.raw();
        let parallel = self.parallel;
        for entry in self.programs.values_mut() {
            let ProgramState::Pending { vs, fs, program } = entry.state else {
                continue;
            };
            if parallel
                && !(raw.shader_done(vs) && raw.shader_done(fs) && raw.program_done(program))
            {
                continue;
            }
            entry.state = settle(raw, vs, fs, program);
            if let ProgramState::Linked(pass) = &entry.state {
                self.to_warm.push(*pass);
            }
        }
        self.warm_up(gl);
        self.check_composite(gl);
        let ids: Vec<u32> = self.chains.keys().copied().collect();
        let mut changes = Vec::new();
        for id in ids {
            self.refresh(id);
            let status = self.status(ChainId(id));
            if let Some(chain) = self.chains.get_mut(&id) {
                if chain.reported != status {
                    chain.reported = status.clone();
                    changes.push((ChainId(id), status));
                }
            }
        }
        changes
    }

    /// `Failed` for an id no live chain has. A chain whose passes all linked is `Failed`
    /// (`file` 0, the composite's log) when the context cannot build the composite program
    /// that presents shaded frames.
    pub fn status(&self, chain: ChainId) -> ChainStatus {
        match (self.compiled_status(chain), &self.composite_error) {
            (ChainStatus::Ready, Some(log)) => ChainStatus::Failed {
                file: 0,
                log: log.clone(),
            },
            (status, _) => status,
        }
    }

    /// The chain's own passes linked but this context cannot build the composite program, so
    /// it is `Failed` until the context is recreated: no request or reload can fix it.
    pub fn composite_failed(&self, chain: ChainId) -> bool {
        self.composite_error.is_some() && self.compiled_status(chain) == ChainStatus::Ready
    }

    /// The chain's status from its own programs alone.
    fn compiled_status(&self, chain: ChainId) -> ChainStatus {
        let Some(entry) = self.chains.get(&chain.0) else {
            return ChainStatus::Failed {
                file: 0,
                log: vec!["unknown shader chain".to_owned()],
            };
        };
        if let Some(log) = &entry.invalid {
            return ChainStatus::Failed {
                file: 0,
                log: log.clone(),
            };
        }
        if entry.held || self.lost {
            return ChainStatus::Compiling;
        }
        aggregate(
            entry
                .shas
                .iter()
                .map(|sha| self.programs.get(&(*sha, self.dialect)).map(|p| &p.state)),
        )
    }

    /// Some only when `Ready`; one program per pass, in order.
    pub fn programs(&self, chain: ChainId) -> Option<&[PassProgram]> {
        self.chains
            .get(&chain.0)
            .filter(|c| !c.held && !c.ready.is_empty())
            .map(|c| c.ready.as_slice())
    }

    /// True while any chain waits for a compile or a restart (the caller keeps a poll tick).
    pub fn is_compiling(&self) -> bool {
        self.lost
            || self.chains.values().any(|c| c.held)
            || self.programs.values().any(|p| {
                matches!(
                    p.state,
                    ProgramState::Pending { .. } | ProgramState::Unstarted
                )
            })
    }

    /// Drops one reference; the last one deletes the chain's programs no other chain lists.
    pub fn release_chain(&mut self, gl: &Gl, chain: ChainId) {
        let Some(entry) = self.chains.get_mut(&chain.0) else {
            return;
        };
        entry.refs = entry.refs.saturating_sub(1);
        if entry.refs > 0 {
            return;
        }
        let Some(entry) = self.chains.remove(&chain.0) else {
            return;
        };
        // A failed chain's sources may map to a newer chain by now; that mapping stays.
        if self.by_sources.get(&entry.shas) == Some(&chain) {
            self.by_sources.remove(&entry.shas);
        }
        if entry.invalid.is_some() {
            return;
        }
        for sha in &entry.shas {
            self.release_program(gl, (*sha, self.dialect));
        }
    }

    /// The context is gone: forgets every GL handle without a GL call; chains keep their
    /// sources and ids and report `Compiling` until a `poll` on the new context restarts them.
    pub fn context_lost(&mut self) {
        self.programs.clear();
        self.composite_error = None;
        self.warmup = None;
        self.to_warm.clear();
        self.lost = true;
        for chain in self.chains.values_mut() {
            chain.ready.clear();
        }
    }

    /// Test seam: keeps `chain` reported as `Compiling` whatever the driver says.
    #[doc(hidden)]
    pub fn hold_compiling(&mut self, chain: ChainId, hold: bool) {
        if let Some(entry) = self.chains.get_mut(&chain.0) {
            entry.held = hold;
        }
        self.refresh(chain.0);
    }

    /// Test seam: programs holding a GL object (compiling or linked).
    #[doc(hidden)]
    pub fn live_programs(&self) -> usize {
        self.programs
            .values()
            .filter(|p| {
                matches!(
                    p.state,
                    ProgramState::Pending { .. } | ProgramState::Linked(_)
                )
            })
            .count()
    }

    /// Test seam: GL's view of `Globals` in `chain`'s first pass: its data size and, per name,
    /// (offset, array stride); None while the chain is not ready.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn block_layout(&self, gl: &Gl, chain: ChainId, names: &[&str]) -> Option<BlockLayout> {
        let pass = self.programs(chain)?.first()?;
        let raw = gl.raw();
        let size = raw.uniform_block_size(pass.program, "Globals")?;
        Some((size, raw.uniform_layout(pass.program, names)))
    }

    /// One more chain slot for `source`'s program, starting its compile when new or when it
    /// failed before (a failure is retried, never reused by a new chain).
    fn acquire_program(&mut self, gl: &Gl, source: &Arc<ShaderSource>) {
        let key = (source.sha256(), self.dialect);
        if let Some(entry) = self.programs.get_mut(&key) {
            entry.refs += 1;
            if !matches!(entry.state, ProgramState::Failed(_)) {
                return;
            }
            let state = if self.lost {
                ProgramState::Unstarted
            } else {
                self.start(gl, source)
            };
            if let Some(entry) = self.programs.get_mut(&key) {
                entry.state = state;
            }
            return;
        }
        let state = if self.lost {
            ProgramState::Unstarted
        } else {
            self.start(gl, source)
        };
        self.programs.insert(key, ProgramEntry { refs: 1, state });
    }

    /// Issues `source`'s compile and link; settles it at once without parallel compile.
    fn start(&mut self, gl: &Gl, source: &ShaderSource) -> ProgramState {
        let raw = gl.raw();
        if self.parallel && !self.threads_asked {
            raw.max_shader_compiler_threads(u32::MAX);
            self.threads_asked = true;
        }
        let state = match start_program(raw, self.dialect, source) {
            Ok((vs, fs, program)) if self.parallel => ProgramState::Pending { vs, fs, program },
            Ok((vs, fs, program)) => settle(raw, vs, fs, program),
            Err(err) => ProgramState::Failed(cap_log(&err.to_string())),
        };
        if let ProgramState::Linked(pass) = &state {
            self.to_warm.push(*pass);
        }
        state
    }

    /// One chain slot less for `key`; the last one deletes the program.
    fn release_program(&mut self, gl: &Gl, key: ProgramKey) {
        let Some(entry) = self.programs.get_mut(&key) else {
            return;
        };
        entry.refs = entry.refs.saturating_sub(1);
        if entry.refs > 0 {
            return;
        }
        let Some(entry) = self.programs.remove(&key) else {
            return;
        };
        let raw = gl.raw();
        match entry.state {
            ProgramState::Pending { vs, fs, program } => {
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
            ProgramState::Failed(_) | ProgramState::Unstarted => {}
        }
    }

    /// After a loss: the dialect and compile path of the new context, then every live chain's
    /// programs started again. The program table is rebuilt from scratch, refcounts included:
    /// entries added while the context was lost hold no GL object and are dropped, so a chain
    /// requested in that window counts once and compiles here like the others.
    fn restart(&mut self, gl: &Gl) {
        let caps = gl.caps();
        self.dialect = select_dialect(caps.api, caps.version, &caps.shader_extensions);
        self.parallel = caps.shader_extensions.parallel_compile;
        self.threads_asked = false;
        self.lost = false;
        self.programs.clear();
        let lists: Vec<Vec<Arc<ShaderSource>>> = self
            .chains
            .values()
            .filter(|c| c.invalid.is_none())
            .map(|c| c.sources.clone())
            .collect();
        for sources in &lists {
            for source in sources {
                self.acquire_program(gl, source);
            }
        }
    }

    /// Once any chain's passes all linked, makes sure the composite program exists (built
    /// here, outside any frame, on first need); a failure is kept and fails every ready chain.
    fn check_composite(&mut self, gl: &Gl) {
        if self.composite_error.is_some() {
            return;
        }
        let any_ready = self
            .chains
            .keys()
            .any(|&id| self.compiled_status(ChainId(id)) == ChainStatus::Ready);
        if any_ready {
            if let Err(err) = gl.composite_program() {
                self.composite_error = Some(cap_log(&err.to_string()));
            }
        }
    }

    /// Caches chain `id`'s pass programs while it is ready; clears them otherwise.
    fn refresh(&mut self, id: u32) {
        let ready = match self.status(ChainId(id)) {
            ChainStatus::Ready => self
                .chains
                .get(&id)
                .map(|c| {
                    c.shas
                        .iter()
                        .filter_map(|sha| match self.programs.get(&(*sha, self.dialect)) {
                            Some(ProgramEntry {
                                state: ProgramState::Linked(pass),
                                ..
                            }) => Some(*pass),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if let Some(chain) = self.chains.get_mut(&id) {
            chain.ready = ready;
        }
    }

    /// One 1×1 draw of each newly linked program, outside any frame, so a driver that defers
    /// backend compilation to the first draw does it now. Errors are logged and drained.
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
        raw.bind_uniform_buffer(GLOBALS_BINDING, Some(warmup.ubo));
        raw.bind_texture_unit(0, warmup.input);
        for pass in self.to_warm.drain(..) {
            raw.use_program(Some(pass.program));
            raw.draw_fullscreen_triangle();
        }
        raw.use_program(None);
        raw.bind_uniform_buffer(GLOBALS_BINDING, None);
        raw.bind_vertex_array(None);
        raw.bind_framebuffer(None);
        if let Err(err) = gl.check_error() {
            log::debug!("shader warm-up: {err}");
        }
    }
}

/// Issues one pass's compiles and link; no status is read.
fn start_program(
    raw: &RawGl,
    dialect: ShaderDialect,
    source: &ShaderSource,
) -> Result<(glow::NativeShader, glow::NativeShader, glow::NativeProgram), GlError> {
    let vs = raw.shader_start(glow::VERTEX_SHADER, &pass_vertex(dialect))?;
    let fs = match raw.shader_start(glow::FRAGMENT_SHADER, &assemble_fragment(dialect, source)) {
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
/// binds `Globals` and `iChannel0` of a linked program; a failure keeps the fragment log (the
/// user's code), else the vertex or link log.
fn settle(
    raw: &RawGl,
    vs: glow::NativeShader,
    fs: glow::NativeShader,
    program: glow::NativeProgram,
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
    raw.uniform_i32(raw.uniform_location(program, "iChannel0").as_ref(), 0);
    raw.use_program(None);
    ProgramState::Linked(PassProgram {
        program,
        pass_size: None,
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    /// A linked state around a made-up program name (never sent to GL).
    fn linked() -> ProgramState {
        ProgramState::Linked(PassProgram {
            program: glow::NativeProgram(NonZeroU32::new(7).expect("non-zero")),
            pass_size: None,
        })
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
    fn a_chain_is_ready_only_when_every_pass_linked() {
        assert_eq!(
            aggregate([Some(&linked()), Some(&linked())]),
            ChainStatus::Ready
        );
        assert_eq!(
            aggregate([Some(&linked()), Some(&ProgramState::Unstarted)]),
            ChainStatus::Compiling
        );
        assert_eq!(aggregate([Some(&linked()), None]), ChainStatus::Compiling);
    }

    #[test]
    fn the_first_failing_pass_fails_the_chain() {
        let failed = ProgramState::Failed(vec!["boom".to_owned()]);
        assert_eq!(
            aggregate([
                Some(&ProgramState::Unstarted),
                Some(&failed),
                Some(&linked())
            ]),
            ChainStatus::Failed {
                file: 1,
                log: vec!["boom".to_owned()]
            }
        );
    }
}
