//! GL side: loader, capabilities, programs, buffers, targets, textures and the per-frame
//! painter. Every glow call goes through `ffi.rs`. Owner thread; the context must be current.

pub mod buffers;
pub mod instances;
pub mod paint;
pub mod targets;
pub mod textures;

mod program;
mod timer;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

use crate::ffi::epoxy_gl::{self, Epoxy, RawGl};
use crate::shader::dialect::ShaderExtensions;
use crate::shader::stack::{CompositeProgram, StackPrograms};
use crate::types::{AtlasFormat, AtlasView, FenceHandle, GlError, GridId};

/// The dialect of the context; picks the shaders' `#version` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlApi {
    Gl33Core,
    Gles30,
}

/// What the probe found on the context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlCaps {
    pub api: GlApi,
    pub version: (u32, u32),
    pub max_texture_size: u32,
    /// GL 3.3 core always; GLES only with EXT_disjoint_timer_query.
    pub timer_query: bool,
    pub reset_status: bool,
    pub vendor: String,
    pub renderer: String,
    /// Extensions that pick the custom-shader dialect and compile path.
    pub shader_extensions: ShaderExtensions,
    /// Float colour targets (`RGBA16F`, `RGBA32F`, `RG32F`) are renderable: desktop GL always;
    /// GLES 3.2, or GLES with `GL_EXT_color_buffer_float`. Buffers and letter moves need them.
    pub float_targets: bool,
    /// 32-bit float textures filter linearly: desktop GL always; GLES with
    /// `GL_OES_texture_float_linear`. Without it 32-bit buffers are read with nearest filtering.
    pub float32_linear: bool,
}

impl GlCaps {
    /// llvmpipe / softpipe / swrast: CPU thresholds are printed, not gated.
    pub fn is_software(&self) -> bool {
        let renderer = self.renderer.to_ascii_lowercase();
        ["llvmpipe", "softpipe", "swrast"]
            .iter()
            .any(|name| renderer.contains(name))
    }
}

/// Robustness status; `Lost` after a context reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetStatus {
    Ok,
    Lost,
}

/// The app-wide GL state: function table, caps, programs, unit geometry and the shared atlas
/// textures (one pair per GridId). The context must be current for every call. !Send.
/// Dropping it makes no GL call: its objects live as long as the context.
pub struct Gl {
    raw: RawGl,
    caps: GlCaps,
    programs: program::Programs,
    vao: glow::NativeVertexArray,
    dummy_r8: glow::NativeTexture,
    dummy_rgba: glow::NativeTexture,
    atlases: RefCell<HashMap<GridId, textures::AtlasPair>>,
    timer: RefCell<timer::Timer>,
    /// The composite program's build outcome, cached either way; dies with the context, as the
    /// `Gl` does.
    composite: RefCell<CompositeSlot>,
    /// The stack programs' build outcome, cached like the composite's.
    stack: RefCell<StackSlot>,
    /// Shader buffer allocations fail as `GL_OUT_OF_MEMORY` would (test seam).
    #[cfg(feature = "test-egl")]
    float_refused: std::cell::Cell<bool>,
    /// Shaded-frame composites left to fail (test seam).
    #[cfg(feature = "test-egl")]
    composite_failures: std::cell::Cell<u32>,
    /// Composite builds started (test seam).
    #[cfg(feature = "test-egl")]
    composite_attempts: std::cell::Cell<u32>,
    /// The next composite build is refused (test seam).
    #[cfg(feature = "test-egl")]
    composite_broken: std::cell::Cell<bool>,
    /// Frames run no timer query (test seam).
    #[cfg(feature = "test-egl")]
    timer_refused: std::cell::Cell<bool>,
}

/// The stack programs' build state on this context.
enum StackSlot {
    Unbuilt,
    Built(StackPrograms),
    /// The driver's log; kept so no frame retries a build that failed.
    Failed(String),
}

/// Where the composite program stands on this context.
enum CompositeSlot {
    Unbuilt,
    Built(CompositeProgram),
    /// The build failed; the message is returned again and the build is never retried.
    Failed(String),
}

