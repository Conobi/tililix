//! The `tililix` command line: grammar, parsing, and the plain requests it yields.
//!
//! Parsing is pure and runs before any GTK or D-Bus code. Every capability is
//! a top-level verb; flags go before or after the verb and are then checked
//! against what that verb uses. `-e` and `--` end option parsing: they are cut
//! off by hand before clap runs, so the program's argv reaches `execve`
//! verbatim, flags included.

pub mod offline;
pub mod panes;
pub mod request;
pub mod style;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::builder::EnumValueParser;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command, ValueEnum};

use crate::child_env::PANE_VAR;
use style::{Paint, HEADING, HINT, LITERAL};

/// What a new pane runs and where. Unset fields are resolved by the instance
/// (profile inheritance, the profile's directory, the caller's directory).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpawnOpts {
    /// The program and its arguments from `-e`/`--`, verbatim; `None` runs the profile's shell.
    pub argv: Option<Vec<OsString>>,
    /// `--cwd` as typed; the client makes it absolute before sending.
    pub cwd: Option<PathBuf>,
    pub profile: Option<String>,
    /// The new tab's custom title (bare `tililix` and `tab` only).
    pub title: Option<String>,
}

/// The pane a verb acts on. On the wire `0` means `Focused`, so numbers start at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The focused pane of the most recently active window.
    Focused,
    Pane(u32),
}

impl Target {
    /// The D-Bus encoding: `0` for `Focused`, else the pane number.
    pub fn wire(self) -> u32 {
        match self {
            Target::Focused => 0,
            Target::Pane(n) => n,
        }
    }
}

/// Where `split` puts the new pane; no value splits along the longer side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SplitDir {
    Right,
    Down,
}

/// Which neighbour `focus` moves to; no value focuses the target itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FocusDir {
    Left,
    Right,
    Up,
    Down,
}

impl FocusDir {
    /// Where the neighbour lies, as in "no pane to the left of 7".
    pub fn phrase(self) -> &'static str {
        match self {
            FocusDir::Left => "to the left of",
            FocusDir::Right => "to the right of",
            FocusDir::Up => "above",
            FocusDir::Down => "below",
        }
    }
}

/// What `close` closes: the target pane, its tab, or its window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum CloseWhat {
    #[default]
    Pane,
    Tab,
    Window,
}

/// What `list` lists; only `panes` and `tabs` need a running instance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ListWhat {
    #[default]
    Panes,
    Tabs,
    Profiles,
    Schemes,
    Keys,
}

/// One parsed command line: a plain request, no I/O done yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// Bare `tililix`: open a window, in the running instance if there is one.
    Open(SpawnOpts),
    Tab {
        target: Target,
        spawn: SpawnOpts,
    },
    Split {
        target: Target,
        dir: Option<SplitDir>,
        spawn: SpawnOpts,
    },
    /// At most one of `dir` and `tab` is set; neither focuses the target itself.
    Focus {
        target: Target,
        dir: Option<FocusDir>,
        /// A tab of the target's window, by 1-based position (as Alt+N and `list tabs`).
        tab: Option<u32>,
    },
    Close {
        target: Target,
        what: CloseWhat,
    },
    Maximize {
        target: Target,
    },
    /// Sets or clears (`title: None`) the custom title of the target's tab,
    /// or of tab `tab` (1-based) of the target's window.
    Rename {
        target: Target,
        tab: Option<u32>,
        /// Already checked with [`crate::tab::check_title`]: trimmed, never blank.
        title: Option<String>,
    },
    List {
        what: ListWhat,
        json: bool,
    },
    Check,
}

impl Invocation {
    /// The verb as typed (`"tililix"` for a bare invocation), for messages.
    pub fn verb(&self) -> &'static str {
        match self {
            Invocation::Open(_) => "tililix",
            Invocation::Tab { .. } => "tab",
            Invocation::Split { .. } => "split",
            Invocation::Focus { .. } => "focus",
            Invocation::Close { .. } => "close",
            Invocation::Maximize { .. } => "maximize",
            Invocation::Rename { .. } => "rename",
            Invocation::List { .. } => "list",
            Invocation::Check => "check",
        }
    }
}

/// The wire (D-Bus) name of a positional value: its command-line spelling.
pub fn wire_name<T: ValueEnum>(value: T) -> String {
    value
        .to_possible_value()
        .expect("no variant is skipped")
        .get_name()
        .to_owned()
}

/// Parses a wire name back into its value; `None` for anything else.
pub fn from_wire<T: ValueEnum>(name: &str) -> Option<T> {
    T::from_str(name, false).ok()
}

/// A parse that ends the process: help or version (`code` 0, print on stdout)
/// or a usage error (`code` 2, print on stderr). `text` and `styled` (the same
/// with ANSI styles, for a terminal) end with a newline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub text: String,
    pub styled: String,
    pub code: u8,
}

impl Usage {
    /// A usage error: `error: <message>`, exit 2.
    fn error(message: impl std::fmt::Display) -> Self {
        Self::failure(|paint| format!("{}\n", paint.error(&message)))
    }

