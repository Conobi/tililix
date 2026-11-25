//! The `tililix` command line: grammar, parsing, and the plain requests it yields.
//!
//! Parsing is pure and runs before any GTK or D-Bus code. Every capability is
//! a top-level verb; flags go before or after the verb and are then checked
//! against what that verb uses. `-e` and `--` end option parsing: they are cut
//! off by hand before clap runs, so the program's argv reaches `execve`
//! verbatim, flags included.

pub mod man;
pub mod offline;
pub mod panes;
pub mod request;
pub mod style;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use clap::builder::{EnumValueParser, PossibleValue, StringValueParser, TypedValueParser};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command, ValueEnum, ValueHint};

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

/// A shell `completions` prints the script for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

/// One parsed command line: a plain request, no I/O done yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// Bare `tililix`: open a window, in the running instance if there is one.
    /// `no_shaders` starts a new instance without custom shaders (refused while one runs).
    Open {
        spawn: SpawnOpts,
        no_shaders: bool,
    },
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
    /// Print the shell's completion registration script.
    Completions {
        shell: Shell,
    },
    /// Print the man page.
    Man,
}

impl Invocation {
    /// The verb as typed (`"tililix"` for a bare invocation), for messages.
    pub fn verb(&self) -> &'static str {
        match self {
            Invocation::Open { .. } => "tililix",
            Invocation::Tab { .. } => "tab",
            Invocation::Split { .. } => "split",
            Invocation::Focus { .. } => "focus",
            Invocation::Close { .. } => "close",
            Invocation::Maximize { .. } => "maximize",
            Invocation::Rename { .. } => "rename",
            Invocation::List { .. } => "list",
            Invocation::Check => "check",
            Invocation::Completions { .. } => "completions",
            Invocation::Man => "man",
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
        id: "no-shaders",
        spelling: "--no-shaders",
        help: "Start without custom shaders",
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
const OPEN_FLAGS: &[&str] = &["cwd", "profile", "title", "exec", "no-shaders"];

/// A verb: its name, its line in the help index, the flags it uses, and its
/// help-index group (`None`: hidden from the help and the man page).
struct VerbSpec {
    name: &'static str,
    about: &'static str,
    flags: &'static [&'static str],
    group: Option<&'static str>,
}

/// Help-index groups, in order.
const GROUPS: &[&str] = &[
    "Open and close terminals",
    "Move around",
    "Name tabs",
    "Inspect",
    "Shell integration",
];

/// The group clap's own `help` command is listed under.
const HELP_GROUP: &str = "Inspect";

/// Every verb, in help order.
const VERBS: &[VerbSpec] = &[
    VerbSpec {
        name: "tab",
        about: "Open a new tab next to the target pane and print its pane id",
        flags: &["pane", "cwd", "profile", "title", "exec"],
        group: Some("Open and close terminals"),
    },
    VerbSpec {
        name: "split",
        about: "Split the target pane (right, down, or automatic) and print the new pane id",
        flags: &["pane", "cwd", "profile", "exec"],
        group: Some("Open and close terminals"),
    },
    VerbSpec {
        name: "close",
        about: "Close the target pane, its tab, or its window",
        flags: &["pane"],
        group: Some("Open and close terminals"),
    },
    VerbSpec {
        name: "focus",
        about: "Focus a neighbouring pane, a tab, or the target pane itself",
        flags: &["pane", "tab"],
        group: Some("Move around"),
    },
    VerbSpec {
        name: "maximize",
        about: "Maximize the target pane, or restore its tab",
        flags: &["pane"],
        group: Some("Move around"),
    },
    VerbSpec {
        name: "rename",
        about: "Rename the target pane's tab, or restore its automatic title",
        flags: &["pane", "tab", "clear"],
        group: Some("Name tabs"),
    },
    VerbSpec {
        name: "list",
        about: "List panes, tabs, profiles, colour schemes, or key bindings",
        flags: &["json"],
        group: Some("Inspect"),
    },
    VerbSpec {
        name: "check",
        about: "Check config.toml and report problems",
        flags: &[],
        group: Some("Inspect"),
    },
    VerbSpec {
        name: "completions",
        about: "Print the completion script for bash, zsh or fish",
        flags: &[],
        group: Some("Shell integration"),
    },
    VerbSpec {
        name: "man",
        about: "Print the tililix(1) man page (roff)",
        flags: &[],
        group: None,
    },
];

/// Shown under every top-level help: the help ends with the examples (exit
/// codes are documented, not repeated here). Help text carries its ANSI
/// styles; clap strips them when it renders plain text.
fn after_help() -> String {
    let mut out = Paint::new(true).paint(HEADING, "Examples:");
    for example in EXAMPLES {
        out.push_str(&format!("\n  {example}"));
    }
    out
}

/// The examples of `tililix --help` and of the man page.
const EXAMPLES: &[&str] = &[
    "tililix --cwd ~/src",
    "tililix split right -- ssh build-box",
    "tililix tab --cwd ~/src --title logs -e journalctl -f",
    "tililix list keys",
];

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
            .value_hint(ValueHint::CommandName)
            .value_parser(clap::value_parser!(OsString)),
        "json" | "clear" | "no-shaders" => arg.long(flag.id).action(ArgAction::SetTrue),
        "cwd" => arg
            .long("cwd")
            .value_name("DIR")
            .value_hint(ValueHint::DirPath)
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
        "completions" => Some(
            arg("The shell to print the script for")
                .value_name("SHELL")
                .required(true)
                .value_parser(ShellParser),
        ),
        _ => None,
    }
}

