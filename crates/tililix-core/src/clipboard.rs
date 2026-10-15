//! What programs may do with the clipboard (OSC 52, OSC 1337 Copy, OSC
//! 5522): the `[clipboard]` settings, the ordered rule each request goes
//! through, and what a permission dialog shows of untrusted text.

/// One direction's setting. TOML: `"allow"`, `"ask"`, `"deny"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipboardPolicy {
    Allow,
    Ask,
    Deny,
}

impl ClipboardPolicy {
    /// Every policy, in the preferences' order.
    pub const ALL: [Self; 3] = [Self::Allow, Self::Ask, Self::Deny];

    /// Parses the TOML spelling (exact); `None` for anything else.
    pub fn from_config_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_config_str() == s)
    }

    /// The TOML spelling, the inverse of [`Self::from_config_str`].
    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

/// `[clipboard]`: one setting per direction, for every profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardConfig {
    pub write: ClipboardPolicy,
    pub read: ClipboardPolicy,
}

impl Default for ClipboardConfig {
    /// Writes allowed, reads asked, as in Ghostty (`clipboard-write = allow`,
    /// `clipboard-read = ask`).
    fn default() -> Self {
        Self {
            write: ClipboardPolicy::Allow,
            read: ClipboardPolicy::Ask,
        }
    }
}

impl ClipboardConfig {
    /// Writes are refused on the parse thread (and DA1 stops advertising them).
    pub fn writes_denied(&self) -> bool {
        self.write == ClipboardPolicy::Deny
    }

    /// Reads get the empty answer on the parse thread, in order.
    pub fn reads_denied(&self) -> bool {
        self.read == ClipboardPolicy::Deny
    }
}

/// What to do with one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardDecision {
    /// A write is dropped, a read answered empty.
    Refuse,
    /// The write is applied, the read answered.
    Act,
    /// Ask in a dialog first.
    Prompt,
}

/// The ordered rule, for writes and reads alike: a pane not in use is
/// refused (1), then Deny refuses (2), Allow acts (3), Ask acts when the
/// tab's "Don't ask again" flag is set (4), else asks (5).
///
/// `in_use`: the pane, or one of its own clipboard dialogs, has the focus
/// and its window is active.
pub fn decide(policy: ClipboardPolicy, in_use: bool, tab_allowed: bool) -> ClipboardDecision {
    if !in_use {
        return ClipboardDecision::Refuse;
    }
    match policy {
        ClipboardPolicy::Deny => ClipboardDecision::Refuse,
        ClipboardPolicy::Allow => ClipboardDecision::Act,
        ClipboardPolicy::Ask if tab_allowed => ClipboardDecision::Act,
        ClipboardPolicy::Ask => ClipboardDecision::Prompt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_not_in_use_is_refused_whatever_the_setting_and_flag() {
        for policy in ClipboardPolicy::ALL {
            for tab_allowed in [false, true] {
                assert_eq!(
                    decide(policy, false, tab_allowed),
                    ClipboardDecision::Refuse,
                    "{policy:?}, tab flag {tab_allowed}"
                );
            }
        }
    }

    #[test]
    fn in_use_the_setting_decides_then_the_tab_flag() {
        use ClipboardDecision::{Act, Prompt, Refuse};
        for (policy, tab_allowed, want) in [
            (ClipboardPolicy::Deny, false, Refuse),
            (ClipboardPolicy::Deny, true, Refuse),
            (ClipboardPolicy::Allow, false, Act),
            (ClipboardPolicy::Allow, true, Act),
            (ClipboardPolicy::Ask, false, Prompt),
            (ClipboardPolicy::Ask, true, Act),
        ] {
            assert_eq!(
                decide(policy, true, tab_allowed),
                want,
                "{policy:?}, tab flag {tab_allowed}"
            );
        }
    }

    #[test]
    fn defaults_allow_writes_and_ask_before_reads() {
        let config = ClipboardConfig::default();
        assert_eq!(config.write, ClipboardPolicy::Allow);
        assert_eq!(config.read, ClipboardPolicy::Ask);
        assert!(!config.writes_denied() && !config.reads_denied());
        let denied = ClipboardConfig {
            write: ClipboardPolicy::Deny,
            read: ClipboardPolicy::Deny,
        };
        assert!(denied.writes_denied() && denied.reads_denied());
    }

    #[test]
    fn policies_round_trip_their_exact_config_spelling() {
        for policy in ClipboardPolicy::ALL {
            assert_eq!(
                ClipboardPolicy::from_config_str(policy.as_config_str()),
                Some(policy)
            );
        }
        assert_eq!(
            ClipboardPolicy::ALL.map(ClipboardPolicy::as_config_str),
            ["allow", "ask", "deny"]
        );
        for wrong in ["Allow", " ask", "yes", ""] {
            assert_eq!(ClipboardPolicy::from_config_str(wrong), None, "{wrong:?}");
        }
    }
}