    /// A usage error (exit 2) rendered by `render` both plain and styled.
    fn failure(render: impl Fn(Paint) -> String) -> Self {
        Usage {
            text: render(Paint::PLAIN),
            styled: render(Paint::new(true)),
            code: 2,
        }
    }

    /// The text to print with `paint`: styled when colour is on.
    pub fn output(&self, paint: Paint) -> &str {
        if paint.is_on() {
            &self.styled
        } else {
            &self.text
        }
    }
}

/// One flag of the grammar, as the user types it.
struct Flag {
    /// The clap argument id.
    id: &'static str,
    spelling: &'static str,
    help: &'static str,
}

/// Every flag, in help order. Each command declares all of them, so a flag in
/// the wrong place still parses and then gets a precise "not used by" error;
/// a verb's help shows only the flags it uses.
const FLAGS: &[Flag] = &[
    Flag {
        id: "exec",
        spelling: "-e",
        help: "Run CMD instead of the shell. Everything after -e goes to CMD\n\
               unchanged. `-- CMD [ARGS]...` works the same way. CMD runs with\n\
               Tililix's environment and PATH, not your shell's.",
    },
    Flag {
        id: "cwd",
        spelling: "--cwd",
        help: "Start in DIR (default: the profile's directory, else where you run tililix)",
    },
    Flag {
        id: "profile",
        spelling: "--profile",
        help: "Use profile NAME",
    },
    Flag {
        id: "title",
        spelling: "--title",
        help: "Set the tab title (window and tab only)",
    },
    Flag {
        id: "clear",
        spelling: "--clear",
        help: "Remove the custom title: the tab shows its focused pane's title again",
    },
    Flag {
        id: "pane",
        spelling: "--pane",
        help: "Target pane: a pane id, or `focused` (default: the pane you are in,\n\
               from $TILILIX_PANE). A reattached tmux session keeps the TILILIX_PANE\n\
               it started with, so pass --pane explicitly inside tmux.",
    },
    Flag {
        id: "tab",
        spelling: "--tab",
        help: "Act on tab N of the target pane's window, counted from 1 as in `list tabs`",
    },
    Flag {
        id: "json",
        spelling: "--json",
        help: "Print machine-readable output (list only; format may change in v1)",
    },
];

/// The flags bare `tililix` uses.
const OPEN_FLAGS: &[&str] = &["cwd", "profile", "title", "exec"];

/// A verb: its name, its line in the help index, the flags it uses, and its
/// help-index group.
struct VerbSpec {
    name: &'static str,
    about: &'static str,
    flags: &'static [&'static str],
    group: &'static str,
}

/// Help-index groups, in order.
const GROUPS: &[&str] = &[
    "Open and close terminals",
    "Move around",
    "Name tabs",
    "Inspect",
];

/// Every verb, in help order.
const VERBS: &[VerbSpec] = &[
    VerbSpec {
        name: "tab",
        about: "Open a new tab next to the target pane and print its pane id",
        flags: &["pane", "cwd", "profile", "title", "exec"],
        group: "Open and close terminals",
    },
    VerbSpec {
        name: "split",
        about: "Split the target pane (right, down, or automatic) and print the new pane id",
        flags: &["pane", "cwd", "profile", "exec"],
        group: "Open and close terminals",
    },
    VerbSpec {
        name: "close",
        about: "Close the target pane, its tab, or its window",
        flags: &["pane"],
        group: "Open and close terminals",
    },
    VerbSpec {
        name: "focus",
        about: "Focus a neighbouring pane, a tab, or the target pane itself",
        flags: &["pane", "tab"],
        group: "Move around",
    },
    VerbSpec {
        name: "maximize",
        about: "Maximize the target pane, or restore its tab",
        flags: &["pane"],
        group: "Move around",
    },
    VerbSpec {
        name: "rename",
        about: "Rename the target pane's tab, or restore its automatic title",
        flags: &["pane", "tab", "clear"],
        group: "Name tabs",
    },
    VerbSpec {
        name: "list",
        about: "List panes, tabs, profiles, colour schemes, or key bindings",
        flags: &["json"],
        group: "Inspect",
    },
    VerbSpec {
        name: "check",
        about: "Check config.toml and report problems",
        flags: &[],
        group: "Inspect",
    },
];

/// Shown under every top-level help: the help ends with the examples (exit
/// codes are documented, not repeated here). Help text carries its ANSI
/// styles; clap strips them when it renders plain text.
fn after_help() -> String {
    let heading = |text: &str| Paint::new(true).paint(HEADING, text);
    format!(
        "{}
  tililix --cwd ~/src
  tililix split right -- ssh build-box
  tililix tab --cwd ~/src --title logs -e journalctl -f
  tililix list keys",
        heading("Examples:"),
    )
}

/// Flags that take a separate value: a `-e` or `--` right after one is that value.
const VALUE_FLAGS: &[&str] = &["--cwd", "--profile", "--title", "--pane", "--tab"];