/// Examples shown in a verb's own help.
fn verb_examples(verb: &str) -> Option<String> {
    let examples: &[&str] = match verb {
        "tab" => &["tililix tab --cwd ~/src --title logs -e journalctl -f"],
        "split" => &["tililix split right -- ssh build-box"],
        "focus" => &["tililix focus --tab 2"],
        "rename" => &["tililix rename --tab 2 'build logs'"],
        "completions" => &[
            "source <(tililix completions bash)     # in ~/.bashrc",
            "source <(tililix completions zsh)      # in ~/.zshrc",
            "tililix completions fish | source      # in ~/.config/fish/config.fish",
        ],
        _ => return None,
    };
    let heading = if examples.len() == 1 {
        "Example:"
    } else {
        "Examples:"
    };
    let mut out = Paint::new(true).paint(HEADING, heading);
    for example in examples {
        out.push_str(&format!("\n  {example}"));
    }
    Some(out)
}

/// The top-level help: commands grouped by what they do, then the options.
fn root_template() -> String {
    let paint = Paint::new(true);
    let width = VERBS.iter().map(|v| v.name.len()).max().unwrap_or(0) + 2;
    let command = |name: &str, about: &str| {
        // Padded outside the styles so the columns line up either way.
        let pad = " ".repeat(width.saturating_sub(name.len()));
        format!("  {}{pad}{about}\n", paint.paint(LITERAL, name))
    };
    let mut out = String::from("{about}\n\n{usage-heading} {usage}\n");
    for group in GROUPS {
        out.push_str(&format!(
            "\n{}\n",
            paint.paint(HEADING, format!("{group}:"))
        ));
        for verb in VERBS.iter().filter(|v| v.group == Some(*group)) {
            out.push_str(&command(verb.name, verb.about));
        }
        if *group == HELP_GROUP {
            out.push_str(&command("help", "Show help for a command"));
        }
    }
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

/// The whole grammar, as parsed and as shown in help. Every verb declares
/// every flag (unused ones hidden) so a misplaced flag gets a precise error.
pub fn command() -> Command {
    grammar(false)
}

/// The grammar for shell completion: a verb declares only the flags it uses,
/// so completion never offers a flag the verb would then refuse.
pub fn completion_command() -> Command {
    grammar(true)
}

/// The grammar, with each verb's unused flags hidden or, for `only_used`, left out.
fn grammar(only_used: bool) -> Command {
    let verbs = VERBS.iter().map(|verb| {
        let flags = FLAGS.iter().filter_map(|f| {
            let used = verb.flags.contains(&f.id);
            (used || !only_used).then(|| flag_arg(f, used))
        });
        let mut cmd = Command::new(verb.name)
            .about(verb.about)
            .hide(verb.group.is_none())
            .disable_help_flag(true)
            .args_override_self(true)
            .args(flags)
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
        .version(crate::version::cli_version())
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
    let no_shaders = levels.iter().any(|m| given(m, "no-shaders"));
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
        "completions" => Invocation::Completions {
            shell: shell_arg(
                sub.get_one::<String>("positional")
                    .expect("clap requires SHELL"),
            )?,
        },
        "man" => Invocation::Man,
        _ => Invocation::Open { spawn, no_shaders },
    })
}

/// Takes any word, so an unknown shell reaches [`shell_arg`] and its
/// suggestion, while help and completion still list the shells.
#[derive(Clone)]
struct ShellParser;

impl TypedValueParser for ShellParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &OsStr,
    ) -> Result<String, clap::Error> {
        StringValueParser::new().parse_ref(cmd, arg, value)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(
            Shell::value_variants()
                .iter()
                .filter_map(ValueEnum::to_possible_value),
        ))
    }
}

