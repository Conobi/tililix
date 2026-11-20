//! The `xdg` backend: the user's `xdg-terminals.list` files, read back with
//! `xdg-terminal-exec --print-id`.

use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use sha2::{Digest, Sha256};
use tililix_core::default_terminal::{
    list_file_names, make_first, print_id_matches, ListPrior, State, MAX_LIST_BYTES,
};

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

/// Permission bits of a list file we create.
const NEW_LIST_MODE: u32 = 0o644;

/// The list file names to manage for this desktop, generic one first.
fn names(env: &Env) -> Vec<String> {
    list_file_names(&env.tokens())
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Creates `$XDG_CONFIG_HOME` 0700 when missing.
fn ensure_config_home(env: &Env) -> Result<(), Error> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&env.config_home)
        .map_err(Error::io)
}

/// Atomically replaces `config_home/name` with `bytes` and permission bits `mode`.
fn write_list(env: &Env, name: &str, bytes: &[u8], mode: u32) -> Result<(), Error> {
    crate::atomic_file::replace_mode(&env.config_home, name, bytes, mode).map_err(Error::io)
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

    /// Records, for every list file we would write, whether it exists, its bytes, and the
    /// hash of what [`Xdg::apply`] will write into it. Writes nothing; refuses a list that
    /// `read_list` refuses, so a refusal happens before anything is changed.
    pub(super) async fn capture(env: &Env, state: &mut State) -> Result<(), Error> {
        let id = env.desktop_id();
        for name in names(env) {
            let current = read_list(&env.config_home.join(&name))?;
            let base = current.as_ref().map_or("", |file| file.text.as_str());
            let written = make_first(base, &id);
            state.lists.push(ListPrior {
                original: current.as_ref().map(|file| file.text.clone().into_bytes()),
                written_sha256: sha256(written.as_bytes()),
                name,
            });
        }
        Ok(())
    }

    /// Puts our entry first in every list file (re-read just before each write, so a
    /// concurrent edit in that window can be lost), then checks that `--print-id` names us.
    /// A list that changed since [`Xdg::capture`] is still handled: its hash then differs and
    /// a later restore removes only our line.
    pub(super) async fn apply(env: &Env) -> Result<(), Error> {
        ensure_config_home(env)?;
        let id = env.desktop_id();
        for name in names(env) {
            let (text, mode) = match read_list(&env.config_home.join(&name))? {
                Some(file) => (file.text, file.mode),
                None => (String::new(), NEW_LIST_MODE),
            };
            write_list(env, &name, make_first(&text, &id).as_bytes(), mode)?;
        }
        let output = print_id(env).await?;
        if output.success && print_id_matches(&output.stdout, &id) {
            Ok(())
        } else {
            Err(Error::Verify(Backend::Xdg))
        }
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

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).expect("stat").permissions().mode() & 0o7777
    }

    #[test]
    fn capture_records_every_list_with_its_bytes_and_the_hash_of_what_apply_writes() {
        let sandbox = Sandbox::new("xdg-capture", "ubuntu:GNOME");
        sandbox.write_config("xdg-terminals.list", b"# mine\r\n-x.desktop\r\n");
        let mut state = State::default();
        block_on(Xdg::capture(&sandbox.env, &mut state)).expect("captured");
        let names: Vec<_> = state.lists.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "xdg-terminals.list",
                "ubuntu-xdg-terminals.list",
                "gnome-xdg-terminals.list"
            ]
        );
        assert_eq!(
            state.lists[0].original.as_deref(),
            Some(&b"# mine\r\n-x.desktop\r\n"[..])
        );
        assert_eq!(state.lists[1].original, None, "absent files are recorded as absent");
        let written = tililix_core::default_terminal::make_first(
            "# mine\r\n-x.desktop\r\n",
            &sandbox.env.desktop_id(),
        );
        assert_eq!(state.lists[0].written_sha256, sha256(written.as_bytes()));
    }

    #[test]
    fn apply_prepends_our_line_keeps_modes_creates_new_files_0644_and_the_folder_0700() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-apply", "GNOME");
        sandbox.install_list_reader();
        std::fs::remove_dir(sandbox.root.join("config")).expect("rm empty config dir");
        block_on(Xdg::apply(&sandbox.env)).expect("created from nothing");
        assert_eq!(mode(&sandbox.root.join("config")), 0o700);
        let id = sandbox.env.desktop_id();
        for name in ["xdg-terminals.list", "gnome-xdg-terminals.list"] {
            assert_eq!(
                sandbox.read_config(name),
                Some(format!("{id}\n").into_bytes()),
                "{name}"
            );
            assert_eq!(mode(&sandbox.config(name)), 0o644, "{name}");
        }

        sandbox.write_config("xdg-terminals.list", b"a.desktop\n# c\n");
        std::fs::set_permissions(
            sandbox.config("xdg-terminals.list"),
            std::fs::Permissions::from_mode(0o600),
        )
        .expect("chmod");
        block_on(Xdg::apply(&sandbox.env)).expect("applied again");
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(format!("{id}\na.desktop\n# c\n").into_bytes())
        );
        assert_eq!(
            mode(&sandbox.config("xdg-terminals.list")),
            0o600,
            "mode preserved"
        );
    }

    #[test]
    fn apply_fails_verification_when_the_system_names_another_terminal() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-apply-mismatch", "");
        sandbox.install_fixed("org.example.Other.desktop");
        assert_eq!(
            block_on(Xdg::apply(&sandbox.env)),
            Err(Error::Verify(Backend::Xdg))
        );
    }

    #[test]
    fn apply_never_writes_through_a_symlink() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-apply-symlink", "");
        sandbox.install_list_reader();
        let target = sandbox.root.join("managed");
        std::fs::write(&target, "managed.desktop\n").expect("write");
        symlink(&target, sandbox.config("xdg-terminals.list")).expect("symlink");
        assert_eq!(block_on(Xdg::apply(&sandbox.env)), Err(Error::Symlinked));
        assert_eq!(std::fs::read(&target).expect("read"), b"managed.desktop\n");
        assert!(std::fs::symlink_metadata(sandbox.config("xdg-terminals.list"))
            .expect("lstat")
            .file_type()
            .is_symlink());
    }
}