/// The clap argument for `flag`, hidden when the command does not use it.
fn flag_arg(flag: &Flag, used: bool) -> Arg {
    let arg = Arg::new(flag.id).help(flag.help).hide(!used);
    match flag.id {
        // Declared only for help: `-e` and its argv are cut off before clap runs.
        "exec" => arg
            .short('e')
            .value_names(["CMD", "ARGS"])
            .num_args(1..)
            .value_parser(clap::value_parser!(OsString)),
        "json" | "clear" => arg.long(flag.id).action(ArgAction::SetTrue),
        "cwd" => arg
            .long("cwd")
            .value_name("DIR")
            .allow_hyphen_values(true)
            .value_parser(clap::value_parser!(PathBuf)),
        "profile" => arg
            .long("profile")
            .value_name("NAME")
            .allow_hyphen_values(true),
        "title" => arg
            .long("title")
            .value_name("TEXT")
            .allow_hyphen_values(true),
        "tab" => arg.long("tab").value_name("N").allow_hyphen_values(true),
        _ => arg.long(flag.id).value_name("ID").allow_hyphen_values(true),
    }
}

/// `-h`/`--help`, worded like the rest of the help.
fn help_arg() -> Arg {
    Arg::new("help")
        .short('h')
        .long("help")
        .action(ArgAction::Help)
        .help("Show help")
}

/// The one positional a verb takes, if any.
fn positional(verb: &str) -> Option<Arg> {
    let arg = |help: &'static str| Arg::new("positional").help(help);
    match verb {
        "split" => Some(
            arg("Where the new pane goes (default: along the pane's longer side)")
                .value_name("DIRECTION")
                .value_parser(EnumValueParser::<SplitDir>::new()),
        ),
        "focus" => Some(
            arg("The neighbour to focus (default: the target pane itself)")
                .value_name("DIRECTION")
                .value_parser(EnumValueParser::<FocusDir>::new()),
        ),
        "close" => Some(
            arg("What to close (default: pane)")
                .value_name("WHAT")
                .value_parser(EnumValueParser::<CloseWhat>::new()),
        ),
        "rename" => Some(
            arg("The new title (surrounding spaces are dropped; at most 128 characters)")
                .value_name("TITLE")
                .allow_hyphen_values(true),
        ),
        "list" => Some(
            arg("What to list (default: panes)")
                .value_name("WHAT")
                .value_parser(EnumValueParser::<ListWhat>::new()),
        ),
        _ => None,
    }
}

/// Examples shown in a verb's own help.
fn verb_examples(verb: &str) -> Option<String> {
    let example = match verb {
        "tab" => "tililix tab --cwd ~/src --title logs -e journalctl -f",
        "split" => "tililix split right -- ssh build-box",
        "focus" => "tililix focus --tab 2",
        "rename" => "tililix rename --tab 2 'build logs'",
        _ => return None,
    };
    Some(format!(
        "{}\n  {example}",
        Paint::new(true).paint(HEADING, "Example:")
    ))
}

/// The top-level help: commands grouped by what they do, then the options.
fn root_template() -> String {
    let paint = Paint::new(true);
    let command = |name: &str, about: &str| {
        // Padded outside the styles so the columns line up either way.
        let pad = " ".repeat(10usize.saturating_sub(name.len()));
        format!("  {}{pad}{about}\n", paint.paint(LITERAL, name))
    };
    let mut out = String::from("{about}\n\n{usage-heading} {usage}\n");
    for group in GROUPS {
        out.push_str(&format!(
            "\n{}\n",
            paint.paint(HEADING, format!("{group}:"))
        ));
        for verb in VERBS.iter().filter(|v| v.group == *group) {
            out.push_str(&command(verb.name, verb.about));
        }
    }
    out.push_str(&command("help", "Show help for a command"));
    out.push_str(&format!(
        "\n{}\n{{options}}{{after-help}}",
        paint.paint(HEADING, "Options:")
    ));
    out
}

/// The top-level usage lines, styled like clap's own.
fn root_usage() -> String {
    let paint = Paint::new(true);
    let line = |args: &str| {
        format!(
            "{} {}",
            paint.paint(LITERAL, "tililix"),
            paint.paint(style::PLACEHOLDER, args)
        )
    };
    format!(
        "{}\n       {}",
        line("[OPTIONS] [-e CMD [ARGS]...]"),
        line("<COMMAND> [OPTIONS]")
    )
}

