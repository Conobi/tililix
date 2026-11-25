//! The `xdg` backend: the user's `xdg-terminals.list` files, read back with
//! `xdg-terminal-exec --test --print-id`.

use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use sha2::{Digest, Sha256};
use tililix_core::default_terminal::{
    list_file_names, list_restore, lists_entry, make_first, print_id_entry, print_id_matches,
    remove_entry, remove_first_entry, ListPrior, ListRestore, State, MAX_LIST_BYTES,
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

/// `xdg-terminal-exec --test --print-id`; `Err` when the program is missing or times out.
///
/// `--test` comes first and is what keeps the query from opening a terminal: versions without
/// `--print-id` (0.12.x, Debian 13) discard it as an unknown option and then run the default
/// terminal, unless `--test` makes them only print the command. Versions that have it print the
/// id and exit before test mode matters.
async fn print_id(env: &Env) -> Result<RunOutput, Error> {
    let program = env
        .find_program(PROGRAM)
        .ok_or_else(|| Error::Io(format!("{PROGRAM} is not on PATH")))?;
    let args = [OsStr::new("--test"), OsStr::new("--print-id")];
    run(&program, &args, env.run_timeout).await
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

/// Whether a list file anywhere on the search path chooses `id`. Unreadable, oversized or
/// non-UTF-8 files count as not choosing it; symlinks are followed (system lists may be links).
fn listed_anywhere(env: &Env, id: &str) -> bool {
    let names = names(env);
    std::iter::once(&env.config_home)
        .chain(&env.other_list_dirs)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .any(|path| {
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .and_then(|file| file.take(MAX_LIST_BYTES as u64).read_to_end(&mut bytes))
                .is_ok()
                && std::str::from_utf8(&bytes).is_ok_and(|text| lists_entry(text, id))
        })
}

impl Xdg {
    /// Available when `--print-id` exits 0 and prints a desktop entry id; a version that cannot
    /// report its choice (no `--print-id`) is unavailable, as nothing could verify a write.
    /// Tililix is the default when that id, minus any `:action`, is ours and a list file chooses
    /// it: with no list naming a terminal, `xdg-terminal-exec` picks any installed one (Tililix
    /// included, as on Fedora), which no shortcut or file manager follows, so the offer stays.
    pub(super) async fn probe(env: &Env) -> Option<BackendStatus> {
        if !env.usable() {
            return None;
        }
        let output = print_id(env).await.ok().filter(|output| output.success)?;
        let reported = print_id_entry(&output.stdout)?;
        let id = env.desktop_id();
        let is_tililix = reported == id && listed_anywhere(env, &id);
        let current = (is_tililix || reported != id).then(|| reported.to_owned());
        Some(BackendStatus {
            backend: Backend::Xdg,
            is_tililix,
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

    /// Undoes [`Xdg::apply`] from the captured `state`, per list file, continuing past a
    /// failing one and returning the first error. A file whose bytes are exactly what we wrote
    /// gets its original back (or is deleted if it did not exist); a file the user edited since
    /// loses only our line; a file still equal to its original is left alone (the write never
    /// happened). A name outside the current computed set, or a symlink, is an error.
    pub(super) async fn rollback(env: &Env, state: &State) -> Result<(), Error> {
        let allowed = names(env);
        let mut first = None;
        for prior in &state.lists {
            if let Err(error) = restore_list(env, &allowed, prior) {
                log::warn!("restoring {} failed: {error:?}", prior.name);
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Restore with no state file (for example the user put Tililix first by hand): removes our
    /// line from every list file that exists; nothing is created or deleted.
    pub(super) async fn restore_default(env: &Env) -> Result<(), Error> {
        let id = env.desktop_id();
        let mut first = None;
        for name in names(env) {
            let outcome = read_list(&env.config_home.join(&name)).and_then(|current| {
                let Some(file) = current else { return Ok(()) };
                let cleaned = remove_entry(&file.text, &id);
                if cleaned == file.text {
                    return Ok(());
                }
                write_list(env, &name, cleaned.as_bytes(), file.mode)
            });
            if let Err(error) = outcome {
                log::warn!("clearing {name} failed: {error:?}");
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// One list file of [`Xdg::rollback`].
fn restore_list(env: &Env, allowed: &[String], prior: &ListPrior) -> Result<(), Error> {
    if !allowed.contains(&prior.name) {
        return Err(Error::Io(format!(
            "unexpected list file name {:?}",
            prior.name
        )));
    }
    let Some(current) = read_list(&env.config_home.join(&prior.name))? else {
        return Ok(());
    };
    if prior.original.as_deref() == Some(current.text.as_bytes()) {
        return Ok(());
    }
    match list_restore(current.text.as_bytes(), prior) {
        ListRestore::Write(bytes) => write_list(env, &prior.name, &bytes, current.mode),
        ListRestore::Delete => match std::fs::remove_file(env.config_home.join(&prior.name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::io(error)),
            _ => Ok(()),
        },
        ListRestore::RemoveEntry => {
            let cleaned = remove_first_entry(&current.text, &env.desktop_id());
            write_list(env, &prior.name, cleaned.as_bytes(), current.mode)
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
        assert_eq!(
            read_list(&path).expect("absent is fine").map(|f| f.text),
            None
        );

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
        assert_eq!(
            block_on(Xdg::probe(&unusable.env)),
            None,
            "no desktop entry"
        );
    }

    #[test]
    fn probe_reads_print_id_with_the_action_suffix_stripped() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-id", "");
        sandbox.write_config(
            "xdg-terminals.list",
            format!("{TEST_ID}.desktop\n").as_bytes(),
        );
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
    }

    #[test]
    fn probe_without_print_id_support_never_launches_a_terminal() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-old", "");
        let marker = sandbox.install_without_print_id();
        assert_eq!(block_on(Xdg::probe(&sandbox.env)), None);
        assert!(!marker.exists(), "the probe launched a terminal");

        sandbox.install("exit 0");
        assert_eq!(block_on(Xdg::probe(&sandbox.env)), None, "no output");
    }

    #[test]
    fn probe_with_print_id_support_does_not_need_test_mode_to_stay_quiet() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-new", "");
        sandbox.install_fixed("org.example.Other.desktop");
        let marker = sandbox.launch_marker();
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available");
        assert_eq!(
            status.current_id.as_deref(),
            Some("org.example.Other.desktop")
        );
        assert!(!marker.exists());
    }

    #[test]
    fn tililix_picked_by_fallback_with_no_list_choosing_it_is_not_the_default() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-probe-fallback", "GNOME");
        let id = format!("{TEST_ID}.desktop");
        let share = &sandbox.env.other_list_dirs[0];
        std::fs::write(
            share.join("xdg-terminals.list"),
            format!("# Fedora\n-org.kde.yakuake.desktop\n-{id}\n"),
        )
        .expect("write system list");
        sandbox.install_fixed(&id);
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available");
        assert!(!status.is_tililix, "only excluded and fallback");
        assert_eq!(
            status.current_id, None,
            "the fallback names no other terminal"
        );

        std::fs::write(share.join("gnome-xdg-terminals.list"), format!("+{id}\n"))
            .expect("write desktop list");
        let status = block_on(Xdg::probe(&sandbox.env)).expect("available");
        assert!(status.is_tililix, "a system desktop list chooses it");
        assert_eq!(status.current_id.as_deref(), Some(id.as_str()));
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
        assert_eq!(
            state.lists[1].original, None,
            "absent files are recorded as absent"
        );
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
        assert!(
            std::fs::symlink_metadata(sandbox.config("xdg-terminals.list"))
                .expect("lstat")
                .file_type()
                .is_symlink()
        );
    }

    /// Capture, then apply with a fake that reads the lists back.
    fn applied(sandbox: &Sandbox) -> State {
        let mut state = State::default();
        block_on(Xdg::capture(&sandbox.env, &mut state)).expect("captured");
        sandbox.install_list_reader();
        block_on(Xdg::apply(&sandbox.env)).expect("applied");
        state
    }

    #[test]
    fn rollback_puts_back_the_exact_bytes_and_deletes_files_it_created() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-rollback", "GNOME");
        let original = b"# mine\r\n-x.desktop\r\nlast.desktop".to_vec();
        sandbox.write_config("xdg-terminals.list", &original);
        let state = applied(&sandbox);
        block_on(Xdg::rollback(&sandbox.env, &state)).expect("rolled back");
        assert_eq!(sandbox.read_config("xdg-terminals.list"), Some(original));
        assert_eq!(
            sandbox.read_config("gnome-xdg-terminals.list"),
            None,
            "created, so deleted"
        );
    }

    #[test]
    fn rollback_after_an_external_edit_removes_only_our_line() {
        let _serial = serial();
        let sandbox = Sandbox::new("xdg-rollback-edit", "");
        sandbox.write_config("xdg-terminals.list", b"keep.desktop\n");
        let state = applied(&sandbox);
        let mut edited = sandbox.read_config("xdg-terminals.list").expect("list");
        edited.extend_from_slice(b"added.desktop\n");
        sandbox.write_config("xdg-terminals.list", &edited);
        block_on(Xdg::rollback(&sandbox.env, &state)).expect("rolled back");
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(b"keep.desktop\nadded.desktop\n".to_vec())
        );
    }

    #[test]
    fn rollback_of_an_edited_list_keeps_the_users_later_lines_naming_us() {
        let sandbox = Sandbox::new("xdg-rollback-later", "");
        let id = sandbox.env.desktop_id();
        let state = State {
            lists: vec![ListPrior {
                name: "xdg-terminals.list".into(),
                original: Some(b"keep.desktop\n".to_vec()),
                written_sha256: [9; 32],
            }],
            ..State::default()
        };
        sandbox.write_config(
            "xdg-terminals.list",
            format!("{id}\nkeep.desktop\n-{id}:x\n").as_bytes(),
        );
        block_on(Xdg::rollback(&sandbox.env, &state)).expect("rolled back");
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(format!("keep.desktop\n-{id}:x\n").into_bytes())
        );
    }

    #[test]
    fn rollback_leaves_a_list_alone_that_was_never_written() {
        let sandbox = Sandbox::new("xdg-rollback-untouched", "");
        let original = format!("a.desktop\n{}\n", sandbox.env.desktop_id());
        sandbox.write_config("xdg-terminals.list", original.as_bytes());
        let state = State {
            lists: vec![ListPrior {
                name: "xdg-terminals.list".into(),
                original: Some(original.clone().into_bytes()),
                written_sha256: [0; 32],
            }],
            ..State::default()
        };
        block_on(Xdg::rollback(&sandbox.env, &state)).expect("nothing to do");
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(original.into_bytes()),
            "the user's own line for us stays"
        );
    }

    #[test]
    fn rollback_refuses_names_outside_the_computed_set_and_symlinks() {
        let sandbox = Sandbox::new("xdg-rollback-hostile", "");
        let prior = |name: &str| State {
            lists: vec![ListPrior {
                name: name.into(),
                original: None,
                written_sha256: [0; 32],
            }],
            ..State::default()
        };
        for name in ["../escape", "other-xdg-terminals.list", "a/b"] {
            assert!(
                matches!(
                    block_on(Xdg::rollback(&sandbox.env, &prior(name))),
                    Err(Error::Io(_))
                ),
                "{name}"
            );
        }
        let target = sandbox.root.join("managed");
        std::fs::write(&target, "x.desktop\n").expect("write");
        symlink(&target, sandbox.config("xdg-terminals.list")).expect("symlink");
        assert_eq!(
            block_on(Xdg::rollback(&sandbox.env, &prior("xdg-terminals.list"))),
            Err(Error::Symlinked)
        );
        assert_eq!(std::fs::read(&target).expect("read"), b"x.desktop\n");
    }

    #[test]
    fn restore_default_removes_our_line_from_every_list_and_changes_nothing_else() {
        let sandbox = Sandbox::new("xdg-restore-default", "GNOME");
        let id = sandbox.env.desktop_id();
        sandbox.write_config(
            "xdg-terminals.list",
            format!("{id}\n# c\nb.desktop\n").as_bytes(),
        );
        sandbox.write_config("gnome-xdg-terminals.list", b"c.desktop\n");
        block_on(Xdg::restore_default(&sandbox.env)).expect("restored");
        assert_eq!(
            sandbox.read_config("xdg-terminals.list"),
            Some(b"# c\nb.desktop\n".to_vec())
        );
        assert_eq!(
            sandbox.read_config("gnome-xdg-terminals.list"),
            Some(b"c.desktop\n".to_vec())
        );
        assert_eq!(
            sandbox.read_config("ubuntu-xdg-terminals.list"),
            None,
            "none created"
        );
    }
}
