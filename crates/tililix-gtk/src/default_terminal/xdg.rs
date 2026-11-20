//! The `xdg` backend: the user's `xdg-terminals.list` files, read back with
//! `xdg-terminal-exec --print-id`.

use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use tililix_core::default_terminal::{print_id_matches, MAX_LIST_BYTES};

use super::run::{run, RunOutput};
use super::{Backend, BackendStatus, Env, Error};

const PROGRAM: &str = "xdg-terminal-exec";

/// The backend marker; all state is in the files and the [`Env`].
pub(super) struct Xdg;

/// A list file as found: its text and permission bits.
struct ListFile {
    text: String,
    mode: u32,
}

/// Reads `path` under the list-file rules: a symlink is never followed (`Symlinked`), any
/// other non-regular file is `Io`, more than 64 KiB is `TooLarge`, non-UTF-8 is `NotUtf8`.
/// `Ok(None)` when it does not exist.
fn read_list(path: &Path) -> Result<Option<ListFile>, Error> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::io(error)),
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Err(Error::Symlinked);
    }
    if !kind.is_file() {
        return Err(Error::Io(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_LIST_BYTES as u64 {
        return Err(Error::TooLarge);
    }
    // O_NOFOLLOW closes the window between the check above and the open.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => Error::Symlinked,
            _ => Error::io(error),
        })?;
    let mut bytes = Vec::new();
    file.take(MAX_LIST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::io)?;
    if bytes.len() > MAX_LIST_BYTES {
        return Err(Error::TooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::NotUtf8)?;
    Ok(Some(ListFile {
        text,
        mode: meta.mode() & 0o7777,
    }))
}

/// `xdg-terminal-exec --print-id`; `Err` when the program is missing or times out.
async fn print_id(env: &Env) -> Result<RunOutput, Error> {
    let program = env
        .find_program(PROGRAM)
        .ok_or_else(|| Error::Io(format!("{PROGRAM} is not on PATH")))?;
    run(&program, &[OsStr::new("--print-id")], env.run_timeout).await
}

impl Xdg {
    /// Available when `--print-id` exits 0 (any output, none included); Tililix is the default
    /// when its output, minus any `:action`, names our desktop entry.
    pub(super) async fn probe(env: &Env) -> Option<BackendStatus> {
        if !env.usable() {
            return None;
        }
        let output = print_id(env).await.ok().filter(|output| output.success)?;
        let current = output
            .stdout
            .lines()
            .next()
            .and_then(|line| line.trim().split(':').next())
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        Some(BackendStatus {
            backend: Backend::Xdg,
            is_tililix: print_id_matches(&output.stdout, &env.desktop_id()),
            current_id: current,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::*;
    use crate::default_terminal::test_support::{block_on, serial, Sandbox, TEST_ID};

    #[test]
    fn read_list_refuses_symlinks_large_files_binary_and_non_regular_files() {
        let sandbox = Sandbox::new("xdg-read", "");
        let path = sandbox.config("xdg-terminals.list");
        assert_eq!(read_list(&path).expect("absent is fine").map(|f| f.text), None);

        std::fs::write(&path, "a.desktop\n").expect("write");
        let file = read_list(&path).expect("read").expect("present");
        assert_eq!(file.text, "a.desktop\n");
        assert_eq!(
            file.mode & 0o777,
            std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777
        );

        std::fs::write(&path, vec![b'a'; MAX_LIST_BYTES + 1]).expect("write");
        assert!(matches!(read_list(&path), Err(Error::TooLarge)));
        std::fs::write(&path, vec![b'a'; MAX_LIST_BYTES]).expect("write");
        assert!(read_list(&path).expect("exactly the cap is fine").is_some());
        std::fs::write(&path, [0xff, 0xfe]).expect("write");
        assert!(matches!(read_list(&path), Err(Error::NotUtf8)));

        let target = sandbox.root.join("target");
        std::fs::write(&target, "t.desktop\n").expect("write");
        std::fs::remove_file(&path).expect("rm");
        symlink(&target, &path).expect("symlink");
        assert!(matches!(read_list(&path), Err(Error::Symlinked)));
        std::fs::remove_file(&path).expect("rm");
        symlink(sandbox.root.join("dangling"), &path).expect("dangling symlink");
        assert!(matches!(read_list(&path), Err(Error::Symlinked)));
        std::fs::remove_file(&path).expect("rm");
        std::fs::create_dir(&path).expect("dir");
        assert!(matches!(read_list(&path), Err(Error::Io(_))));
    }

    #[test]
    fn probe_is_unavailable_without_the_program_or_on_a_failing_exit() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-none", "");
        assert_eq!(block_on(Xdg::probe(&sandbox.env)), None, "not installed");
        sandbox.install("exit 1");
        assert_eq!(block_on(Xdg::probe(&sandbox.env)), None, "exit 1");
        let mut unusable = Sandbox::new("xdg-probe-unusable", "");
        unusable.install_fixed(&format!("{TEST_ID}.desktop"));
        unusable.env.exe = None;
        assert_eq!(block_on(Xdg::probe(&unusable.env)), None, "no desktop entry");
    }

    #[test]
    fn probe_reads_print_id_with_the_action_suffix_stripped() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-id", "");
        sandbox.install_fixed(&format!("{TEST_ID}.desktop:new-window"));
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available");
        assert!(status.is_tililix);
        assert_eq!(
            status.current_id.as_deref(),
            Some(format!("{TEST_ID}.desktop").as_str())
        );

        sandbox.install_fixed("org.gnome.Ptyxis.desktop:new-window");
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available");
        assert!(!status.is_tililix);
        assert_eq!(
            status.current_id.as_deref(),
            Some("org.gnome.Ptyxis.desktop")
        );

        sandbox.install("exit 0");
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available with no output");
        assert!(!status.is_tililix);
        assert_eq!(status.current_id, None);
    }
}
