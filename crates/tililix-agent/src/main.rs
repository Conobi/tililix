//! `tililix-agent`: the host-side helper of a sandboxed Tililix.
//!
//! Started by the app through `flatpak-spawn --host`, with one end of a
//! socketpair as `--socket-fd`. It creates PTYs on the host, passes their
//! masters back, owns the shells (spawn, reap, hang up, kill) and answers
//! process queries. The socket is the only way in: nothing is bound on disk.

#![forbid(unsafe_code)]

mod hostenv;
mod server;
mod session;

use std::process::ExitCode;

/// The release version, as the app prints it; `dev` for an unpackaged build.
const VERSION: &str = match option_env!("TILILIX_VERSION") {
    Some(version) => version,
    None => "dev",
};

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// Print the version and exit.
    Version,
    /// Serve the client on the inherited socket numbered `socket_fd` (>= 3).
    Serve { socket_fd: i32 },
}

/// Parses the arguments after the program name. Exactly `--version` or exactly
/// `--socket-fd=N` with N >= 3: descriptors 0 to 2 are the agent's stdio and
/// must never carry the protocol.
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let args: Vec<String> = args.into_iter().collect();
    match args.as_slice() {
        [one] if one == "--version" => Ok(Command::Version),
        [one] => {
            let number = one
                .strip_prefix("--socket-fd=")
                .ok_or_else(|| format!("unknown argument {one:?}"))?;
            let socket_fd: i32 = number
                .parse()
                .map_err(|_| format!("--socket-fd needs a number, got {number:?}"))?;
            if socket_fd < 3 {
                return Err(format!("--socket-fd must be 3 or more, got {socket_fd}"));
            }
            Ok(Command::Serve { socket_fd })
        }
        _ => Err("usage: tililix-agent --socket-fd=<N> | --version".to_owned()),
    }
}

/// Logs to stderr at the level `TILILIX_AGENT_LOG` names (default `warn`).
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("tililix-agent: {}: {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> ExitCode {
    let args: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect();
    let command = match args {
        Ok(args) => parse_args(args),
        Err(_) => Err("arguments must be UTF-8".to_owned()),
    };
    let socket_fd = match command {
        Ok(Command::Version) => {
            println!(
                "tililix-agent {VERSION} (protocol {})",
                tililix_pty::wire::PROTOCOL_VERSION
            );
            return ExitCode::SUCCESS;
        }
        Ok(Command::Serve { socket_fd }) => socket_fd,
        Err(message) => {
            eprintln!("tililix-agent: {message}");
            return ExitCode::from(2);
        }
    };
    let level = std::env::var("TILILIX_AGENT_LOG")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(log::LevelFilter::Warn);
    static LOGGER: StderrLog = StderrLog;
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level);
    }
    // Before any thread exists: the blocked mask is inherited by threads created later.
    let signals = match tililix_pty::host::SignalFd::block(&[
        libc::SIGCHLD,
        libc::SIGTERM,
        libc::SIGINT,
        libc::SIGHUP,
    ]) {
        Ok(signals) => signals,
        Err(e) => {
            eprintln!("tililix-agent: cannot receive signals: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = tililix_pty::host::cloexec_inherited_fds() {
        log::warn!("cannot mark the inherited descriptors close-on-exec: {e}");
    }
    let socket = match tililix_pty::host::socket_from_fd(socket_fd) {
        Ok(socket) => socket,
        Err(e) => {
            eprintln!("tililix-agent: --socket-fd={socket_fd} is not a usable socket: {e}");
            return ExitCode::from(2);
        }
    };
    let session = session::Session::new(session::Host::detect(), session::MAX_PANES);
    ExitCode::from(server::serve(socket, signals, session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn version_and_socket_fd_are_parsed() {
        assert_eq!(parse(&["--version"]), Ok(Command::Version));
        assert_eq!(
            parse(&["--socket-fd=3"]),
            Ok(Command::Serve { socket_fd: 3 })
        );
        assert_eq!(
            parse(&["--socket-fd=17"]),
            Ok(Command::Serve { socket_fd: 17 })
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            &[][..],
            &["--socket-fd"],
            &["--socket-fd="],
            &["--socket-fd=abc"],
            &["--socket-fd=-1"],
            &["--socket-fd=0"],
            &["--socket-fd=1"],
            &["--socket-fd=2"],
            &["--socket-fd=3", "--version"],
            &["--socket-fd=3", "extra"],
            &["--bogus"],
            &["--socket-fd=99999999999"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?} was accepted");
        }
    }
}
