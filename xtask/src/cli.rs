//! Command dispatch: a table of subcommands, the usage text and the exit codes.
//!
//! Exit codes: `0` success, `1` the command failed (not implemented, stale output, a
//! bad download hash), `2` usage error (no command, unknown command).

use std::io::Write;

/// One registered subcommand; the table lives in `main.rs`.
pub struct Command {
    /// The word typed after `cargo xtask`.
    pub name: &'static str,
    /// `name` followed by its flags, shown by `help`.
    pub usage: &'static str,
    /// One line for `help`.
    pub summary: &'static str,
    /// Runs the command with the arguments after its name; returns the exit code.
    pub run: fn(&[String], &mut dyn Write) -> u8,
}

/// Runs the command named by `args[0]`; `help`, `--help` and `-h` print the usage on `out`.
pub fn dispatch(
    commands: &[Command],
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let Some((first, rest)) = args.split_first() else {
        print_usage(commands, err);
        return 2;
    };
    if matches!(first.as_str(), "help" | "--help" | "-h") {
        print_usage(commands, out);
        return 0;
    }
    match commands.iter().find(|c| c.name == first) {
        Some(command) => (command.run)(rest, err),
        None => {
            let _ = writeln!(err, "xtask: unknown command `{first}`");
            print_usage(commands, err);
            2
        }
    }
}

/// The body of a subcommand that is registered but not written yet.
pub fn not_implemented(name: &str, err: &mut dyn Write) -> u8 {
    let _ = writeln!(err, "xtask {name}: not implemented yet");
    1
}

fn print_usage(commands: &[Command], w: &mut dyn Write) {
    let _ = writeln!(w, "usage: cargo xtask <command> [options]\n");
    let width = commands.iter().map(|c| c.usage.len()).max().unwrap_or(0);
    for c in commands {
        let _ = writeln!(w, "  {:<width$}  {}", c.usage, c.summary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo(args: &[String], err: &mut dyn Write) -> u8 {
        let _ = write!(err, "{}", args.join(","));
        7
    }

    const FAKE: &[Command] = &[Command {
        name: "echo",
        usage: "echo [x]",
        summary: "prints its arguments",
        run: echo,
    }];

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_string()).collect()
    }

    fn run(args: &[&str]) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = dispatch(FAKE, &words(args), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).expect("utf-8"),
            String::from_utf8(err).expect("utf-8"),
        )
    }

    #[test]
    fn the_named_command_gets_the_remaining_arguments() {
        let (code, out, err) = run(&["echo", "a", "b"]);
        assert_eq!((code, out.as_str(), err.as_str()), (7, "", "a,b"));
    }

    #[test]
    fn an_unknown_command_is_a_usage_error() {
        let (code, out, err) = run(&["nope"]);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        assert!(err.contains("unknown command `nope`"));
        assert!(err.contains("usage: cargo xtask"));
    }

    #[test]
    fn no_arguments_print_the_usage_on_stderr() {
        let (code, out, err) = run(&[]);
        assert_eq!(code, 2);
        assert!(out.is_empty());
        assert!(err.contains("usage: cargo xtask"));
    }

    #[test]
    fn help_prints_the_usage_on_stdout() {
        for word in ["help", "--help", "-h"] {
            let (code, out, err) = run(&[word]);
            assert_eq!(code, 0, "{word}");
            assert!(
                out.contains("echo [x]  prints its arguments"),
                "{word}: {out}"
            );
            assert!(err.is_empty());
        }
    }

    #[test]
    fn the_stub_helper_names_the_command_and_fails() {
        let mut err = Vec::new();
        assert_eq!(not_implemented("demo", &mut err), 1);
        assert_eq!(
            String::from_utf8(err).expect("utf-8"),
            "xtask demo: not implemented yet\n"
        );
    }
}