impl Gl {
    /// Symbols through libepoxy (libloading); Load / MissingSymbol / Version on failure.
    pub fn load(api: GlApi) -> Result<Gl, GlError> {
        let epoxy = Epoxy::open()?;
        let (mut raw, version) = Self::open(api, &mut |name: &str| epoxy.proc_address(name))?;
        raw.keep_library(epoxy);
        Self::build(api, raw, version)
    }

    /// `load` with the entry points of `lookup`, which must return the named entry point of
    /// the current context, or null: the shader worker's `eglGetProcAddress`, test harnesses.
    pub fn load_with(
        api: GlApi,
        lookup: &mut dyn FnMut(&str) -> *const c_void,
    ) -> Result<Gl, GlError> {
        let (raw, version) = Self::open(api, lookup)?;
        Self::build(api, raw, version)
    }

    /// Symbols, then the version gate, then glow's table: nothing else is called before the gate.
    fn open(
        api: GlApi,
        lookup: &mut dyn FnMut(&str) -> *const c_void,
    ) -> Result<(RawGl, (u32, u32)), GlError> {
        epoxy_gl::check_symbols(lookup, epoxy_gl::REQUIRED_SYMBOLS)?;
        let text = epoxy_gl::version_string(lookup).ok_or_else(|| {
            GlError::Other(
                "glGetString(GL_VERSION) returned nothing: no current GL context".to_owned(),
            )
        })?;
        let version = check_version(api, &text)?;
        let mut raw = RawGl::new(lookup);
        let reset = reset_status_symbol(api, version, raw.extensions());
        if let Some(name) = reset {
            raw.load_reset_status(lookup, name);
        }
        raw.load_parallel_compile(lookup);
        Ok((raw, version))
    }

    /// Probes capabilities, then builds the programs, the shared vertex array and the 1×1
    /// transparent stand-ins bound for a grid whose atlases were never synced.
    fn build(api: GlApi, raw: RawGl, version: (u32, u32)) -> Result<Gl, GlError> {
        let (float_targets, float32_linear) = float_caps(api, version, raw.extensions());
        let caps = GlCaps {
            api,
            version,
            max_texture_size: u32::try_from(raw.integer(glow::MAX_TEXTURE_SIZE)).unwrap_or(0),
            timer_query: match api {
                GlApi::Gl33Core => true,
                GlApi::Gles30 => raw.extensions().contains("GL_EXT_disjoint_timer_query"),
            },
            reset_status: raw.has_reset_status(),
            vendor: raw.string(glow::VENDOR),
            renderer: raw.string(glow::RENDERER),
            shader_extensions: shader_extensions(api, raw.extensions(), raw.has_parallel_compile()),
            float_targets,
            float32_linear,
        };
        let programs = program::Programs::build(&raw, api)?;
        let vao = raw.vertex_array_new()?;
        let dummy_r8 =
            raw.texture_new(glow::R8, glow::RED, (1, 1), glow::NEAREST, Some(&[0u8][..]))?;
        let dummy_rgba = raw.texture_new(
            glow::RGBA8,
            glow::RGBA,
            (1, 1),
            glow::NEAREST,
            Some(&[0u8; 4][..]),
        )?;
        let gl = Gl {
            raw,
            caps,
            programs,
            vao,
            dummy_r8,
            dummy_rgba,
            atlases: RefCell::new(HashMap::new()),
            timer: RefCell::new(timer::Timer::default()),
            composite: RefCell::new(CompositeSlot::Unbuilt),
            stack: RefCell::new(StackSlot::Unbuilt),
            #[cfg(feature = "test-egl")]
            float_refused: std::cell::Cell::new(false),
            #[cfg(feature = "test-egl")]
            composite_failures: std::cell::Cell::new(0),
            #[cfg(feature = "test-egl")]
            composite_attempts: std::cell::Cell::new(0),
            #[cfg(feature = "test-egl")]
            composite_broken: std::cell::Cell::new(false),
            #[cfg(feature = "test-egl")]
            timer_refused: std::cell::Cell::new(false),
        };
        gl.check_error()?;
        Ok(gl)
    }

    /// What the probe found at load time.
    pub fn caps(&self) -> &GlCaps {
        &self.caps
    }

