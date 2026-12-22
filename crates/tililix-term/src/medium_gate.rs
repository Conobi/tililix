//! Whether a pane may let programs name local files.
//!
//! File media follow the rules Kitty and Ghostty use: the setting is off by default, the file rules
//! of `medium_file` decide what may be read, and nothing here inspects what runs on the terminal.
//! A remote program can at most make one of the user's own images appear on the user's own screen.
//! The one structural refusal is a sandbox: inside a Flatpak, and for a pane owned by the host
//! agent, file media are off. The decision is pushed to the engine as its `FileMediums` switch.

use std::path::Path;

use tililix_engine::graphics::request::FileMediums;
use tililix_pty::PtyProcess;

/// Where the pane's process lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKind {
    /// Forked by this process.
    Local,
    /// Owned by the Flatpak host agent.
    Agent,
}

/// Everything the decision reads.
#[derive(Clone, Copy, Debug)]
pub struct GateInputs {
    /// The profile's `kitty_file_mediums`.
    pub setting: bool,
    /// Local or agent pane.
    pub pane: PaneKind,
    /// Running inside a Flatpak sandbox (`/.flatpak-info` exists).
    pub sandboxed: bool,
}

/// The decision, kept pure so every input is tested without a process.
pub struct MediumGate;

impl MediumGate {
    /// `On` only when the setting is on, the pane is a local process, and the app is not sandboxed.
    pub fn decide(inputs: &GateInputs) -> FileMediums {
        if inputs.setting && inputs.pane == PaneKind::Local && !inputs.sandboxed {
            FileMediums::On
        } else {
            FileMediums::Off
        }
    }
}

/// Reads the gate's inputs for `process`.
pub fn gather(process: &PtyProcess, setting: bool) -> GateInputs {
    GateInputs {
        setting,
        pane: match process {
            PtyProcess::Local(_) => PaneKind::Local,
            PtyProcess::Agent(_) => PaneKind::Agent,
        },
        sandboxed: Path::new("/.flatpak-info").exists(),
    }
}
