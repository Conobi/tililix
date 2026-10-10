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
    /// No GL object yet (requested while the context was lost): the next `poll` starts it.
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

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    fn linked() -> ProgramState {
        ProgramState::Linked(PassProgram {
            program: glow::NativeProgram(NonZeroU32::new(7).expect("non-zero")),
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
            aggregate([Some(&ProgramState::Unstarted), Some(&failed), Some(&linked())]),
            ChainStatus::Failed {
                file: 1,
                log: vec!["boom".to_owned()]
            }
        );
    }
}
