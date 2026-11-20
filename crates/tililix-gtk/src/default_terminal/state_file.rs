//! What the system's default terminal was before Tililix took it: state, not a setting, kept
//! at `$XDG_STATE_HOME/tililix/default-terminal`.

use std::io::{self, Read};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;

use tililix_core::default_terminal::State;

use super::Env;

const DIR: &str = "tililix";
const FILE: &str = "default-terminal";

/// The most bytes read: lists are capped at 64 KiB each and hex-encoded, a few of them fit.
const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Where the state file lives.
pub(super) fn path(env: &Env) -> PathBuf {
    env.state_home.join(DIR).join(FILE)
}

/// The saved state; `None` when there is no file or it is malformed, oversized or not UTF-8
/// (all of which count as "no state").
pub(super) fn load(env: &Env) -> Option<State> {
    let mut bytes = Vec::new();
    std::fs::File::open(path(env))
        .ok()?
        .take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return None;
    }
    State::decode_bytes(&bytes)
}

/// Writes `state` atomically: the folder is created 0700 if missing, the file is 0600.
pub(super) fn save(env: &Env, state: &State) -> io::Result<()> {
    let dir = env.state_home.join(DIR);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    crate::atomic_file::replace_mode(&dir, FILE, state.encode().as_bytes(), 0o600)
}

/// Removes the state file; already absent is fine.
pub(super) fn delete(env: &Env) -> io::Result<()> {
    match std::fs::remove_file(path(env)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tililix_core::default_terminal::{ListPrior, Prior, State};

    use super::*;
    use crate::default_terminal::test_support::Sandbox;

    fn sample() -> State {
        State {
            lists: vec![ListPrior {
                name: "xdg-terminals.list".into(),
                original: Some(b"# mine\n-x.desktop\n".to_vec()),
                written_sha256: [7; 32],
            }],
            kde_service: Some(Prior::Value("org.kde.konsole.desktop".into())),
            kde_application: Some(Prior::Unset),
            cinnamon_exec: None,
            cinnamon_exec_arg: None,
        }
    }

    fn mode(path: &std::path::Path) -> u32 {
        std::fs::metadata(path).expect("stat").permissions().mode() & 0o7777
    }

    #[test]
    fn a_saved_state_loads_back_in_a_private_file_and_folder() {
        let sandbox = Sandbox::new("state-roundtrip", "");
        assert_eq!(load(&sandbox.env), None, "no file, no state");
        save(&sandbox.env, &sample()).expect("saved");
        assert_eq!(load(&sandbox.env), Some(sample()));
        assert_eq!(mode(&path(&sandbox.env)), 0o600);
        assert_eq!(mode(path(&sandbox.env).parent().expect("dir")), 0o700);
    }

    #[test]
    fn delete_removes_the_file_and_tolerates_its_absence() {
        let sandbox = Sandbox::new("state-delete", "");
        delete(&sandbox.env).expect("nothing to delete");
        save(&sandbox.env, &sample()).expect("saved");
        delete(&sandbox.env).expect("deleted");
        assert_eq!(load(&sandbox.env), None);
    }

    #[test]
    fn garbage_truncated_and_oversized_files_are_no_state() {
        let sandbox = Sandbox::new("state-hostile", "");
        save(&sandbox.env, &sample()).expect("saved");
        let file = path(&sandbox.env);
        let good = std::fs::read_to_string(&file).expect("read");
        for bad in [
            Vec::new(),
            b"not a state file\n".to_vec(),
            good.as_bytes()[..good.len() / 2].to_vec(),
            vec![0xff, 0xfe, 0x00],
            vec![b'a'; (MAX_STATE_BYTES + 1) as usize],
        ] {
            std::fs::write(&file, &bad).expect("overwrite");
            assert_eq!(load(&sandbox.env), None, "{} bytes", bad.len());
        }
    }
}