/// The whole grammar.
fn command() -> Command {
    let verbs = VERBS.iter().map(|verb| {
        let mut cmd = Command::new(verb.name)
            .about(verb.about)
            .disable_help_flag(true)
            .args_override_self(true)
            .args(
                FLAGS
                    .iter()
                    .map(|f| flag_arg(f, verb.flags.contains(&f.id))),
            )
            .arg(help_arg());
        if let Some(arg) = positional(verb.name) {
            cmd = cmd.arg(arg);
        }
        if let Some(examples) = verb_examples(verb.name) {
            cmd = cmd.after_help(examples);
        }
        cmd
    });
    Command::new("tililix")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Opens a new Tililix window. If Tililix is already running, the window opens there.")
        .override_usage(root_usage())
        .help_template(root_template())
        .after_help(after_help())
        .styles(style::clap_styles())
        .disable_help_flag(true)
        .disable_version_flag(true)
        .args_override_self(true)
        .args(FLAGS.iter().map(|f| flag_arg(f, true)))
        .arg(help_arg())
        .arg(
            Arg::new("version")
                .short('V')
                .long("version")
                .action(ArgAction::Version)
                .help("Show the version"),
        )
        .subcommands(verbs)
}

/// Parses a command line (`args[0]` is the program name). `env_pane` is
/// `$TILILIX_PANE`, the default target of pane verbs.
///
/// # Errors
///
/// A [`Usage`] to print and exit with: help/version (0) or a usage error (2).
pub fn parse(args: Vec<OsString>, env_pane: Option<&OsStr>) -> Result<Invocation, Usage> {
    let (head, exec) = split_exec(args);
    let root = command().try_get_matches_from(head).map_err(clap_usage)?;
    let (verb, sub) = match root.subcommand() {
        Some((name, sub)) => (name, Some(sub)),
        None => ("tililix", None),
    };
    let levels: Vec<&ArgMatches> = std::iter::once(&root).chain(sub).collect();
    if levels.iter().any(|m| given(m, "exec")) {
        return Err(Usage::error(
            "-e takes the command as separate words: tililix -e CMD [ARGS]...",
        ));
    }
    let accepted = VERBS
        .iter()
        .find(|v| v.name == verb)
        .map_or(OPEN_FLAGS, |v| v.flags);
    for flag in FLAGS {
        let used = if flag.id == "exec" {
            exec.is_some()
        } else {
            levels.iter().any(|m| given(m, flag.id))
        };
        if used && !accepted.contains(&flag.id) {
            return Err(Usage::error(format!(
                "{} is not used by '{verb}'",
                flag.spelling
            )));
        }
    }
    if exec.as_ref().is_some_and(Vec::is_empty) {
        return Err(Usage::error("-e needs a command"));
    }
    // A flag after the verb comes later on the line, so it wins.
    let last = |id: &str| levels.iter().rev().find(|m| given(m, id)).copied();
    let string = |id: &str| last(id).and_then(|m| m.get_one::<String>(id).cloned());
    let spawn = SpawnOpts {
        argv: exec,
        cwd: last("cwd").and_then(|m| m.get_one::<PathBuf>("cwd").cloned()),
        profile: string("profile"),
        title: string("title")
            .map(|t| title_arg(&t))
            .transpose()?
            .flatten(),
    };
    let pane = string("pane");
    let target = || resolve_target(pane.as_deref(), env_pane);
    let sub = sub.unwrap_or(&root);
    Ok(match verb {
        "tab" => Invocation::Tab {
            target: target()?,
            spawn,
        },
        "split" => Invocation::Split {
            target: target()?,
            dir: sub.get_one("positional").copied(),
            spawn,
        },
        "focus" => {
            let dir = sub.get_one("positional").copied();
            let tab = string("tab").map(|n| parse_tab(&n)).transpose()?;
            if dir.is_some() && tab.is_some() {
                return Err(Usage::error("focus takes a direction or --tab, not both"));
            }
            Invocation::Focus {
                target: target()?,
                dir,
                tab,
            }
        }
        "close" => Invocation::Close {
            target: target()?,
            what: sub.get_one("positional").copied().unwrap_or_default(),
        },
        "maximize" => Invocation::Maximize { target: target()? },
        "rename" => {
            let title = sub.get_one::<String>("positional");
            let clear = levels.iter().any(|m| given(m, "clear"));
            let title = match (title, clear) {
                (Some(_), true) => {
                    return Err(Usage::error("rename takes a TITLE or --clear, not both"))
                }
                (None, false) => {
                    return Err(Usage::error(
                        "rename needs a TITLE, or --clear to restore the automatic title",
                    ))
                }
                (None, true) => None,
                (Some(title), false) => Some(title_arg(title)?.ok_or_else(|| {
                    Usage::error("the title is blank; use --clear to restore the automatic title")
                })?),
            };
            Invocation::Rename {
                target: target()?,
                tab: string("tab").map(|n| parse_tab(&n)).transpose()?,
                title,
            }
        }
        "list" => Invocation::List {
            what: sub.get_one("positional").copied().unwrap_or_default(),
            json: levels.iter().any(|m| m.get_flag("json")),
        },
        "check" => Invocation::Check,
        _ => Invocation::Open(spawn),
    })
}

/// Whether the command line itself set `id` (not a default).
fn given(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// Splits `args` at the first `-e` or `--` that is not a flag's value: clap
/// parses what comes before, everything after is the program's argv.
fn split_exec(args: Vec<OsString>) -> (Vec<OsString>, Option<Vec<OsString>>) {
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_os_str();
        if arg == "-e" || arg == "--" {
            let mut head = args;
            let tail = head.split_off(i + 1);
            head.pop();
            return (head, Some(tail));
        }
        i += if VALUE_FLAGS.iter().any(|flag| arg == *flag) {
            2
        } else {
            1
        };
    }
    (args, None)
}

