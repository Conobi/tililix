//! What the host lets programs do with the clipboard.

/// Whether a program may read the clipboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadPolicy {
    /// Every read is answered with an empty OSC 52 reply.
    #[default]
    Deny,
    /// A read becomes a request the host answers after asking the user.
    Ask,
}

/// The live clipboard switches of one pane (`HostLive`); the single definition.
///
/// The default denies everything: clipboard access is opt-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardPolicy {
    /// Whether writes reach the host; a denied OSC 52 or 1337 write is skipped at its first
    /// payload byte and again at the end, a denied OSC 5522 write is answered `EPERM`.
    pub write: bool,
    /// Whether reads reach the host.
    pub read: ReadPolicy,
}

impl ClipboardPolicy {
    /// Writes and reads both denied.
    pub const DENY_ALL: ClipboardPolicy = ClipboardPolicy {
        write: false,
        read: ReadPolicy::Deny,
    };

    /// DA1 lists feature 52 only while writes are allowed.
    pub const fn advertises_osc52(self) -> bool {
        self.write
    }
}
