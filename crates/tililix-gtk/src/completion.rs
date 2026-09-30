//! Shell completion: the `COMPLETE=<shell> tililix -- …` callback and the
//! `completions <shell>` script that registers it.
//!
//! The engine is `clap_complete`'s dynamic one, pinned to an exact version
//! because the protocol between the script and the binary is unstable. Every
//! path here stays silent on stderr (it would land in the user's prompt),
//! never touches GTK, and gives up on the running instance after
//! [`INSTANCE_TIMEOUT`].

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use clap::{Arg, Command};
use clap_complete::engine::{
    ArgValueCandidates, ArgValueCompleter, CompletionCandidate, PathCompleter, ValueCompleter,
};
use clap_complete::env::{Bash, CompleteEnv, EnvCompleter, Fish, Shells, Zsh};
use tililix_core::cli::offline::{escape_controls, profile_names};
use tililix_core::cli::{self, Shell};

use crate::cli_client;

/// The variable that turns a run into a completion request.
const VAR: &str = "COMPLETE";
/// The name the scripts complete and call back. A bare name, not this
/// binary's path, so the script keeps working when installed system-wide.
const BIN: &str = "tililix";
/// How long `--pane` completion waits for the running instance.
const INSTANCE_TIMEOUT: Duration = Duration::from_millis(200);

/// The shells we support, each aware of the `-e`/`--` command tail.
const SHELLS: &[&dyn EnvCompleter] = &[&ExecAware(&Bash), &ExecAware(&Zsh), &ExecAware(&Fish)];

/// Answers a completion request and exits when `COMPLETE` is set; returns
/// otherwise. Call before anything else writes to stdout.
pub(crate) fn complete_if_asked() {
    CompleteEnv::with_factory(completing_command)
        .var(VAR)
        .bin(BIN)
        .completer(BIN)
        .shells(Shells(SHELLS))
        .complete();
}

/// `tililix completions <shell>`: the same script `COMPLETE=<shell> tililix` prints.
pub(crate) fn print_registration(shell: Shell) -> ExitCode {
    let adapter: &dyn EnvCompleter = match shell {
        Shell::Bash => &ExecAware(&Bash),
        Shell::Zsh => &ExecAware(&Zsh),
        Shell::Fish => &ExecAware(&Fish),
    };
    let mut script = Vec::new();
    let written = adapter
        .write_registration(VAR, BIN, BIN, BIN, &mut script)
        .and_then(|()| std::io::stdout().write_all(&script));
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", cli_client::stderr_paint().error(e));
            ExitCode::from(1)
        }
    }
}

/// The completion grammar with live values: profile names from the config
/// file, pane numbers from the running instance.
fn completing_command() -> Command {
    fn live_values(cmd: Command) -> Command {
        cmd.mut_args(|arg| match arg.get_id().as_str() {
            "profile" => arg.add(ArgValueCandidates::new(profile_candidates)),
            "pane" => arg.add(ArgValueCandidates::new(pane_candidates)),
            _ => arg,
        })
    }
    live_values(cli::completion_command()).mut_subcommands(live_values)
}

/// Profiles as `list profiles` shows them; names with control characters
/// are skipped, since they cannot be typed and could garble the prompt.
fn profile_candidates() -> Vec<CompletionCandidate> {
    profile_names(&crate::offline_config())
        .into_iter()
        .filter(|name| !name.chars().any(char::is_control))
        .map(CompletionCandidate::new)
        .collect()
}

/// `focused`, then the running instance's panes, each described by its tab.
fn pane_candidates() -> Vec<CompletionCandidate> {
    let focused = CompletionCandidate::new("focused")
        .help(Some("The focused pane of the active window".into()));
    std::iter::once(focused)
        .chain(
            live_panes().into_iter().map(|(pane, tab)| {
                CompletionCandidate::new(pane.to_string()).help(Some(tab.into()))
            }),
        )
        .collect()
}