/// `--pane` wins over a non-empty `$TILILIX_PANE`; neither is a usage error, never a guess.
fn resolve_target(flag: Option<&str>, env_pane: Option<&OsStr>) -> Result<Target, Usage> {
    if let Some(value) = flag {
        return parse_target(value).ok_or_else(|| {
            Usage::error(format!(
                "invalid pane '{value}': expected a pane id or 'focused'"
            ))
        });
    }
    match env_pane.filter(|value| !value.is_empty()) {
        Some(value) => value.to_str().and_then(parse_target).ok_or_else(|| {
            Usage::error(format!(
                "{PANE_VAR} is not a pane id: '{}'",
                value.to_string_lossy()
            ))
        }),
        None => Err(Usage::error(
            "not inside a Tililix pane; pass --pane ID or --pane focused",
        )),
    }
}

/// `focused` or a pane number (see [`positive`]).
fn parse_target(value: &str) -> Option<Target> {
    if value == "focused" {
        return Some(Target::Focused);
    }
    positive(value).map(Target::Pane)
}

/// A title under [`crate::tab::check_title`]'s rules; `None` when blank.
fn title_arg(title: &str) -> Result<Option<String>, Usage> {
    crate::tab::check_title(title).map_err(Usage::error)
}

/// A `--tab` value (see [`positive`]).
fn parse_tab(value: &str) -> Result<u32, Usage> {
    positive(value).ok_or_else(|| {
        Usage::error(format!(
            "invalid tab '{value}': expected a tab number, 1 or more"
        ))
    })
}

/// A decimal number of at least 1, digits only: no sign, no spaces.
fn positive(value: &str) -> Option<u32> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<u32>().ok().filter(|n| *n > 0)
}