/// A shell name in any case; anything else is a usage error naming the
/// closest shell (clap's own matcher misses transpositions like `zhs`).
fn shell_arg(word: &str) -> Result<Shell, Usage> {
    if let Ok(shell) = Shell::from_str(word, true) {
        return Ok(shell);
    }
    let lower = word.to_lowercase();
    let similar = Shell::value_variants()
        .iter()
        .map(|shell| wire_name(*shell))
        .map(|name| (edit_distance(&lower, &name), name))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name);
    Err(Usage::failure(|paint| {
        let hint = match &similar {
            Some(name) => format!(
                "{} a similar shell exists: '{}'",
                paint.paint(HINT, "tip:"),
                paint.paint(LITERAL, name)
            ),
            None => format!(
                "{} the shells are bash, zsh and fish",
                paint.paint(HINT, "hint:")
            ),
        };
        let word = paint.paint(style::WARNING, word);
        format!(
            "{}\n\n{hint}\n",
            paint.error(format!("unknown shell '{word}'"))
        )
    }))
}

/// Edits (insert, delete, substitute, swap two neighbours) from `a` to `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Whether the command line itself set `id` (not a default).
fn given(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// Splits `args` at [`exec_cut`]: clap parses what comes before, everything
/// after is the program's argv.
fn split_exec(args: Vec<OsString>) -> (Vec<OsString>, Option<Vec<OsString>>) {
    match exec_cut(&args) {
        Some(cut) => {
            let mut head = args;
            let tail = head.split_off(cut + 1);
            head.pop();
            (head, Some(tail))
        }
        None => (args, None),
    }
}

/// The index of the first `-e` or `--` in `args` (`args[0]` is the program
/// name) that is not a flag's value: every word after it belongs to the
/// program `tililix` runs, never to `tililix` itself.
pub fn exec_cut(args: &[OsString]) -> Option<usize> {
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_os_str();
        if arg == "-e" || arg == "--" {
            return Some(i);
        }
        i += if VALUE_FLAGS.iter().any(|flag| arg == *flag) {
            2
        } else {
            1
        };
    }
    None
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
/// unknown command gets clap's "did you mean" or the `-e` hint; a missing
/// shell names the shells.
fn clap_usage(err: clap::Error) -> Usage {
    if err.kind() == ErrorKind::MissingRequiredArgument {
        if let Some(ContextValue::Strings(missing)) = err.get(ContextKind::InvalidArg) {
            if missing.iter().any(|arg| arg == "<SHELL>") {
                return Usage::error("completions needs a shell: bash, zsh or fish");
            }
        }
    }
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
        assert_eq!(
            ok(&[]),
            Invocation::Open {
                spawn: SpawnOpts::default(),
                no_shaders: false
            }
        );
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
        let open = |argv: &[&str]| Invocation::Open {
            spawn: SpawnOpts {
                argv: Some(os(argv)),
                ..SpawnOpts::default()
            },
            no_shaders: false,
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

    /// What a desktop launcher builds from `X-TerminalArgDir`, `X-TerminalArgTitle` and `X-TerminalArgExec`.
    #[test]
    fn launcher_style_open_parses_directory_title_and_command() {
        let want = Invocation::Open {
            spawn: SpawnOpts {
                argv: Some(os(&["cmd", "a", "b"])),
                cwd: Some(PathBuf::from("/some/dir")),
                title: Some("T".into()),
                ..SpawnOpts::default()
            },
            no_shaders: false,
        };
        let spellings: [&[&str]; 4] = [
            &["--cwd", "/some/dir", "--title", "T", "--", "cmd", "a", "b"],
            &["--cwd=/some/dir", "--title=T", "--", "cmd", "a", "b"],
            &["--cwd=/some/dir", "--title", "T", "-e", "cmd", "a", "b"],
            &["--title=T", "--cwd", "/some/dir", "--", "cmd", "a", "b"],
        ];
        for words in spellings {
            assert_eq!(ok(words), want, "{words:?}");
        }
    }

    #[test]
    fn launcher_style_open_without_a_command_is_a_plain_window() {
        let want = Invocation::Open {
            spawn: SpawnOpts {
                cwd: Some(PathBuf::from("/some/dir")),
                title: Some("T".into()),
                ..SpawnOpts::default()
            },
            no_shaders: false,
        };
        assert_eq!(ok(&["--cwd", "/some/dir", "--title", "T"]), want);
        assert_eq!(ok(&["--cwd=/some/dir", "--title=T"]), want);
    }

    #[test]
    fn a_directory_that_looks_like_the_exec_flag_stays_a_value() {
        for words in [
            &["--cwd", "-e", "--", "x"][..],
            &["--cwd=-e", "--", "x", "y"],
        ] {
            match ok(words) {
                Invocation::Open { spawn, .. } => {
                    assert_eq!(spawn.cwd, Some(PathBuf::from("-e")), "{words:?}");
                    assert!(
                        spawn.argv.as_ref().is_some_and(|a| a[0] == "x"),
                        "{words:?}"
                    );
                }
                other => panic!("{words:?}: {other:?}"),
            }
        }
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
            Ok(Invocation::Open { spawn: SpawnOpts { argv: Some(ref argv), .. }, .. }) if argv[1] == bad
        ));
        assert!(matches!(
            with_bad(&["--cwd"]),
            Ok(Invocation::Open {
                spawn: SpawnOpts { cwd: Some(_), .. },
                ..
            })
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
        assert!(
            root.contains("\nName tabs:\n  rename       Rename"),
            "{root}"
        );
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
    fn version_prints_the_build_version() {
        let out = usage(&["--version"]);
        assert_eq!(out.code, 0);
        assert_eq!(out.text, format!("tililix {}\n", crate::version::display()));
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
            root.text.contains("\nMove around:\n  focus        Focus"),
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

    #[test]
    fn completions_takes_one_of_three_shells_in_any_case() {
        for (word, shell) in [
            ("bash", Shell::Bash),
            ("zsh", Shell::Zsh),
            ("fish", Shell::Fish),
            ("BASH", Shell::Bash),
            ("Zsh", Shell::Zsh),
        ] {
            assert_eq!(
                ok(&["completions", word]),
                Invocation::Completions { shell },
                "{word}"
            );
        }
        assert_eq!(
            parse(args(&["completions", "fish"]), None),
            Ok(Invocation::Completions { shell: Shell::Fish }),
            "no pane needed"
        );
    }

    #[test]
    fn completions_without_a_known_shell_is_a_usage_error() {
        let u = usage(&["completions"]);
        assert_eq!(u.code, 2);
        assert!(
            u.text
                .contains("completions needs a shell: bash, zsh or fish"),
            "{}",
            u.text
        );
        for (bad, near) in [("zhs", "zsh"), ("bsah", "bash"), ("fihs", "fish")] {
            let u = usage(&["completions", bad]);
            assert_eq!(u.code, 2, "{bad}");
            assert!(
                u.text.contains(&format!("unknown shell '{bad}'")),
                "{}",
                u.text
            );
            assert!(
                u.text
                    .contains(&format!("tip: a similar shell exists: '{near}'")),
                "{}",
                u.text
            );
        }
        let u = usage(&["completions", "powershell"]);
        assert_eq!(u.code, 2);
        assert!(
            u.text.contains("hint: the shells are bash, zsh and fish"),
            "{}",
            u.text
        );
        assert_eq!(usage(&["completions", "bash", "zsh"]).code, 2);
    }

    #[test]
    fn completions_uses_no_flags() {
        for (words, flag) in [
            (&["completions", "bash", "--pane", "3"][..], "--pane"),
            (&["--json", "completions", "zsh"], "--json"),
            (&["completions", "fish", "-e", "vim"], "-e"),
        ] {
            let u = usage(words);
            assert_eq!(u.code, 2, "{words:?}");
            assert!(
                u.text
                    .contains(&format!("{flag} is not used by 'completions'")),
                "{}",
                u.text
            );
        }
    }

    #[test]
    fn completions_is_listed_in_the_help_index() {
        let root = usage(&["--help"]).text;
        assert!(
            root.contains("\nShell integration:\n  completions  Print"),
            "{root}"
        );
        let help = usage(&["help", "completions"]).text;
        assert!(help.contains("<SHELL>"), "{help}");
        assert!(help.contains("bash, zsh, fish"), "{help}");
        assert!(help.contains("source <(tililix completions zsh)"), "{help}");
    }

    #[test]
    fn the_completion_grammar_leaves_out_the_flags_a_verb_does_not_use() {
        let mut cmd = completion_command();
        cmd.build();
        let longs = |verb: &str| -> Vec<String> {
            cmd.find_subcommand(verb)
                .expect("a verb")
                .get_arguments()
                .filter_map(|a| a.get_long().map(str::to_owned))
                .collect()
        };
        assert_eq!(longs("split"), ["cwd", "profile", "pane", "help"]);
        assert_eq!(longs("maximize"), ["pane", "help"]);
        assert_eq!(longs("completions"), ["help"]);
        let root: Vec<_> = cmd.get_arguments().filter_map(|a| a.get_long()).collect();
        assert!(root.contains(&"pane") && root.contains(&"json"), "{root:?}");
        assert!(command()
            .find_subcommand("split")
            .expect("split")
            .get_arguments()
            .any(|a| a.get_long() == Some("title") && a.is_hide_set()));
    }

    #[test]
    fn man_is_a_hidden_verb_without_flags() {
        assert_eq!(ok(&["man"]), Invocation::Man);
        assert!(!usage(&["--help"]).text.contains("man "));
        let u = usage(&["man", "--pane", "1"]);
        assert_eq!(u.code, 2);
        assert!(u.text.contains("--pane is not used by 'man'"), "{}", u.text);
    }

    #[test]
    fn exec_cut_skips_flag_values() {
        let cut = |words: &[&str]| exec_cut(&args(words));
        assert_eq!(cut(&["split", "-e", "vim"]), Some(2));
        assert_eq!(cut(&["--", "ls"]), Some(1));
        assert_eq!(cut(&["tab", "--title", "-e", "--", "x"]), Some(4));
        assert_eq!(cut(&["--title=-e", "-e", "x"]), Some(2));
        assert_eq!(cut(&["split", "right"]), None);
        assert_eq!(cut(&["--pane", "--"]), None);
    }

    /// Shader paths come only from the config file and the profile editor: no
    /// spawn option, flag or subcommand may carry one. `--no-shaders` is a switch
    /// that takes no value.
    #[test]
    fn spawn_opts_carry_no_shader_path() {
        // Exhaustive on purpose: a new field fails to compile here and gets reviewed.
        let SpawnOpts {
            argv: _,
            cwd: _,
            profile: _,
            title: _,
        } = SpawnOpts::default();
        /// Fails on any argument or subcommand under `cmd` that names a shader.
        fn walk(cmd: &Command, path: &str) {
            for arg in cmd.get_arguments() {
                for name in [Some(arg.get_id().as_str()), arg.get_long()]
                    .into_iter()
                    .flatten()
                {
                    if name == "no-shaders" {
                        assert!(!arg.get_action().takes_values(), "{path}: {name}");
                        continue;
                    }
                    assert!(
                        !name.to_ascii_lowercase().contains("shader"),
                        "{path}: {name}"
                    );
                }
            }
            for sub in cmd.get_subcommands() {
                let path = format!("{path} {}", sub.get_name());
                assert!(!sub.get_name().contains("shader"), "{path}");
                walk(sub, &path);
            }
        }
        walk(&command(), "tililix");
        usage(&["--custom-shaders", "a.glsl"]);
    }

    #[test]
    fn no_shaders_is_for_a_bare_launch_only() {
        assert_eq!(
            ok(&["--no-shaders"]),
            Invocation::Open {
                spawn: SpawnOpts::default(),
                no_shaders: true,
            }
        );
        assert_eq!(
            ok(&["--no-shaders", "--cwd", "/tmp"]),
            Invocation::Open {
                spawn: SpawnOpts {
                    cwd: Some(PathBuf::from("/tmp")),
                    ..SpawnOpts::default()
                },
                no_shaders: true,
            }
        );
        assert!(usage(&["tab", "--no-shaders"])
            .text
            .contains("--no-shaders is not used by 'tab'"));
        assert!(usage(&["--no-shaders", "split"])
            .text
            .contains("--no-shaders is not used by 'split'"));
    }

    #[test]
    fn the_help_lists_no_shaders() {
        let root = usage(&["--help"]).text;
        assert!(
            root.contains("--no-shaders") && root.contains("Start without custom shaders"),
            "{root}"
        );
        assert!(!usage(&["help", "tab"]).text.contains("--no-shaders"));
    }
}