    /// First pending GL error (the remaining flags are drained); `GL_CONTEXT_LOST` is `ContextLost`.
    pub fn check_error(&self) -> Result<(), GlError> {
        let first = self.raw.error();
        for _ in 0..8 {
            if self.raw.error() == glow::NO_ERROR {
                break;
            }
        }
        match first {
            glow::NO_ERROR => Ok(()),
            glow::CONTEXT_LOST => Err(GlError::ContextLost),
            code => Err(GlError::Code(code)),
        }
    }

    /// `Lost` after a GPU reset; always `Ok` when the context has no robustness entry point.
    pub fn reset_status(&self) -> ResetStatus {
        match self.raw.reset_status() {
            None | Some(glow::NO_ERROR) => ResetStatus::Ok,
            Some(_) => ResetStatus::Lost,
        }
    }

    /// Uploads dirty rects with texSubImage2D; everything when it holds no texture for `grid`
    /// or `view.side`/`view.epoch` changed. Returns uploaded bytes. A malformed view (buffer
    /// length, side above `GL_MAX_TEXTURE_SIZE`, rect outside the atlas) is an error before any
    /// GL call.
    pub fn sync_atlas(&self, grid: GridId, view: &AtlasView<'_>) -> Result<u64, GlError> {
        let mut atlases = self.atlases.borrow_mut();
        let pair = atlases.entry(grid).or_default();
        let slot = match view.format {
            AtlasFormat::R8 => &mut pair.r8,
            AtlasFormat::Rgba8 => &mut pair.rgba,
        };
        textures::sync_atlas_texture(&self.raw, self.caps.max_texture_size, slot, view)
    }

    /// Deletes both atlas textures of `grid` (registry entry dropped); a later sync uploads in full.
    pub fn drop_atlas(&self, grid: GridId) {
        if let Some(pair) = self.atlases.borrow_mut().remove(&grid) {
            pair.delete(&self.raw);
        }
    }

    /// Deletes a fence GDK no longer needs (consumes the handle).
    pub fn delete_fence(&self, fence: FenceHandle) {
        self.raw.delete_fence(fence.raw());
    }

