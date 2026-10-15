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

/// Lines a preview shows at most.
pub const PREVIEW_MAX_LINES: usize = 20;
/// Characters (Unicode scalar values) a preview shows at most.
pub const PREVIEW_MAX_CHARS: usize = 2000;
/// Bytes of text a read may share; a larger clipboard is answered empty,
/// without a dialog.
pub const READ_MAX_BYTES: usize = 8 * 1024 * 1024;

/// What a permission dialog shows of untrusted clipboard text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// The start of the text, escaped for display (LF kept).
    pub text: String,
    /// Characters of the original left out, for the "+N more" line.
    pub hidden_chars: usize,
}

/// The first [`PREVIEW_MAX_LINES`] lines or [`PREVIEW_MAX_CHARS`]
/// characters of `text`, whichever ends first, counted on the original so
/// no escape is ever cut, then escaped with
/// [`crate::text::escape_for_display`] in [`crate::text::EscapeMode::Preview`].
pub fn preview(text: &str) -> Preview {
    let mut lines = 1;
    let mut cut = text.len();
    for (taken, (at, ch)) in text.char_indices().enumerate() {
        if taken == PREVIEW_MAX_CHARS || (ch == '\n' && lines == PREVIEW_MAX_LINES) {
            cut = at;
            break;
        }
        if ch == '\n' {
            lines += 1;
        }
    }
    let (kept, rest) = text.split_at(cut);
    Preview {
        text: crate::text::escape_for_display(kept, crate::text::EscapeMode::Preview),
        hidden_chars: rest.chars().count(),
    }
}

/// How long a permission dialog's Allow stays disabled after a preview is
/// shown, so a program cannot swap the text just before the user's click.
pub const ALLOW_DELAY_MS: u64 = 1000;

/// Whether a dialog's Allow may act: each preview shown gets a new sequence
/// number and disarms Allow; only that preview's own delay arms it again,
/// so a stale delay can never enable a newer preview early.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AllowGate {
    shown: u64,
    armed: Option<u64>,
}

impl AllowGate {
    /// A new preview is on screen: Allow is disarmed. Returns its sequence
    /// number, for the delay that arms it.
    pub fn show_new(&mut self) -> u64 {
        self.shown = self.shown.wrapping_add(1);
        self.armed = None;
        self.shown
    }

    /// Arms Allow for preview `seq`; false (and nothing changes) when a
    /// newer preview replaced it.
    pub fn arm(&mut self, seq: u64) -> bool {
        if seq != self.shown {
            return false;
        }
        self.armed = Some(seq);
        true
    }

    /// The sequence number of the preview on screen.
    pub fn shown(&self) -> u64 {
        self.shown
    }

    /// Allow may act on the preview on screen.
    pub fn allows(&self) -> bool {
        self.armed == Some(self.shown)
    }
}

/// Whether a read may share `text`: not empty and at most [`READ_MAX_BYTES`].
pub fn shareable(text: &str) -> bool {
    !text.is_empty() && text.len() <= READ_MAX_BYTES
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

    use crate::text::{escape_for_display, EscapeMode};

    #[test]
    fn short_text_is_shown_whole() {
        assert_eq!(
            preview("hello\nworld"),
            Preview {
                text: "hello\nworld".into(),
                hidden_chars: 0
            }
        );
    }

    #[test]
    fn a_preview_stops_after_twenty_lines() {
        let text: String = (0..25).map(|i| format!("l{i}\n")).collect();
        let shown = preview(&text);
        let want: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
        assert_eq!(shown.text, want.join("\n"));
        assert_eq!(
            shown.hidden_chars,
            text.len() - shown.text.len(),
            "the 20th LF and what follows"
        );
        let exactly = want.join("\n");
        assert_eq!(preview(&exactly).hidden_chars, 0);
        assert_eq!(preview(&format!("{exactly}\n")).hidden_chars, 1);
    }

    #[test]
    fn a_preview_stops_after_2000_characters_not_bytes() {
        let shown = preview(&"é".repeat(2500));
        assert_eq!(shown.text, "é".repeat(PREVIEW_MAX_CHARS));
        assert_eq!(shown.hidden_chars, 500);
        assert_eq!(preview(&"x".repeat(PREVIEW_MAX_CHARS)).hidden_chars, 0);
    }

    /// The cut is made on the original, then the kept part is escaped: an
    /// escape is never cut, and a hostile character at the edge is either
    /// shown escaped or counted as hidden.
    #[test]
    fn the_kept_part_is_escaped_after_the_cut() {
        let escapes = "\x1b".repeat(3000);
        let shown = preview(&escapes);
        assert_eq!(
            shown.text,
            escape_for_display(&"\x1b".repeat(PREVIEW_MAX_CHARS), EscapeMode::Preview)
        );
        assert_eq!(shown.hidden_chars, 1000);

        let edge = format!("{}\u{202e}y", "x".repeat(PREVIEW_MAX_CHARS - 1));
        let shown = preview(&edge);
        assert_eq!(
            shown.text,
            escape_for_display(&edge[..edge.len() - 1], EscapeMode::Preview)
        );
        assert_eq!(shown.hidden_chars, 1);

        let past = format!("{}\u{202e}y", "x".repeat(PREVIEW_MAX_CHARS));
        let shown = preview(&past);
        assert_eq!(shown.text, "x".repeat(PREVIEW_MAX_CHARS));
        assert_eq!(shown.hidden_chars, 2);
    }

    /// Adversary: an 8 MiB clipboard of escape bytes or of short lines
    /// still gives a bounded preview and an exact "+N more".
    #[test]
    fn a_huge_hostile_text_gives_a_bounded_preview() {
        let escapes = "\x1b".repeat(READ_MAX_BYTES);
        let shown = preview(&escapes);
        assert_eq!(
            shown.text,
            escape_for_display(&"\x1b".repeat(PREVIEW_MAX_CHARS), EscapeMode::Preview)
        );
        assert_eq!(shown.hidden_chars, READ_MAX_BYTES - PREVIEW_MAX_CHARS);
        let lines = "a\n".repeat(READ_MAX_BYTES / 2);
        let shown = preview(&lines);
        assert_eq!(shown.text.lines().count(), PREVIEW_MAX_LINES);
        assert_eq!(shown.hidden_chars, lines.len() - shown.text.len());
    }

    #[test]
    fn a_new_preview_disarms_allow_until_its_own_delay_ends() {
        let mut gate = AllowGate::default();
        let first = gate.show_new();
        assert_eq!(gate.shown(), first);
        assert!(!gate.allows(), "a dialog opens disarmed");
        assert!(gate.arm(first));
        assert!(gate.allows());
        let second = gate.show_new();
        assert!(!gate.allows(), "a replaced preview disarms Allow");
        assert!(!gate.arm(first), "the first preview's delay is stale");
        assert!(!gate.allows(), "a stale delay does not arm the new preview");
        assert!(gate.arm(second));
        assert!(gate.allows());
    }

    #[test]
    fn a_read_shares_only_non_empty_text_up_to_8_mib() {
        assert!(!shareable(""));
        assert!(shareable("a"));
        assert!(shareable(&"x".repeat(READ_MAX_BYTES)));
        assert!(!shareable(&"x".repeat(READ_MAX_BYTES + 1)));
    }
}