/// The running instance's pane numbers with a description of their tab;
/// empty when there is no session bus, no instance, or no answer within
/// [`INSTANCE_TIMEOUT`] (the query thread is then abandoned).
fn live_panes() -> Vec<(u32, String)> {
    if !session_bus_configured() {
        return Vec::new();
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // The receiver may be gone after a timeout; nothing to do then.
        let _ = tx.send(cli_client::list_panes(INSTANCE_TIMEOUT));
    });
    let Ok(Some(list)) = rx.recv_timeout(INSTANCE_TIMEOUT) else {
        return Vec::new();
    };
    list.windows
        .iter()
        .flat_map(|window| &window.tabs)
        .flat_map(|tab| {
            let about = format!("tab {}: {}", tab.number, escape_controls(&tab.title));
            tab.panes.iter().map(move |p| (p.pane, about.clone()))
        })
        .collect()
}

/// Whether a session bus address is known without asking GLib, which would
/// otherwise try to autolaunch one.
fn session_bus_configured() -> bool {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|a| !a.is_empty())
        || std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|dir| Path::new(&dir).join("bus").exists())
}

/// A shell adapter that completes the words after `-e`/`--` as a command
/// line of their own. clap cannot model that tail (`tililix` cuts it off
/// before parsing), so those words get [`program_command`] instead.
struct ExecAware(&'static dyn EnvCompleter);

impl ExecAware {
    /// The index in `args` of the word being completed. Bash and zsh pass it
    /// in `_CLAP_COMPLETE_INDEX` (see their registration scripts); fish
    /// passes the words up to the cursor only.
    fn cursor(&self, args: &[OsString]) -> usize {
        let last = args.len().saturating_sub(1);
        if self.0.name() == "fish" {
            return last;
        }
        std::env::var("_CLAP_COMPLETE_INDEX")
            .ok()
            .and_then(|i| i.parse().ok())
            .unwrap_or(last)
    }
}

impl EnvCompleter for ExecAware {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn is(&self, name: &str) -> bool {
        self.0.is(name)
    }

    fn write_registration(
        &self,
        var: &str,
        name: &str,
        bin: &str,
        completer: &str,
        buf: &mut dyn Write,
    ) -> std::io::Result<()> {
        self.0.write_registration(var, name, bin, completer, buf)
    }

    fn write_complete(
        &self,
        cmd: &mut Command,
        args: Vec<OsString>,
        current_dir: Option<&Path>,
        buf: &mut dyn Write,
    ) -> std::io::Result<()> {
        let cursor = self.cursor(&args);
        match cli::exec_cut(&args).filter(|cut| *cut < cursor) {
            Some(cut) => {
                let mut tail = program_command(cursor - cut - 1);
                self.0.write_complete(&mut tail, args, current_dir, buf)
            }
            None => self.0.write_complete(cmd, args, current_dir, buf),
        }
    }
}

/// A grammar that reads every word as a plain value, so only
/// [`ProgramWord`] answers, for word `position` of the command tail.
fn program_command(position: usize) -> Command {
    Command::new(BIN).disable_help_flag(true).arg(
        Arg::new("words")
            .num_args(0..)
            .trailing_var_arg(true)
            .allow_hyphen_values(true)
            .add(ArgValueCompleter::new(ProgramWord(position))),
    )
}

/// Word `.0` of the command after `-e`/`--`: a command name first (from
/// `PATH`, or a path when it has a `/`), then paths.
struct ProgramWord(usize);

impl ValueCompleter for ProgramWord {
    fn complete(&self, current: &OsStr) -> Vec<CompletionCandidate> {
        if self.0 > 0 {
            return PathCompleter::any().complete(current);
        }
        if current.as_encoded_bytes().contains(&b'/') {
            return PathCompleter::any().filter(is_executable).complete(current);
        }
        commands_on_path(current)
    }
}

/// Executable names in `$PATH` that start with `prefix`, sorted, once each.
fn commands_on_path(prefix: &OsStr) -> Vec<CompletionCandidate> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut names = std::collections::BTreeSet::new();
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .as_encoded_bytes()
                .starts_with(prefix.as_encoded_bytes())
                && is_executable(&entry.path())
            {
                names.insert(name);
            }
        }
    }
    names.into_iter().map(CompletionCandidate::new).collect()
}

/// A file (after symlinks) with an execute bit.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