    /// Test seam: makes a context sharing this one (current here) as the shader worker does,
    /// loads a `Gl` on it on another thread and returns that `Gl`'s renderer.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn probe_shared_context(&self) -> Result<String, GlError> {
        let context = crate::ffi::share_current(&self.caps, &self.raw)?;
        let api = self.caps.api;
        std::thread::spawn(move || {
            context.run(|lookup| Gl::load_with(api, lookup).map(|gl| gl.caps().renderer.clone()))
        })
        .join()
        .map_err(|_| GlError::Other("the probe thread panicked".to_owned()))??
    }

    /// The function table, for the other `gl` modules and the test harness.
    pub(crate) fn raw(&self) -> &RawGl {
        &self.raw
    }

    /// The four programs.
    pub(crate) fn programs(&self) -> &program::Programs {
        &self.programs
    }

    /// The vertex array every draw binds.
    pub(crate) fn vao(&self) -> glow::NativeVertexArray {
        self.vao
    }

    /// (R8, RGBA) textures of `grid`; 1×1 transparent stand-ins before its first sync.
    pub(crate) fn atlas_textures(
        &self,
        grid: GridId,
    ) -> (glow::NativeTexture, glow::NativeTexture) {
        let atlases = self.atlases.borrow();
        let pair = atlases.get(&grid);
        let r8 = pair
            .and_then(|p| p.r8.as_ref())
            .map_or(self.dummy_r8, |t| t.texture());
        let rgba = pair
            .and_then(|p| p.rgba.as_ref())
            .map_or(self.dummy_rgba, |t| t.texture());
        (r8, rgba)
    }

    /// Whether frames run timer queries: the context has them and no test refused them.
    fn timing(&self) -> bool {
        #[cfg(feature = "test-egl")]
        {
            if self.timer_refused.get() {
                return false;
            }
        }
        self.caps.timer_query
    }

    /// Starts GPU timing of a frame: one query per frame, opened by the renderer around all of
    /// it; the previous frame's time, None without timer queries.
    pub(crate) fn timer_begin(&self) -> Option<u64> {
        if !self.timing() {
            return None;
        }
        self.timer.borrow_mut().begin(&self.raw, self.caps.api)
    }

    /// Ends GPU timing of the frame `timer_begin` started.
    pub(crate) fn timer_end(&self) {
        if self.timing() {
            self.timer.borrow_mut().end(&self.raw);
        }
    }

    /// The composite program of shaded frames, built on first use; the outcome is kept for the
    /// context's life, a failure included, so a refused build is never retried (and never
    /// blocks a later frame). The shader library asks for it when a chain turns ready, outside
    /// any frame.
    pub(crate) fn composite_program(&self) -> Result<CompositeProgram, GlError> {
        let mut slot = self.composite.borrow_mut();
        match &*slot {
            CompositeSlot::Built(program) => return Ok(*program),
            CompositeSlot::Failed(message) => return Err(GlError::Shader(message.clone())),
            CompositeSlot::Unbuilt => {}
        }
        match self.build_composite() {
            Ok(program) => {
                *slot = CompositeSlot::Built(program);
                Ok(program)
            }
            Err(err) => {
                let message = match err {
                    GlError::Shader(log) => log,
                    other => format!("composite program, {other}"),
                };
                log::warn!("custom shader composite program: {message}");
                *slot = CompositeSlot::Failed(message.clone());
                Err(GlError::Shader(message))
            }
        }
    }

    /// One build of the composite program.
    fn build_composite(&self) -> Result<CompositeProgram, GlError> {
        #[cfg(feature = "test-egl")]
        {
            self.composite_attempts
                .set(self.composite_attempts.get().saturating_add(1));
            if self.composite_broken.get() {
                return Err(GlError::Shader(
                    "composite program, refused by a test".to_owned(),
                ));
            }
        }
        CompositeProgram::build(&self.raw, self.caps.api)
    }

    /// The built-in stack programs, built on first need and cached for the context's life, a
    /// failure included (never retried until the context is recreated).
    pub(crate) fn stack_programs(&self) -> Result<StackPrograms, GlError> {
        let mut slot = self.stack.borrow_mut();
        match &*slot {
            StackSlot::Built(programs) => return Ok(*programs),
            StackSlot::Failed(message) => return Err(GlError::Shader(message.clone())),
            StackSlot::Unbuilt => {}
        }
        match StackPrograms::build(&self.raw, self.caps.api) {
            Ok(programs) => {
                *slot = StackSlot::Built(programs);
                Ok(programs)
            }
            Err(err) => {
                let message = match err {
                    GlError::Shader(log) => log,
                    other => format!("stack programs, {other}"),
                };
                log::warn!("custom shader stack programs: {message}");
                *slot = StackSlot::Failed(message.clone());
                Err(GlError::Shader(message))
            }
        }
    }

    /// The 1×1 transparent texture bound where a shader may sample nothing.
    pub(crate) fn blank_texture(&self) -> glow::NativeTexture {
        self.dummy_rgba
    }

    /// Test seam: while on, shader buffer allocations fail as `GL_OUT_OF_MEMORY` would.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn refuse_float_textures(&self, refuse: bool) {
        self.float_refused.set(refuse);
    }

    /// Whether `refuse_float_textures` is on.
    #[cfg(feature = "test-egl")]
    pub(crate) fn float_textures_refused(&self) -> bool {
        self.float_refused.get()
    }

    /// Test seam: the next `count` composites of shaded frames fail with a GL error after every
    /// shader step ran, a failure no step can be blamed for.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn fail_composites(&self, count: u32) {
        self.composite_failures.set(count);
    }

    /// Consumes one failure armed by `fail_composites`.
    #[cfg(feature = "test-egl")]
    pub(crate) fn take_composite_failure(&self) -> bool {
        let left = self.composite_failures.get();
        self.composite_failures.set(left.saturating_sub(1));
        left > 0
    }

    /// Test seam: forgets the composite program (its GL object stays alive with the context)
    /// and makes the next build fail.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn break_composite(&self) {
        self.composite_broken.set(true);
        *self.composite.borrow_mut() = CompositeSlot::Unbuilt;
    }

    /// Test seam: forgets the stack programs (their GL objects stay alive with the context)
    /// and makes the next build fail.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn break_stack_programs(&self) {
        *self.stack.borrow_mut() =
            StackSlot::Failed("stack programs, refused by a test".to_owned());
    }

    /// Test seam: composite builds started on this context.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn composite_attempts(&self) -> u32 {
        self.composite_attempts.get()
    }

    /// Test seam: frames run no timer query while `refuse` holds, as on GLES without
    /// EXT_disjoint_timer_query. Set it before the first frame: a query already begun stays
    /// open.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn refuse_timer_queries(&self, refuse: bool) {
        self.timer_refused.set(refuse);
    }

    /// Test seam: timer queries begun on this context so far.
    #[cfg(feature = "test-egl")]
    #[doc(hidden)]
    pub fn timer_queries_begun(&self) -> u32 {
        self.timer.borrow().begun
    }
}

