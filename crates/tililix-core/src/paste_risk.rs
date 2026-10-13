//! Paste policy: which clipboard contents deserve a warning before they reach the shell.

/// Whether the paste runs a privilege escalation command on its own.
///
/// True only when the text both names `sudo`, `doas` or `pkexec` (plain
/// substring match) and holds a newline, as Tilix does: without a newline
/// the shell waits for the user to press Enter, so nothing runs unseen.
pub fn is_privileged_paste(text: &str) -> bool {
    const COMMANDS: &[&str] = &["sudo", "doas", "pkexec"];
    text.contains('\n') && COMMANDS.iter().any(|cmd| text.contains(cmd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_paste_sudo_with_newline() {
        assert!(is_privileged_paste("sudo apt update\n"));
        assert!(is_privileged_paste("echo hi\nsudo rm -rf /\n"));
    }

    #[test]
    fn privileged_paste_doas_pkexec() {
        assert!(is_privileged_paste("doas pacman -S foo\n"));
        assert!(is_privileged_paste("pkexec visudo\n"));
    }

    #[test]
    fn privileged_paste_no_newline_is_safe() {
        assert!(!is_privileged_paste("sudo apt update"));
        assert!(!is_privileged_paste("doas ls"));
    }

    #[test]
    fn privileged_paste_no_command_is_safe() {
        assert!(!is_privileged_paste("echo hello\nworld\n"));
        assert!(!is_privileged_paste("ls -la\n"));
    }
}
