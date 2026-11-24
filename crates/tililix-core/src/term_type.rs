//! The `TERM` a pane's child gets, chosen by whether Tililix's own terminfo
//! entry is installed.

/// Name of Tililix's own terminfo entry. Both halves are matched by name in
/// the wild: Debian's and Ubuntu's stock `.bashrc` colour the prompt only for
/// `*-256color`, and set the window title (as tmux enables its title, focus and
/// clipboard features) only for `xterm*`.
pub const TERM_TILILIX: &str = "xterm-tililix-256color";

/// The entry every ncurses carries; a child gets it when ours is absent.
pub const TERM_FALLBACK: &str = "xterm-256color";

/// [`TERM_TILILIX`] when its entry is installed, else [`TERM_FALLBACK`].
pub fn term_for(entry_installed: bool) -> &'static str {
    if entry_installed {
        TERM_TILILIX
    } else {
        TERM_FALLBACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_is_used_only_when_installed() {
        assert_eq!(term_for(true), "xterm-tililix-256color");
        assert_eq!(term_for(false), "xterm-256color");
    }
}