/// `#version 330 core` or `#version 300 es` + precision lines, prepended to every source.
pub fn shader_prefix(api: GlApi) -> &'static str {
    match api {
        GlApi::Gl33Core => "#version 330 core\n",
        GlApi::Gles30 => {
            "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n"
        }
    }
}

/// (API, major, minor) of a `GL_VERSION` string ("OpenGL ES 3.2 Mesa …", "4.6 (Core Profile) …");
/// None when the text is not one.
fn parse_version(text: &str) -> Option<(GlApi, u32, u32)> {
    let (api, rest) = match text.strip_prefix("OpenGL ES ") {
        Some(rest) => (GlApi::Gles30, rest),
        None => (GlApi::Gl33Core, text),
    };
    let number = rest.split_whitespace().next()?;
    let mut parts = number.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((api, major, minor))
}

/// The context's version when it speaks `want` at GL 3.3 / GLES 3.0 or above; otherwise
/// `Version` carrying the driver's text for the user-facing message.
fn check_version(want: GlApi, text: &str) -> Result<(u32, u32), GlError> {
    let minimum = match want {
        GlApi::Gl33Core => (3, 3),
        GlApi::Gles30 => (3, 0),
    };
    match parse_version(text) {
        Some((api, major, minor)) if api == want && (major, minor) >= minimum => Ok((major, minor)),
        _ => Err(GlError::Version {
            found: text.to_owned(),
        }),
    }
}

/// The `glGetGraphicsResetStatus` variant the context exposes: core from GL 4.5 / GLES 3.2 (and
/// desktop KHR_robustness), else the ARB / KHR / EXT extension name; None without one.
fn reset_status_symbol(
    api: GlApi,
    version: (u32, u32),
    extensions: &HashSet<String>,
) -> Option<&'static str> {
    let has = |name: &str| extensions.contains(name);
    match api {
        GlApi::Gl33Core if version >= (4, 5) || has("GL_KHR_robustness") => {
            Some("glGetGraphicsResetStatus")
        }
        GlApi::Gl33Core if has("GL_ARB_robustness") => Some("glGetGraphicsResetStatusARB"),
        GlApi::Gles30 if version >= (3, 2) => Some("glGetGraphicsResetStatus"),
        GlApi::Gles30 if has("GL_KHR_robustness") => Some("glGetGraphicsResetStatusKHR"),
        GlApi::Gles30 if has("GL_EXT_robustness") => Some("glGetGraphicsResetStatusEXT"),
        _ => None,
    }
}

/// The custom-shader extensions of a context: 420pack on desktop GL, implicit conversions on
/// GLES, parallel compile on either when listed and its entry point resolved.
fn shader_extensions(
    api: GlApi,
    extensions: &HashSet<String>,
    parallel_entry: bool,
) -> ShaderExtensions {
    let has = |name: &str| extensions.contains(name);
    ShaderExtensions {
        pack420: api == GlApi::Gl33Core && has("GL_ARB_shading_language_420pack"),
        implicit_conversions: api == GlApi::Gles30 && has("GL_EXT_shader_implicit_conversions"),
        parallel_compile: parallel_entry
            && (has("GL_KHR_parallel_shader_compile") || has("GL_ARB_parallel_shader_compile")),
    }
}

