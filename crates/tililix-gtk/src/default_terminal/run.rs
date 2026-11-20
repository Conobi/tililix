//! Running a program without a shell: fixed argv, a deadline, bounded output.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use super::Error;

/// How long any one subprocess may take before it is killed and counted as a failure.
pub(crate) const RUN_TIMEOUT: Duration = Duration::from_secs(5);

/// The most standard output kept; the rest is dropped.
const MAX_OUTPUT: usize = 4096;

/// What a finished program left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunOutput {
    /// Exit status 0. A non-zero exit is not an `Err`: probes read it as "unavailable".
    pub success: bool,
    /// Standard output, lossily decoded, at most 4 KiB.
    pub stdout: String,
}

/// Runs `prog` with `args` (never through a shell; stdin is `/dev/null`, stderr is dropped).
///
/// After `timeout` the child is killed and the result is [`Error::Timeout`]. Only `prog` and
/// `args` reach the child, so callers pass validated values. Needs a running main context.
/// The read is abandoned at the deadline: a grandchild that holds the stdout pipe open after
/// the child is killed (`xdg-terminal-exec` is a shell script) cannot stall the caller.
pub(crate) async fn run(
    prog: &Path,
    args: &[&OsStr],
    timeout: Duration,
) -> Result<RunOutput, Error> {
    let mut argv: Vec<&OsStr> = vec![prog.as_os_str()];
    argv.extend_from_slice(args);
    let process = crate::launcher_env::subprocess_launcher()
        .spawn(&argv)
        .map_err(Error::io)?;

    // On the thread-default context, not the process-wide default one: the tests drive a
    // private context.
    let finished =
        match glib::future_with_timeout(timeout, process.communicate_future(None::<&glib::Bytes>))
            .await
        {
            Ok(finished) => finished,
            Err(_) => {
                process.force_exit();
                return Err(Error::Timeout);
            }
        };
    let (stdout, _) = finished.map_err(Error::io)?;
    let bytes: &[u8] = stdout.as_deref().unwrap_or_default();
    Ok(RunOutput {
        success: process.is_successful(),
        stdout: String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_OUTPUT)]).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::default_terminal::test_support::{block_on, serial, Sandbox};

    fn program(sandbox: &Sandbox) -> std::path::PathBuf {
        sandbox
            .env
            .find_program("xdg-terminal-exec")
            .expect("fake installed")
    }

    #[test]
    fn a_successful_program_gives_its_stdout() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-ok", "");
        sandbox.install("echo hello");
        let out = block_on(run(&program(&sandbox), &[], RUN_TIMEOUT)).expect("ran");
        assert!(out.success);
        assert_eq!(out.stdout, "hello\n");
    }

    #[test]
    fn a_failing_exit_is_ok_with_success_false() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-fail", "");
        sandbox.install("echo no; exit 3");
        let out = block_on(run(&program(&sandbox), &[], RUN_TIMEOUT)).expect("ran");
        assert!(!out.success);
        assert_eq!(out.stdout, "no\n");
    }

    #[test]
    fn a_hung_program_is_killed_and_reported_as_a_timeout() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-timeout", "");
        sandbox.install_sleeper();
        let start = Instant::now();
        let result = block_on(run(&program(&sandbox), &[], Duration::from_millis(200)));
        assert_eq!(result.expect_err("timed out"), Error::Timeout);
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "killed, not waited for"
        );
    }

    #[test]
    fn a_grandchild_holding_the_pipe_does_not_stall_the_timeout() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-grandchild", "");
        sandbox.install("sleep 30");
        let start = Instant::now();
        let result = block_on(run(&program(&sandbox), &[], Duration::from_millis(200)));
        assert_eq!(result.expect_err("timed out"), Error::Timeout);
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "returned at the deadline, not at pipe EOF"
        );
    }

    #[test]
    fn output_is_cut_at_four_kib() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-cap", "");
        sandbox.install("head -c 10000 /dev/zero | tr '\\0' a");
        let out = block_on(run(&program(&sandbox), &[], RUN_TIMEOUT)).expect("ran");
        assert_eq!(out.stdout.len(), 4096);
    }

    #[test]
    fn arguments_reach_the_program_verbatim_with_no_shell() {
        let _serial = serial();
        let sandbox = Sandbox::new("run-args", "");
        sandbox.install(r#"printf '%s|' "$@""#);
        let pwned = sandbox.root.join("pwned");
        let hostile = format!("$(touch {}); `touch {}`", pwned.display(), pwned.display());
        let args = [OsStr::new("a b"), OsStr::new(&hostile)];
        let out = block_on(run(&program(&sandbox), &args, RUN_TIMEOUT)).expect("ran");
        assert_eq!(out.stdout, format!("a b|{hostile}|"));
        assert!(!pwned.exists(), "no shell expanded an argument");
    }

    #[test]
    fn a_missing_program_is_an_io_error() {
        let result = block_on(run(
            std::path::Path::new("/nonexistent/tililix-fake"),
            &[],
            RUN_TIMEOUT,
        ));
        assert!(matches!(result, Err(Error::Io(_))), "{result:?}");
    }
}
