//! Ghostty custom-shader programs on one GL context, shared by every pane: one program per
//! (source content, dialect), refcounted across chains; a chain is a source list.
//!
//! Compiles never run inside a frame. With `KHR_parallel_shader_compile` (or its ARB alias)
//! `request_chain` only starts them and `poll` reads `GL_COMPLETION_STATUS` before any status
//! query that could wait; without it `request_chain` compiles and links at once, so call it
//! from an idle. Owner thread; the context is current for every call taking `&Gl`. No `Drop`:
//! `release_chain` frees, `context_lost` forgets.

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
    Failed { file: usize, log: Vec<String> },
}

/// One linked pass program (`Globals` bound to binding 1, `iChannel0` to unit 0). A copyable
/// handle, valid while its chain lives on the current context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassProgram {
    program: glow::NativeProgram,
}

impl PassProgram {
    /// The GL program the pass loop binds.
    pub(crate) fn program(self) -> glow::NativeProgram {
        self.program
    }
}
