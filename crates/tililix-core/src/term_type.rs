//! The `TERM` a pane's child gets, chosen by whether Tililix's own terminfo
//! entry is installed.

/// Name of Tililix's own terminfo entry.
pub const TERM_TILILIX: &str = "xterm-tililix";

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
        assert_eq!(term_for(true), "xterm-tililix");
        assert_eq!(term_for(false), "xterm-256color");
    }
}