/// (`float_targets`, `float32_linear`) of a context speaking `api` at `version`.
fn float_caps(api: GlApi, version: (u32, u32), extensions: &HashSet<String>) -> (bool, bool) {
    match api {
        GlApi::Gl33Core => (true, true),
        GlApi::Gles30 => (
            version >= (3, 2) || extensions.contains("GL_EXT_color_buffer_float"),
            extensions.contains("GL_OES_texture_float_linear"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        check_version, float_caps, parse_version, reset_status_symbol, shader_extensions,
        shader_prefix, GlApi, GlCaps,
    };
    use crate::shader::dialect::ShaderExtensions;
    use crate::types::GlError;

    fn caps_with_renderer(renderer: &str) -> GlCaps {
        GlCaps {
            api: GlApi::Gles30,
            version: (3, 2),
            max_texture_size: 16384,
            timer_query: false,
            reset_status: false,
            vendor: "Mesa".to_owned(),
            renderer: renderer.to_owned(),
            shader_extensions: ShaderExtensions::default(),
            float_targets: true,
            float32_linear: false,
        }
    }

    #[test]
    fn float_caps_follow_the_api_the_version_and_the_extensions() {
        let ext =
            |names: &[&str]| -> HashSet<String> { names.iter().map(|n| (*n).to_owned()).collect() };
        let none = ext(&[]);
        assert_eq!(float_caps(GlApi::Gl33Core, (3, 3), &none), (true, true));
        assert_eq!(float_caps(GlApi::Gles30, (3, 0), &none), (false, false));
        assert_eq!(float_caps(GlApi::Gles30, (3, 2), &none), (true, false));
        assert_eq!(
            float_caps(GlApi::Gles30, (3, 0), &ext(&["GL_EXT_color_buffer_float"])),
            (true, false)
        );
        assert_eq!(
            float_caps(
                GlApi::Gles30,
                (3, 1),
                &ext(&["GL_OES_texture_float_linear"])
            ),
            (false, true)
        );
    }

    #[test]
    fn parses_desktop_and_es_version_strings() {
        assert_eq!(
            parse_version("4.6 (Core Profile) Mesa 26.2.2"),
            Some((GlApi::Gl33Core, 4, 6))
        );
        assert_eq!(
            parse_version("3.3.0 NVIDIA 550.120"),
            Some((GlApi::Gl33Core, 3, 3))
        );
        assert_eq!(
            parse_version("OpenGL ES 3.2 Mesa 26.2.2"),
            Some((GlApi::Gles30, 3, 2))
        );
        assert_eq!(parse_version("OpenGL ES-CM 1.1"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn version_gate_needs_the_api_and_its_minimum() {
        assert_eq!(
            check_version(GlApi::Gl33Core, "3.3 (Core Profile) Fake").ok(),
            Some((3, 3))
        );
        assert_eq!(
            check_version(GlApi::Gles30, "OpenGL ES 3.0 Fake").ok(),
            Some((3, 0))
        );
        for (api, text) in [
            (GlApi::Gl33Core, "3.2 (Core Profile) Fake"),
            (GlApi::Gles30, "OpenGL ES 2.0 Fake"),
            (GlApi::Gl33Core, "OpenGL ES 3.2 Mesa"),
            (GlApi::Gles30, "4.6 (Core Profile) Mesa"),
            (GlApi::Gles30, "garbage"),
        ] {
            match check_version(api, text) {
                Err(GlError::Version { found }) => assert_eq!(found, text),
                other => panic!("{api:?} {text}: {other:?}"),
            }
        }
    }

    #[test]
    fn version_error_names_what_was_found() {
        let err = GlError::Version {
            found: "OpenGL ES 2.0 Fake".to_owned(),
        };
        assert_eq!(
            err.to_string(),
            "needs OpenGL 3.3 or OpenGL ES 3.0, found OpenGL ES 2.0 Fake"
        );
    }

    #[test]
    fn shader_prefix_per_api() {
        assert_eq!(shader_prefix(GlApi::Gl33Core), "#version 330 core\n");
        assert_eq!(
            shader_prefix(GlApi::Gles30),
            "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n"
        );
    }

    #[test]
    fn software_renderers_are_recognised() {
        assert!(caps_with_renderer("llvmpipe (LLVM 22.1.8, 256 bits)").is_software());
        assert!(caps_with_renderer("softpipe").is_software());
        assert!(caps_with_renderer("Mesa X11 swrast").is_software());
        assert!(!caps_with_renderer("Mesa Intel(R) Iris(R) Xe Graphics (TGL GT2)").is_software());
        assert!(!caps_with_renderer("NVIDIA GeForce RTX 4070/PCIe/SSE2").is_software());
    }

    #[test]
    fn shader_extensions_follow_the_api_and_the_entry_point() {
        let ext = |names: &[&str]| {
            names
                .iter()
                .map(|n| (*n).to_owned())
                .collect::<HashSet<_>>()
        };
        let all = ext(&[
            "GL_ARB_shading_language_420pack",
            "GL_EXT_shader_implicit_conversions",
            "GL_KHR_parallel_shader_compile",
        ]);
        assert_eq!(
            shader_extensions(GlApi::Gl33Core, &all, true),
            ShaderExtensions {
                pack420: true,
                implicit_conversions: false,
                parallel_compile: true
            }
        );
        assert_eq!(
            shader_extensions(GlApi::Gles30, &all, true),
            ShaderExtensions {
                pack420: false,
                implicit_conversions: true,
                parallel_compile: true
            }
        );
        assert!(
            !shader_extensions(GlApi::Gl33Core, &all, false).parallel_compile,
            "listed but no entry point"
        );
        assert!(
            shader_extensions(
                GlApi::Gl33Core,
                &ext(&["GL_ARB_parallel_shader_compile"]),
                true
            )
            .parallel_compile
        );
        assert_eq!(
            shader_extensions(GlApi::Gles30, &HashSet::new(), true),
            ShaderExtensions::default()
        );
    }

    #[test]
    fn reset_status_entry_point_follows_version_then_extensions() {
        let none = HashSet::new();
        let ext = |name: &str| HashSet::from([name.to_owned()]);
        assert_eq!(
            reset_status_symbol(GlApi::Gl33Core, (4, 6), &none),
            Some("glGetGraphicsResetStatus")
        );
        assert_eq!(
            reset_status_symbol(GlApi::Gl33Core, (3, 3), &ext("GL_KHR_robustness")),
            Some("glGetGraphicsResetStatus")
        );
        assert_eq!(
            reset_status_symbol(GlApi::Gl33Core, (3, 3), &ext("GL_ARB_robustness")),
            Some("glGetGraphicsResetStatusARB")
        );
        assert_eq!(reset_status_symbol(GlApi::Gl33Core, (3, 3), &none), None);
        assert_eq!(
            reset_status_symbol(GlApi::Gles30, (3, 2), &none),
            Some("glGetGraphicsResetStatus")
        );
        assert_eq!(
            reset_status_symbol(GlApi::Gles30, (3, 0), &ext("GL_KHR_robustness")),
            Some("glGetGraphicsResetStatusKHR")
        );
        assert_eq!(
            reset_status_symbol(GlApi::Gles30, (3, 0), &ext("GL_EXT_robustness")),
            Some("glGetGraphicsResetStatusEXT")
        );
        assert_eq!(reset_status_symbol(GlApi::Gles30, (3, 0), &none), None);
    }
}

#[cfg(all(test, feature = "test-egl"))]
mod drop_tests {
    use super::*;
    use crate::testing::{apis_under_test, Driver, EglHarness};

    /// A second table on the same context, dropped while the harness's table stays current:
    /// its objects must survive, as the objects of a replaced table do after a rebuild.
    #[test]
    fn dropping_a_gl_deletes_no_gl_object() {
        for api in apis_under_test() {
            let harness = EglHarness::new(api, Driver::Software).expect("surfaceless EGL");
            let extra = Gl::load(api).expect("a second table on the same context");
            let (dummy_r8, dummy_rgba) = (extra.dummy_r8, extra.dummy_rgba);
            drop(extra);
            let raw = &harness.gl().raw;
            assert!(
                raw.is_texture(dummy_r8),
                "{api:?}: dropping a Gl deleted a texture"
            );
            assert!(
                raw.is_texture(dummy_rgba),
                "{api:?}: dropping a Gl deleted a texture"
            );
            assert_eq!(raw.error(), glow::NO_ERROR, "{api:?}");
        }
    }
}