/// Turns a clap error into our output: help and version pass through; an
/// unknown command gets clap's "did you mean" or the `-e` hint.
fn clap_usage(err: clap::Error) -> Usage {
    if err.kind() == ErrorKind::InvalidSubcommand {
        if let Some(ContextValue::String(name)) = err.get(ContextKind::InvalidSubcommand) {
            let similar = match err.get(ContextKind::SuggestedSubcommand) {
                Some(ContextValue::Strings(similar)) => similar.first().cloned(),
                _ => None,
            };
            return Usage::failure(|paint| {
                let hint = match &similar {
                    Some(verb) => format!(
                        "{} a similar command exists: '{}'",
                        paint.paint(HINT, "tip:"),
                        paint.paint(LITERAL, verb)
                    ),
                    None => format!(
                        "{} to run a program, use: {}",
                        paint.paint(HINT, "hint:"),
                        paint.paint(LITERAL, format!("tililix -e {name}"))
                    ),
                };
                let name = paint.paint(style::WARNING, name.as_str());
                format!(
                    "{}\n\n{hint}\n",
                    paint.error(format!("unknown command '{name}'"))
                )
            });
        }
    }
    let rendered = err.render();
    let styled = rendered.ansi().to_string();
    Usage {
        text: rendered.to_string(),
        styled,
        code: if err.use_stderr() { 2 } else { 0 },
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn args(words: &[&str]) -> Vec<OsString> {
        std::iter::once("tililix")
            .chain(words.iter().copied())
            .map(OsString::from)
            .collect()
    }

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    /// Parses inside pane 4 (`TILILIX_PANE=4`).
    fn ok(words: &[&str]) -> Invocation {
        parse(args(words), Some(OsStr::new("4")))
            .unwrap_or_else(|u| panic!("{words:?}: {}", u.text))
    }

    fn usage(words: &[&str]) -> Usage {
        parse(args(words), Some(OsStr::new("4"))).expect_err("expected a usage exit")
    }

    #[test]
    fn bare_tililix_opens_a_window() {
        assert_eq!(ok(&[]), Invocation::Open(SpawnOpts::default()));
    }

    #[test]
    fn each_verb_with_and_without_its_positional() {
        let t = Target::Pane(4);
        let none = SpawnOpts::default;
        let case =
            |words: &[&str], expected: Invocation| assert_eq!(ok(words), expected, "{words:?}");
        case(
            &["tab"],
            Invocation::Tab {
                target: t,
                spawn: none(),
            },
        );
        case(
            &["split"],
            Invocation::Split {
                target: t,
                dir: None,
                spawn: none(),
            },
        );
        case(
            &["split", "down"],
            Invocation::Split {
                target: t,
                dir: Some(SplitDir::Down),
                spawn: none(),
            },
        );
        case(
            &["focus"],
            Invocation::Focus {
                target: t,
                dir: None,
                tab: None,
            },
        );
        case(
            &["focus", "left"],
            Invocation::Focus {
                target: t,
                dir: Some(FocusDir::Left),
                tab: None,
            },
        );
        case(
            &["focus", "--tab", "2"],
            Invocation::Focus {
                target: t,
                dir: None,
                tab: Some(2),
            },
        );
        case(
            &["close"],
            Invocation::Close {
                target: t,
                what: CloseWhat::Pane,
            },
        );
        case(
            &["close", "window"],
            Invocation::Close {
                target: t,
                what: CloseWhat::Window,
            },
        );
        case(&["maximize"], Invocation::Maximize { target: t });
        case(
            &["list"],
            Invocation::List {
                what: ListWhat::Panes,
                json: false,
            },
        );
        case(
            &["list", "tabs"],
            Invocation::List {
                what: ListWhat::Tabs,
                json: false,
            },
        );
        case(
            &["list", "tabs", "--json"],
            Invocation::List {
                what: ListWhat::Tabs,
                json: true,
            },
        );
        case(
            &["list", "keys", "--json"],
            Invocation::List {
                what: ListWhat::Keys,
                json: true,
            },
        );
        case(&["check"], Invocation::Check);
    }

    #[test]
    fn exec_and_double_dash_pass_argv_verbatim() {
        let open = |argv: &[&str]| {
            Invocation::Open(SpawnOpts {
                argv: Some(os(argv)),
                ..SpawnOpts::default()
            })
        };
        assert_eq!(ok(&["-e", "vim", "--version"]), open(&["vim", "--version"]));
        assert_eq!(ok(&["--", "ls", "-la"]), open(&["ls", "-la"]));
        assert_eq!(
            ok(&["tab", "--title=-e", "-e", "vim"]),
            Invocation::Tab {
                target: Target::Pane(4),
                spawn: SpawnOpts {
                    argv: Some(os(&["vim"])),
                    title: Some("-e".into()),
                    ..SpawnOpts::default()
                },
            }
        );
        assert_eq!(
            ok(&["split", "right", "--", "ssh", "-e", "--", "x"]),
            Invocation::Split {
                target: Target::Pane(4),
                dir: Some(SplitDir::Right),
                spawn: SpawnOpts {
                    argv: Some(os(&["ssh", "-e", "--", "x"])),
                    ..SpawnOpts::default()
                },
            }
        );
    }

    #[test]
    fn an_empty_command_is_a_usage_error() {
        for words in [&["-e"][..], &["--"], &["tab", "-e"]] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(u.text.contains("-e needs a command"), "{}", u.text);
        }
    }

    #[test]
    fn an_unknown_command_suggests_a_verb_or_the_exec_hint() {
        let u = usage(&["htop"]);
        assert_eq!(u.code, 2);
        assert!(u.text.contains("unknown command 'htop'"), "{}", u.text);
        assert!(usage(&["xyzzy"])
            .text
            .contains("hint: to run a program, use: tililix -e xyzzy"));
        assert!(usage(&["splt"]).text.contains("'split'"));
    }

    #[test]
    fn non_utf8_is_allowed_only_in_exec_argv_and_cwd() {
        let bad = OsString::from_vec(vec![b'f', 0xff]);
        let with_bad = |words: &[&str]| {
            let mut a = args(words);
            a.push(bad.clone());
            parse(a, None)
        };
        assert_eq!(with_bad(&["--title"]).expect_err("non-UTF-8 title").code, 2);
        assert!(matches!(
            with_bad(&["-e", "printf"]),
            Ok(Invocation::Open(SpawnOpts { argv: Some(ref argv), .. })) if argv[1] == bad
        ));
        assert!(matches!(
            with_bad(&["--cwd"]),
            Ok(Invocation::Open(SpawnOpts { cwd: Some(_), .. }))
        ));
    }

    #[test]
    fn bad_positionals_and_pane_ids_are_usage_errors() {
        let u = usage(&["split", "left"]);
        assert_eq!(u.code, 2);
        assert!(
            u.text.contains("right") && u.text.contains("down"),
            "{}",
            u.text
        );
        for words in [
            &["maximize", "--pane", "abc"][..],
            &["maximize", "--pane", "0"],
            &["maximize", "--pane", "+3"],
        ] {
            assert_eq!(usage(words).code, 2, "{words:?}");
        }
    }

    #[test]
    fn pane_goes_before_or_after_the_verb_last_one_wins() {
        assert_eq!(
            ok(&["--pane", "7", "maximize"]),
            Invocation::Maximize {
                target: Target::Pane(7)
            }
        );
        assert_eq!(
            ok(&["maximize", "--pane=focused"]),
            Invocation::Maximize {
                target: Target::Focused
            }
        );
        assert_eq!(
            ok(&["maximize", "--pane", "2", "--pane", "3"]),
            Invocation::Maximize {
                target: Target::Pane(3)
            }
        );
    }

    #[test]
    fn a_pane_verb_outside_a_pane_needs_pane() {
        let u = parse(args(&["maximize"]), None).expect_err("no target");
        assert_eq!(u.code, 2);
        assert!(u
            .text
            .contains("not inside a Tililix pane; pass --pane ID or --pane focused"));
    }

    #[test]
    fn flags_a_verb_does_not_use_are_usage_errors() {
        for words in [
            &["--pane", "3"][..],
            &["split", "--title", "x"],
            &["maximize", "--json"],
            &["check", "--cwd", "/"],
        ] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(u.text.contains("is not used by"), "{}", u.text);
        }
    }

    #[test]
    fn focus_tab_takes_a_number_from_one() {
        let focus = |target, tab| Invocation::Focus {
            target,
            dir: None,
            tab: Some(tab),
        };
        assert_eq!(ok(&["focus", "--tab=3"]), focus(Target::Pane(4), 3));
        assert_eq!(
            ok(&["--tab", "1", "focus", "--pane", "focused"]),
            focus(Target::Focused, 1)
        );
        assert_eq!(
            ok(&["focus", "--tab", "1", "--tab", "5"]),
            focus(Target::Pane(4), 5)
        );
        for bad in ["0", "-1", "+2", "two", "", " 2", "99999999999"] {
            let u = usage(&["focus", "--tab", bad]);
            assert_eq!(u.code, 2, "{bad:?}");
            assert!(
                u.text.contains(&format!("invalid tab '{bad}'")),
                "{bad:?}: {}",
                u.text
            );
        }
        assert_eq!(usage(&["focus", "--tab"]).code, 2, "a value is required");
    }

    #[test]
    fn focus_tab_and_a_direction_are_exclusive() {
        for words in [
            &["focus", "left", "--tab", "2"][..],
            &["focus", "--tab", "2", "up"],
        ] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(
                u.text
                    .contains("focus takes a direction or --tab, not both"),
                "{}",
                u.text
            );
        }
    }

    #[test]
    fn tab_is_only_for_focus_and_rename() {
        for (words, verb) in [
            (&["tab", "--tab", "2"][..], "tab"),
            (&["split", "--tab", "2"], "split"),
            (&["maximize", "--tab", "2"], "maximize"),
            (&["list", "--tab", "1"], "list"),
            (&["--tab", "2"], "tililix"),
        ] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(
                u.text.contains(&format!("--tab is not used by '{verb}'")),
                "{}",
                u.text
            );
        }
    }

    fn rename(tab: Option<u32>, title: Option<&str>) -> Invocation {
        Invocation::Rename {
            target: Target::Pane(4),
            tab,
            title: title.map(str::to_owned),
        }
    }

    #[test]
    fn rename_sets_or_clears_the_title() {
        assert_eq!(ok(&["rename", "logs"]), rename(None, Some("logs")));
        assert_eq!(
            ok(&["rename", "  build logs "]),
            rename(None, Some("build logs"))
        );
        assert_eq!(ok(&["rename", "--clear"]), rename(None, None));
        assert_eq!(
            ok(&["rename", "--tab", "2", "x"]),
            rename(Some(2), Some("x"))
        );
        assert_eq!(ok(&["rename", "x", "--tab=3"]), rename(Some(3), Some("x")));
        assert_eq!(ok(&["--clear", "rename"]), rename(None, None));
        assert_eq!(ok(&["rename", "-x-"]), rename(None, Some("-x-")));
        assert_eq!(
            ok(&["rename", "x", "--pane", "focused"]),
            Invocation::Rename {
                target: Target::Focused,
                tab: None,
                title: Some("x".into()),
            }
        );
    }

    #[test]
    fn rename_takes_exactly_one_of_title_and_clear() {
        for (words, message) in [
            (&["rename"][..], "rename needs a TITLE, or --clear"),
            (&["rename", "x", "--clear"], "not both"),
            (&["rename", "--clear", "x"], "not both"),
            (&["rename", "   "], "the title is blank; use --clear"),
            (&["rename", ""], "the title is blank; use --clear"),
        ] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(u.text.contains(message), "{words:?}: {}", u.text);
        }
        assert_eq!(usage(&["rename", "a", "b"]).code, 2, "one TITLE only");
    }

    #[test]
    fn rename_refuses_control_characters_and_long_titles() {
        let long = "a".repeat(crate::tab::MAX_TITLE_CHARS + 1);
        for (title, message) in [
            ("a\x1b]0;x\x07", "control characters"),
            ("a\nb", "control characters"),
            (long.as_str(), "longer than 128 characters"),
        ] {
            let u = usage(&["rename", title]);
            assert_eq!(u.code, 2, "{title:?}");
            assert!(u.text.contains(message), "{title:?}: {}", u.text);
        }
        let at_limit = "é".repeat(crate::tab::MAX_TITLE_CHARS);
        assert_eq!(ok(&["rename", &at_limit]), rename(None, Some(&at_limit)));
    }

    #[test]
    fn rename_checks_its_tab_and_pane_like_the_other_verbs() {
        assert_eq!(usage(&["rename", "x", "--tab", "0"]).code, 2);
        let u = parse(args(&["rename", "x"]), None).expect_err("no target");
        assert!(u.text.contains("not inside a Tililix pane"), "{}", u.text);
    }

    #[test]
    fn clear_is_only_for_rename() {
        for (words, verb) in [
            (&["tab", "--clear"][..], "tab"),
            (&["focus", "--clear"], "focus"),
            (&["--clear"], "tililix"),
        ] {
            let u = usage(words);
            assert!(
                u.text.contains(&format!("--clear is not used by '{verb}'")),
                "{}",
                u.text
            );
        }
        assert!(usage(&["rename", "x", "--title", "y"])
            .text
            .contains("--title is not used by 'rename'"));
    }

    #[test]
    fn creation_titles_follow_the_same_rules() {
        let tab = |title: Option<&str>| Invocation::Tab {
            target: Target::Pane(4),
            spawn: SpawnOpts {
                title: title.map(str::to_owned),
                ..SpawnOpts::default()
            },
        };
        assert_eq!(ok(&["tab", "--title", " logs "]), tab(Some("logs")));
        assert_eq!(
            ok(&["tab", "--title", "  "]),
            tab(None),
            "blank sets no title"
        );
        assert_eq!(usage(&["tab", "--title", "a\x1bb"]).code, 2);
        assert_eq!(usage(&["--title", &"a".repeat(129)]).code, 2);
    }

    #[test]
    fn rename_help_shows_its_flags_and_example() {
        let help = usage(&["help", "rename"]).text;
        for part in [
            "[TITLE]",
            "--clear",
            "--tab <N>",
            "--pane",
            "tililix rename --tab 2",
        ] {
            assert!(help.contains(part), "{part}: {help}");
        }
        assert!(!help.contains("--cwd"), "{help}");
        let root = usage(&["--help"]).text;
        assert!(root.contains("\nName tabs:\n  rename    Rename"), "{root}");
    }

    #[test]
    fn focus_help_shows_tab_and_its_example() {
        let focus = usage(&["help", "focus"]).text;
        assert!(focus.contains("--tab <N>"), "{focus}");
        assert!(focus.contains("tililix focus --tab 2"), "{focus}");
        assert!(!usage(&["help", "split"]).text.contains("--tab"));
    }

    #[test]
    fn help_and_version_exit_zero() {
        for words in [&["--help"][..], &["-h"], &["help", "split"], &["-V"]] {
            assert_eq!(usage(words).code, 0, "{words:?}");
        }
        assert!(usage(&["help", "split"]).text.contains("down"));
        assert!(usage(&["help", "list"]).text.contains("tabs"));
        let root = usage(&["--help"]).text;
        assert!(
            root.trim_end().ends_with("tililix list keys"),
            "the help ends with the examples: {root}"
        );
        assert!(!root.contains("Exit codes"), "{root}");
    }

    #[test]
    fn a_verbs_help_shows_only_the_flags_it_uses() {
        let split = usage(&["help", "split"]).text;
        assert!(
            split.contains("--pane") && split.contains("--cwd"),
            "{split}"
        );
        assert!(
            !split.contains("--title") && !split.contains("--json"),
            "{split}"
        );
        let maximize = usage(&["maximize", "--help"]).text;
        assert!(
            !maximize.contains("--cwd") && !maximize.contains("-e <"),
            "{maximize}"
        );
    }

    #[test]
    fn pane_help_warns_about_stale_ids_inside_tmux() {
        let maximize = usage(&["maximize", "--help"]).text;
        assert!(maximize.contains("tmux"), "{maximize}");
    }

    #[test]
    fn wire_names_are_the_command_line_spellings() {
        assert_eq!(wire_name(SplitDir::Right), "right");
        assert_eq!(from_wire::<CloseWhat>("tab"), Some(CloseWhat::Tab));
        assert_eq!(from_wire::<FocusDir>("self"), None);
    }

    #[test]
    fn help_and_errors_are_plain_in_text_and_styled_in_styled() {
        for words in [
            &["--help"][..],
            &["help", "split"],
            &["xyzzy"],
            &["split", "--title", "x"],
            &["split", "--nope"],
        ] {
            let u = usage(words);
            assert!(!u.text.contains('\x1b'), "{words:?}: {}", u.text);
            assert!(u.styled.contains('\x1b'), "{words:?}: {}", u.styled);
            assert_eq!(u.output(Paint::PLAIN), u.text);
        }
        let root = usage(&["--help"]);
        assert!(
            root.text.contains("\nMove around:\n  focus     Focus"),
            "{}",
            root.text
        );
        assert!(
            root.styled.contains("\x1b[1m\x1b[32mMove around:"),
            "{}",
            root.styled
        );
        assert!(
            root.styled.contains("\x1b[1m\x1b[36mmaximize\x1b[0m"),
            "{}",
            root.styled
        );
        let error = usage(&["split", "--title", "x"]);
        assert!(
            error.styled.starts_with("\x1b[1m\x1b[31merror:\x1b[0m "),
            "{}",
            error.styled
        );
    }

    #[test]
    fn an_attached_exec_value_is_a_usage_error() {
        assert_eq!(usage(&["-evim"]).code, 2);
    }
}
