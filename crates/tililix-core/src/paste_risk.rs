//! Paste policy: which clipboard contents deserve a warning before they reach the shell.
//!
//! [`assess`] looks for the "download a script and run it" pattern
//! (`curl … | sh` and its relatives) with a small shell-aware lexer. It is
//! not a shell parser: it knows quoting, escapes, line continuations,
//! comments, pipelines, `( … )` / `{ …; }` groups, redirections and
//! `$( … )` / `` `…` `` / `<( … )` / `>( … )` substitutions and `$IFS` as a
//! word separator, and nothing else.
//!
//! A paste counts as running a downloaded script when one of these holds:
//!
//! - a pipeline has a downloader (or a command, group or code string that
//!   contains one) before an interpreter or a root shell:
//!   `curl … | sudo -E bash -s --`, `wget -O- … |& sh`,
//!   `curl … | tee log | python3`, `{ curl …; } | sh`, `curl … | sudo -i`,
//!   or before an output substitution that runs one: `curl … | tee >(sh)`;
//! - an interpreter (including `eval`, `source` and `.`) gets a substitution
//!   that runs a downloader as an argument or redirection:
//!   `bash <(curl …)`, `sh -c "$(curl …)"`, `eval "$(wget -qO- …)"`,
//!   `. <(curl …)`, `bash <<< "$(curl …)"`;
//! - a substitution that runs a downloader is itself the command: `$(curl …)`;
//! - a shell's `-c` string or `eval`'s arguments do any of the above,
//!   including when single-quoted: `sh -c 'curl … | sh'`;
//! - a file a downloader saved (`-o`/`-O`/`--output…`, `>` redirect, or the
//!   URL's file name for wget, aria2c, fetch and `curl -O`), or one written
//!   from downloaded content (`| tee f`, `| gunzip > f`), is later run by an
//!   interpreter or by path: `curl -o i.sh … && sh i.sh`,
//!   `wget …/install.sh; chmod +x install.sh; ./install.sh`.
//!
//! Command words match on their basename, exactly and case-sensitively
//! (`/usr/bin/curl` is curl, `Curl` and `curlie` are not). Wrappers such as
//! `sudo`, `doas`, `env`, `command`, `nohup` and their options and
//! `NAME=value` assignments are skipped to find the real command.
//!
//! Known limits, all deliberate:
//!
//! - Text that is only data is not flagged: `echo "curl x | sh"`,
//!   `echo 'curl x | sh'`, comments, URLs that merely contain `sh`.
//! - Heredoc bodies are scanned as commands, so `cat <<EOF` around a
//!   `curl … | sh` line is flagged even though it only prints it. So is a
//!   paste wrapped in Markdown code fences: bash would run the backticks.
//! - A shell or interpreter fed by a downloader is flagged even when it only
//!   reads data (`curl … | bash script.sh`), except a language interpreter
//!   given inline code (`python3 -c …`, `perl -ne …`, `node -e …`), a
//!   shell whose `-c` string runs nothing that reads standard input as code
//!   (`sh -c 'cat'`), and `python… -m json.tool`.
//! - A saved file counts as run only as an interpreter's script operand,
//!   `source`/`.`'s operand or a command path, matched by the path as
//!   written (`./` aside): `sh ~/i.sh` does not run a saved `/tmp/i.sh`.
//! - Not detected: code routed through variables (`s=$(curl …); sh -c "$s"`,
//!   `curl … | "$SHELL"`), functions defined in the paste
//!   (`f() { curl x | sh; }; f`), aliases, `xargs`, `while read …; do eval …`
//!   loops, `git clone` + run, files saved by another program, PowerShell's
//!   `iex (iwr …)`, a `)` inside a `case` pattern within `$( … )`, and case
//!   variants of PowerShell names.
//! - Nesting deeper than [`MAX_DEPTH`] counts as a match.

/// The warning a paste deserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteRisk {
    /// Nothing to warn about.
    None,
    /// Runs a privilege escalation command on its own (see [`is_privileged_paste`]).
    Privileged,
    /// Downloads code and runs it; `privileged` when the paste also runs
    /// `sudo`, `doas`, `pkexec` or `run0` as a command. Fires with or
    /// without a newline.
    RemoteScript { privileged: bool },
}

/// Classifies a paste; a downloaded-script match outranks a privileged one.
pub fn assess(text: &str) -> PasteRisk {
    let mut scan = Scan::default();
    scan.text(text);
    if scan.remote {
        PasteRisk::RemoteScript {
            privileged: scan.privileged,
        }
    } else if is_privileged_paste(text) {
        PasteRisk::Privileged
    } else {
        PasteRisk::None
    }
}

/// Whether the paste runs a privilege escalation command on its own.
///
/// True only when the text both names `sudo`, `doas` or `pkexec` (plain
/// substring match) and holds a newline, as Tilix does: without a newline
/// the shell waits for the user to press Enter, so nothing runs unseen.
pub fn is_privileged_paste(text: &str) -> bool {
    const COMMANDS: &[&str] = &["sudo", "doas", "pkexec"];
    text.contains('\n') && COMMANDS.iter().any(|cmd| text.contains(cmd))
}

/// Deepest nesting of substitutions, groups and `-c` strings followed;
/// beyond it the paste is treated as a match rather than risk a stack overflow.
pub const MAX_DEPTH: usize = 32;

use std::collections::HashSet;

const DOWNLOADERS: &[&str] = &[
    "curl",
    "wget",
    "fetch",
    "aria2c",
    "http",
    "https",
    "iwr",
    "irm",
    "Invoke-WebRequest",
    "Invoke-RestMethod",
];

/// Downloaders that save to the URL's file name when given no output option.
const SAVES_BY_DEFAULT: &[&str] = &["wget", "fetch", "aria2c"];

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "ash", "csh", "tcsh", "yash", "pwsh",
];

/// Language interpreters; a version suffix (`python3.12`, `perl5.36`) also matches.
const LANGUAGES: &[&str] = &["python", "perl", "ruby", "node", "php"];

/// Builtins that execute their arguments or a file.
const EVALUATORS: &[&str] = &["eval", "source", ".", "iex", "Invoke-Expression"];

const PRIVILEGED: &[&str] = &["sudo", "doas", "pkexec", "run0"];

/// Commands that run the command that follows them (after their own options).
const WRAPPERS: &[&str] = &[
    "env", "command", "builtin", "exec", "nohup", "time", "nice", "ionice", "stdbuf", "timeout",
    "setsid", "chrt", "taskset", "busybox", "unbuffer",
];

/// Reserved words that may precede a command.
const RESERVED: &[&str] = &["!", "if", "then", "else", "elif", "do", "while", "until"];

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

fn is_downloader(name: &str) -> bool {
    DOWNLOADERS.contains(&name)
}

fn is_shell(name: &str) -> bool {
    SHELLS.contains(&name)
}

fn is_language(name: &str) -> bool {
    LANGUAGES.iter().any(|lang| {
        name.strip_prefix(lang)
            .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    })
}

fn is_interpreter(name: &str) -> bool {
    is_shell(name) || is_language(name) || EVALUATORS.contains(&name)
}

fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The file name a URL saves to, or `None` when it has no path.
fn url_file_name(word: &str) -> Option<&str> {
    let (_, rest) = word.split_once("://")?;
    let (_, path) = rest.split_once('/')?;
    let path = path.split(['?', '#']).next().unwrap_or(path);
    Some(basename(path)).filter(|name| !name.is_empty())
}

/// A shell word with quotes removed; substitutions are kept apart in `subs`.
#[derive(Debug, Default)]
struct Word {
    text: String,
    subs: Vec<Script>,
    /// Only unquoted `$IFS`s: bash drops the empty field, so no word remains.
    vanishes: bool,
}

#[derive(Debug, Default)]
struct Redirect {
    output: bool,
    target: Word,
}

/// A simple command, or a `( … )` / `{ …; }` group (`group` set) with its redirections.
#[derive(Debug, Default)]
struct Command {
    words: Vec<Word>,
    redirects: Vec<Redirect>,
    group: Option<Script>,
}

impl Command {
    fn is_empty(&self) -> bool {
        self.words.is_empty() && self.redirects.is_empty() && self.group.is_none()
    }

    fn all_words(&self) -> impl Iterator<Item = &Word> {
        self.words
            .iter()
            .chain(self.redirects.iter().map(|r| &r.target))
    }
}

/// Pipelines in order; `;`, `&`, `&&`, `||` and newlines all separate them.
#[derive(Debug, Default)]
struct Script {
    pipelines: Vec<Vec<Command>>,
    /// Set on an output process substitution `>( … )`: its standard input
    /// is what the enclosing command writes into it.
    output: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Eof,
    Paren,
    Backtick,
    Brace,
}

enum Delim {
    Pipe,
    Separator,
    Stop,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    depth: usize,
    too_deep: bool,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, depth: usize) -> Self {
        Self {
            s: text.as_bytes(),
            i: 0,
            depth,
            too_deep: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.s.get(self.i + offset).copied()
    }

    /// Parses a nested script, giving up on the rest of the input past [`MAX_DEPTH`].
    fn nested(&mut self, end: End) -> Script {
        if self.depth >= MAX_DEPTH {
            self.too_deep = true;
            self.i = self.s.len();
            return Script::default();
        }
        self.depth += 1;
        let script = self.script(end);
        self.depth -= 1;
        script
    }

    /// Parses pipelines up to `end` (or the end of input).
    fn script(&mut self, end: End) -> Script {
        let mut script = Script::default();
        loop {
            let mut pipeline = Vec::new();
            let mut after_pipe = false;
            let delim = loop {
                let (command, delim) = self.command(end, after_pipe);
                if !command.is_empty() {
                    pipeline.push(command);
                }
                match delim {
                    Delim::Pipe => after_pipe = true,
                    other => break other,
                }
            };
            if !pipeline.is_empty() {
                script.pipelines.push(pipeline);
            }
            if matches!(delim, Delim::Stop) {
                return script;
            }
        }
    }

    /// Skips spaces, tabs, carriage returns and line continuations.
    fn skip_blanks(&mut self) {
        while let Some(c) = self.peek() {
            match c {
                b' ' | b'\t' | b'\r' => self.i += 1,
                b'\\' if self.peek_at(1) == Some(b'\n') => self.i += 2,
                _ => break,
            }
        }
    }

    /// Parses one simple command or group, returning it with the delimiter
    /// that ended it; a newline right after `|` continues the pipeline.
    fn command(&mut self, end: End, after_pipe: bool) -> (Command, Delim) {
        let mut cmd = Command::default();
        loop {
            self.skip_blanks();
            let Some(c) = self.peek() else {
                return (cmd, Delim::Stop);
            };
            match c {
                b'#' => {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.i += 1;
                    }
                }
                b'\n' if after_pipe && cmd.is_empty() => self.i += 1,
                b'\n' | b';' => {
                    self.i += 1;
                    return (cmd, Delim::Separator);
                }
                b'&' if self.peek_at(1) == Some(b'>') => {
                    self.i += 1;
                    self.redirect(&mut cmd, end);
                }
                b'&' => {
                    self.i += if self.peek_at(1) == Some(b'&') { 2 } else { 1 };
                    return (cmd, Delim::Separator);
                }
                b'|' => {
                    return match self.peek_at(1) {
                        Some(b'|') => {
                            self.i += 2;
                            (cmd, Delim::Separator)
                        }
                        Some(b'&') => {
                            self.i += 2;
                            (cmd, Delim::Pipe)
                        }
                        _ => {
                            self.i += 1;
                            (cmd, Delim::Pipe)
                        }
                    };
                }
                b')' => {
                    self.i += 1;
                    let delim = if end == End::Paren {
                        Delim::Stop
                    } else {
                        Delim::Separator
                    };
                    return (cmd, delim);
                }
                b'`' if end == End::Backtick => {
                    self.i += 1;
                    return (cmd, Delim::Stop);
                }
                b'(' => {
                    self.i += 1;
                    if cmd.words.is_empty() && cmd.group.is_none() {
                        cmd.group = Some(self.nested(End::Paren));
                    } else {
                        // `name()` of a function definition.
                        self.skip_blanks();
                        if self.peek() == Some(b')') {
                            self.i += 1;
                        }
                    }
                }
                b'<' | b'>' if self.peek_at(1) != Some(b'(') => self.redirect(&mut cmd, end),
                _ => {
                    let word = self.word(end);
                    let at_start = cmd.words.is_empty() && cmd.group.is_none();
                    if at_start && word.subs.is_empty() && word.text == "{" {
                        cmd.group = Some(self.nested(End::Brace));
                    } else if at_start && end == End::Brace && word.text == "}" {
                        return (cmd, Delim::Stop);
                    } else if word.subs.is_empty()
                        && !word.text.is_empty()
                        && word.text.bytes().all(|b| b.is_ascii_digit())
                        && matches!(self.peek(), Some(b'<' | b'>'))
                    {
                        // File descriptor number of a redirection (`2>`).
                    } else if !word.vanishes {
                        cmd.words.push(word);
                    }
                }
            }
        }
    }

    /// Consumes a redirection operator at the cursor and its target word.
    fn redirect(&mut self, cmd: &mut Command, end: End) {
        let output = self.peek() == Some(b'>');
        while matches!(self.peek(), Some(b'<' | b'>' | b'&' | b'|' | b'-'))
            && self.peek_at(1) != Some(b'(')
        {
            self.i += 1;
        }
        self.skip_blanks();
        let target = self.word(end);
        cmd.redirects.push(Redirect { output, target });
    }

    /// Parses one word, removing quotes and escapes; an unquoted `$IFS`
    /// ends it, as the shell's field splitting would.
    fn word(&mut self, end: End) -> Word {
        let mut word = Word::default();
        let mut text = Vec::new();
        let mut quoted = false;
        let mut ifs = false;
        while let Some(c) = self.peek() {
            match c {
                b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' => break,
                b'<' | b'>' if self.peek_at(1) == Some(b'(') => {
                    self.i += 2;
                    let mut sub = self.nested(End::Paren);
                    sub.output = c == b'>';
                    word.subs.push(sub);
                }
                b'<' | b'>' => break,
                b'`' if end == End::Backtick => break,
                b'`' => {
                    self.i += 1;
                    word.subs.push(self.nested(End::Backtick));
                }
                b'\\' => {
                    match self.peek_at(1) {
                        Some(b'\n') | None => {}
                        Some(next) => {
                            quoted = true;
                            text.push(next);
                        }
                    }
                    self.i += 2;
                }
                b'\'' => {
                    quoted = true;
                    self.i += 1;
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        if c == b'\'' {
                            break;
                        }
                        text.push(c);
                    }
                }
                b'"' => {
                    quoted = true;
                    self.i += 1;
                    self.double_quoted(&mut word, &mut text);
                }
                b'$' => {
                    if let Some(len) = self.ifs_len() {
                        self.i += len;
                        ifs = true;
                        if text.is_empty() && word.subs.is_empty() {
                            continue;
                        }
                        break;
                    }
                    quoted |= self.peek_at(1) == Some(b'\'');
                    self.dollar(&mut word, &mut text);
                }
                _ => {
                    text.push(c);
                    self.i += 1;
                }
            }
        }
        word.vanishes = ifs && !quoted && text.is_empty() && word.subs.is_empty();
        word.text = String::from_utf8_lossy(&text).into_owned();
        word
    }

    /// Length of a `$IFS` or `${IFS}` at the cursor, `None` if there is none.
    fn ifs_len(&self) -> Option<usize> {
        let rest = &self.s[self.i..];
        if rest.starts_with(b"${IFS}") {
            Some(6)
        } else if rest.starts_with(b"$IFS")
            && !rest
                .get(4)
                .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_')
        {
            Some(4)
        } else {
            None
        }
    }

    /// Parses the inside of `"…"` into `text`, keeping substitutions in `word`.
    fn double_quoted(&mut self, word: &mut Word, text: &mut Vec<u8>) {
        while let Some(c) = self.peek() {
            match c {
                b'"' => {
                    self.i += 1;
                    return;
                }
                b'\\' => match self.peek_at(1) {
                    Some(b'\n') => self.i += 2,
                    Some(next @ (b'$' | b'`' | b'"' | b'\\')) => {
                        text.push(next);
                        self.i += 2;
                    }
                    _ => {
                        text.push(b'\\');
                        self.i += 1;
                    }
                },
                b'`' => {
                    self.i += 1;
                    word.subs.push(self.nested(End::Backtick));
                }
                b'$' => self.dollar(word, text),
                _ => {
                    text.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Handles `$( … )`, `$'…'`, `${…}` and a plain `$` at the cursor.
    fn dollar(&mut self, word: &mut Word, text: &mut Vec<u8>) {
        match self.peek_at(1) {
            Some(b'(') => {
                self.i += 2;
                word.subs.push(self.nested(End::Paren));
            }
            Some(b'\'') => {
                self.i += 2;
                while let Some(c) = self.peek() {
                    self.i += 1;
                    match c {
                        b'\'' => break,
                        b'\\' => {
                            if let Some(next) = self.peek() {
                                text.push(next);
                                self.i += 1;
                            }
                        }
                        _ => text.push(c),
                    }
                }
            }
            Some(b'{') => {
                let mut open = 0usize;
                while let Some(c) = self.peek() {
                    text.push(c);
                    self.i += 1;
                    match c {
                        b'{' => open += 1,
                        b'}' => {
                            open -= 1;
                            if open == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                text.push(b'$');
                self.i += 1;
            }
        }
    }
}

/// A command word found behind wrappers and assignments.
struct Resolved<'c> {
    /// Index of the command word in `Command::words`.
    index: usize,
    word: &'c Word,
    privileged: bool,
}

impl Resolved<'_> {
    fn name(&self) -> &str {
        basename(&self.word.text)
    }
}

/// Finds the command a simple command runs.
///
/// After a wrapper, options are skipped, and so is the word after an option
/// (its possible argument, as in `sudo -u root`) unless it names a command
/// this module knows or one of the `saved` files.
fn resolve<'c>(cmd: &'c Command, saved: Option<&HashSet<String>>) -> Option<Resolved<'c>> {
    let mut privileged = false;
    let mut after_wrapper = false;
    let mut after_option = false;
    for (index, word) in cmd.words.iter().enumerate() {
        let text = word.text.as_str();
        let name = basename(text);
        if is_assignment(text) || word.subs.is_empty() && RESERVED.contains(&text) {
            continue;
        }
        let known = || {
            is_downloader(name)
                || is_interpreter(name)
                || name == "su"
                || WRAPPERS.contains(&name)
                || PRIVILEGED.contains(&name)
                || saved.is_some_and(|s| s.contains(normalise_path(text)))
        };
        if after_wrapper && word.subs.is_empty() && !known() {
            if text.starts_with('-') {
                after_option = true;
                continue;
            }
            if after_option || text.starts_with(|c: char| c.is_ascii_digit()) {
                after_option = false;
                continue;
            }
        }
        if PRIVILEGED.contains(&name) || WRAPPERS.contains(&name) {
            privileged |= PRIVILEGED.contains(&name);
            after_wrapper = true;
            after_option = false;
            continue;
        }
        return Some(Resolved {
            index,
            word,
            privileged,
        });
    }
    None
}

/// Whether the command is a privilege wrapper left to start a root shell,
/// which reads its standard input as commands: `sudo -s`, `sudo -i`,
/// `doas -s`, or a bare `pkexec` or `run0`.
fn opens_root_shell(cmd: &Command) -> bool {
    let names = || cmd.words.iter().map(|w| basename(&w.text));
    if !names().any(|n| PRIVILEGED.contains(&n)) || resolve(cmd, None).is_some() {
        return false;
    }
    names().any(|n| matches!(n, "pkexec" | "run0"))
        || cmd.words.iter().any(|w| {
            matches!(w.text.as_str(), "--shell" | "--login") || short_cluster_has(&w.text, b"si")
        })
}

/// Whether running `script` runs a downloader anywhere, substitutions,
/// groups and code strings included; `depth` counts code strings entered.
fn runs_downloader(script: &Script, depth: usize) -> bool {
    script
        .pipelines
        .iter()
        .flatten()
        .any(|cmd| mentions_download(cmd, depth))
}

/// Whether the command's output may carry downloaded content.
fn mentions_download(cmd: &Command, depth: usize) -> bool {
    if cmd
        .group
        .as_ref()
        .is_some_and(|g| runs_downloader(g, depth))
        || cmd
            .all_words()
            .flat_map(|w| &w.subs)
            .any(|s| runs_downloader(s, depth))
    {
        return true;
    }
    let Some(r) = resolve(cmd, None) else {
        return false;
    };
    let name = r.name();
    is_downloader(name)
        || code_string(name, &cmd.words[r.index + 1..]).is_some_and(|code| {
            parse_code(&code, depth).is_none_or(|s| runs_downloader(&s, depth + 1))
        })
}

/// Parses a code string entered at `depth`; `None` when it nests too deep
/// to follow, which callers count as a match.
fn parse_code(code: &str, depth: usize) -> Option<Script> {
    if depth >= MAX_DEPTH {
        return None;
    }
    let mut parser = Parser::new(code, depth + 1);
    let script = parser.script(End::Eof);
    (!parser.too_deep).then_some(script)
}

/// Whether any command of `script` may run its standard input as code.
fn script_reads_code(script: &Script, depth: usize) -> bool {
    script
        .pipelines
        .iter()
        .flatten()
        .any(|cmd| reads_code(cmd, depth))
}

/// Whether the command, as a pipeline sink, may run its standard input as code.
///
/// Shells and interpreters do, except a language interpreter given inline
/// code (`python3 -c …`, `perl -ne …`), which reads stdin as data, and
/// `python -m json.tool`. A shell's `-c` string (or `eval`'s arguments)
/// reads it only when that code itself has such a command, or holds a
/// substitution, which might read it (`sh -c "$(cat)"`).
fn reads_code(cmd: &Command, depth: usize) -> bool {
    if let Some(group) = &cmd.group {
        return script_reads_code(group, depth);
    }
    if opens_root_shell(cmd) {
        return true;
    }
    let Some(r) = resolve(cmd, None) else {
        return false;
    };
    let name = r.name();
    let args = &cmd.words[r.index + 1..];
    if !is_interpreter(name) && name != "su" {
        return false;
    }
    let has_subs = args.iter().any(|w| !w.subs.is_empty());
    if is_language(name) {
        let json_tool = name.starts_with("python")
            && args
                .windows(2)
                .any(|w| w[0].text == "-m" && w[1].text == "json.tool");
        return !json_tool && (has_subs || !has_inline_code(name, args));
    }
    match code_string(name, args) {
        Some(code) => {
            has_subs || parse_code(&code, depth).is_none_or(|s| script_reads_code(&s, depth + 1))
        }
        None => true,
    }
}

/// Whether `word` is a short-option cluster (`-fsSL`) holding one of
/// `letters` among its leading letters.
fn short_cluster_has(word: &str, letters: &[u8]) -> bool {
    word.strip_prefix('-')
        .filter(|cluster| !cluster.starts_with('-'))
        .is_some_and(|cluster| {
            cluster
                .bytes()
                .take_while(u8::is_ascii_alphabetic)
                .any(|b| letters.contains(&b))
        })
}

/// The value of option `letter` in a short-option cluster such as `-fsSLo`,
/// `-ofile` or `-qO-`: the rest of the word, or `next` when the letter ends
/// the cluster.
fn short_option_value<'w>(word: &'w str, next: Option<&'w str>, letter: u8) -> Option<&'w str> {
    let cluster = word.strip_prefix('-').filter(|c| !c.starts_with('-'))?;
    for (k, b) in cluster.bytes().enumerate() {
        if b == letter {
            let rest = &cluster[k + 1..];
            return if rest.is_empty() { next } else { Some(rest) };
        }
        if !b.is_ascii_alphabetic() {
            return None;
        }
    }
    None
}

/// Whether a shell option word is a letters-only cluster holding `c`
/// (`-c`, `-lc`, `-ec`).
fn is_c_option(word: &Word) -> bool {
    let text = word.text.as_str();
    text.len() > 1
        && text.starts_with('-')
        && text[1..].bytes().all(|b| b.is_ascii_alphabetic())
        && text.contains('c')
}

/// Whether a language interpreter's options hand it code inline
/// (`python -c`, `perl -ne`, `ruby -e`, `node -e`/`-p`, `php -r`), which
/// leaves its standard input as data. Only the options before the first
/// operand count.
fn has_inline_code(name: &str, args: &[Word]) -> bool {
    let letters: &[u8] = if name.starts_with("python") {
        b"c"
    } else if name.starts_with("perl") {
        b"eE"
    } else if name.starts_with("ruby") {
        b"e"
    } else if name.starts_with("node") {
        b"ep"
    } else if name.starts_with("php") {
        b"rR"
    } else {
        return false;
    };
    args.iter()
        .map(|w| w.text.as_str())
        .take_while(|t| t.starts_with('-') && *t != "--")
        .any(|t| matches!(t, "--eval" | "--print") || short_cluster_has(t, letters))
}

/// Shell code a command hands over as a string: a shell's or `su`'s `-c`
/// argument, or the joined arguments of `eval`, `iex` and `Invoke-Expression`
/// (without arguments, the last two evaluate their pipeline input instead).
fn code_string(name: &str, args: &[Word]) -> Option<String> {
    if matches!(name, "iex" | "Invoke-Expression") && args.is_empty() {
        return None;
    }
    if matches!(name, "eval" | "iex" | "Invoke-Expression") {
        let code: Vec<&str> = args.iter().map(|w| w.text.as_str()).collect();
        return Some(code.join(" "));
    }
    if !is_shell(name) && name != "su" {
        return None;
    }
    if name == "su" {
        if let Some(code) = args.iter().find_map(|w| w.text.strip_prefix("--command=")) {
            return Some(code.to_owned());
        }
    }
    let pos = args
        .iter()
        .position(|w| is_c_option(w) || name == "su" && w.text == "--command")?;
    args[pos + 1..]
        .iter()
        .find(|w| !w.text.starts_with('-'))
        .map(|w| w.text.clone())
}

/// The script file an interpreter runs: its first operand after options.
///
/// `None` when inline code (`-c`, `-e`, …), a module (`python -m`) or code
/// string replaces it, and for `eval` and `su`, whose operands are not files.
/// Other words are only arguments (`python3 script.py data.txt`).
fn script_operand<'a>(name: &str, args: &'a [Word]) -> Option<&'a Word> {
    if matches!(name, "eval" | "iex" | "Invoke-Expression" | "su")
        || code_string(name, args).is_some()
        || has_inline_code(name, args)
    {
        return None;
    }
    let python = name.starts_with("python") && is_language(name);
    // Options whose value is the next word.
    let takes_value: &[&str] = if is_shell(name) {
        &["-o", "+o", "-O", "+O"]
    } else if python {
        &["-W", "-X"]
    } else if name.starts_with("node") {
        &["-r", "--require", "--import"]
    } else {
        &[]
    };
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.text.as_str();
        if text == "--" {
            return words.next();
        }
        if python && short_cluster_has(text, b"m") {
            return None;
        }
        if takes_value.contains(&text) {
            words.next();
        } else if !(text.starts_with('-') || (is_shell(name) && text.starts_with('+'))) {
            return Some(word);
        }
    }
    None
}

/// A saved file's path as later commands name it: leading `./` dropped, so
/// `i.sh` and `./i.sh` agree while `/tmp/i.sh` and `~/i.sh` stay distinct.
fn normalise_path(path: &str) -> &str {
    let mut path = path.trim();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches('/');
    }
    path
}

/// Walks a parsed paste in execution order, collecting what it would do.
#[derive(Default)]
struct Scan {
    remote: bool,
    privileged: bool,
    /// Paths (see [`normalise_path`]) of files holding downloaded content.
    saved: HashSet<String>,
    /// Code strings entered.
    depth: usize,
}

impl Scan {
    /// Parses and scans shell code at the current depth.
    fn text(&mut self, text: &str) {
        let mut parser = Parser::new(text, self.depth);
        let script = parser.script(End::Eof);
        self.remote |= parser.too_deep;
        self.script(&script);
    }

    /// Scans shell code handed over as a string (`sh -c '…'`, `eval …`).
    fn code_string(&mut self, text: &str) {
        if self.depth >= MAX_DEPTH {
            self.remote = true;
            return;
        }
        self.depth += 1;
        self.text(text);
        self.depth -= 1;
    }

    /// Follows downloaded content along each pipeline, then scans each command.
    fn script(&mut self, script: &Script) {
        for pipeline in &script.pipelines {
            let mut fed = false;
            for (k, cmd) in pipeline.iter().enumerate() {
                if fed {
                    if reads_code(cmd, self.depth) {
                        self.remote = true;
                    }
                    self.record_writes(cmd);
                }
                let mut outputs = cmd
                    .all_words()
                    .flat_map(|w| &w.subs)
                    .filter(|s| s.output)
                    .peekable();
                let last = k + 1 == pipeline.len();
                if last && outputs.peek().is_none() {
                    continue;
                }
                // Computed only when something downstream can use it.
                fed |= mentions_download(cmd, self.depth);
                if fed && outputs.any(|s| script_reads_code(s, self.depth)) {
                    self.remote = true;
                }
            }
            for cmd in pipeline {
                self.command(cmd);
            }
        }
    }

    fn command(&mut self, cmd: &Command) {
        if let Some(group) = &cmd.group {
            self.script(group);
        }
        for sub in cmd.all_words().flat_map(|w| &w.subs) {
            self.script(sub);
        }
        self.privileged |= opens_root_shell(cmd);
        let Some(r) = resolve(cmd, Some(&self.saved)) else {
            return;
        };
        let name = r.name().to_owned();
        self.privileged |= r.privileged || PRIVILEGED.contains(&name.as_str()) || name == "su";
        let args = &cmd.words[r.index + 1..];
        if r.word.subs.iter().any(|s| runs_downloader(s, self.depth)) {
            // `$(curl …)` as the command runs the download's output.
            self.remote = true;
        }
        if r.word.text.contains('/') && self.saved.contains(normalise_path(&r.word.text)) {
            self.remote = true;
        }
        if is_interpreter(&name) || name == "su" {
            self.interpreter(&name, cmd, args);
        }
        if is_downloader(&name) {
            self.record_saves(&name, cmd, args);
        }
    }

    /// Checks an interpreter for downloaded code in its arguments,
    /// redirections, script operand or code string.
    fn interpreter(&mut self, name: &str, cmd: &Command, args: &[Word]) {
        let feeds_download = args
            .iter()
            .chain(cmd.redirects.iter().map(|r| &r.target))
            .flat_map(|w| &w.subs)
            .any(|s| runs_downloader(s, self.depth));
        let runs_saved = script_operand(name, args)
            .is_some_and(|w| self.saved.contains(normalise_path(&w.text)));
        if feeds_download || runs_saved {
            self.remote = true;
        }
        if let Some(code) = code_string(name, args) {
            self.code_string(&code);
        }
    }

    /// Records the files a downloader command writes.
    ///
    /// wget, fetch and aria2c save to the URL's file name unless given an
    /// output option; curl only with `-O`/`--remote-name`. An output of `-`
    /// is standard output and saves nothing.
    fn record_saves(&mut self, name: &str, cmd: &Command, args: &[Word]) {
        let letter = if name == "wget" { b'O' } else { b'o' };
        let mut paths = Vec::new();
        let mut explicit = false;
        let mut remote_name = false;
        for (k, word) in args.iter().enumerate() {
            let text = word.text.as_str();
            let next = args.get(k + 1).map(|w| w.text.as_str());
            let value = if let Some(value) = ["--output=", "--output-document=", "--out="]
                .iter()
                .find_map(|prefix| text.strip_prefix(prefix))
            {
                Some(value)
            } else if matches!(
                text,
                "--output" | "--output-document" | "--out" | "-OutFile"
            ) {
                next
            } else {
                short_option_value(text, next, letter)
            };
            if let Some(value) = value {
                explicit = true;
                paths.push(value);
            }
            if name == "curl"
                && (short_cluster_has(text, b"O") || text.starts_with("--remote-name"))
            {
                remote_name = true;
            }
        }
        if remote_name || SAVES_BY_DEFAULT.contains(&name) && !explicit {
            paths.extend(args.iter().filter_map(|w| url_file_name(&w.text)));
        }
        paths.extend(
            cmd.redirects
                .iter()
                .filter(|r| r.output)
                .map(|r| r.target.text.as_str()),
        );
        for path in paths {
            self.save(path);
        }
    }

    /// Records the files a command fed downloaded content writes: `tee`'s
    /// operands and its own `>` redirections.
    fn record_writes(&mut self, cmd: &Command) {
        if let Some(r) = resolve(cmd, None).filter(|r| r.name() == "tee") {
            for word in &cmd.words[r.index + 1..] {
                if !word.text.starts_with('-') {
                    self.save(&word.text);
                }
            }
        }
        for redirect in cmd.redirects.iter().filter(|r| r.output) {
            self.save(&redirect.target.text);
        }
    }

    /// Records a file as holding downloaded content; `-` and `/dev/…` are not files.
    fn save(&mut self, path: &str) {
        let path = normalise_path(path);
        if !path.is_empty() && path != "-" && !path.starts_with("/dev/") {
            self.saved.insert(path.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOTE: PasteRisk = PasteRisk::RemoteScript { privileged: false };
    const REMOTE_PRIV: PasteRisk = PasteRisk::RemoteScript { privileged: true };

    fn check(cases: &[(&str, PasteRisk)]) {
        let failures: Vec<String> = cases
            .iter()
            .filter(|(text, want)| assess(text) != *want)
            .map(|(text, want)| format!("{text:?}: want {want:?}, got {:?}", assess(text)))
            .collect();
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    #[test]
    fn paste_risk_pipes_into_an_interpreter() {
        check(&[
            ("curl -fsSL https://example.com/install.sh | sh", REMOTE),
            ("curl https://x.io/i | bash", REMOTE),
            ("curl x|sh", REMOTE),
            ("curl x |& sh", REMOTE),
            ("curl x | zsh", REMOTE),
            ("curl x | fish", REMOTE),
            ("curl x | dash", REMOTE),
            ("curl x | ksh", REMOTE),
            ("curl x | csh", REMOTE),
            ("curl x | tcsh", REMOTE),
            ("curl x | python", REMOTE),
            ("curl x | python3", REMOTE),
            ("curl x | python3.12 -", REMOTE),
            ("curl x | perl", REMOTE),
            ("curl x | ruby", REMOTE),
            ("curl x | node", REMOTE),
            ("curl x | php", REMOTE),
            ("wget -qO- https://x/i.sh | sh", REMOTE),
            ("wget -O - x | bash -s -- --yes", REMOTE),
            ("fetch -o - x | sh", REMOTE),
            ("aria2c -o - x | sh", REMOTE),
            ("http GET x | sh", REMOTE),
            ("https x | sh", REMOTE),
            ("iwr https://x/i.ps1 | iex", REMOTE),
            ("Invoke-WebRequest x | Invoke-Expression", REMOTE),
            ("irm https://get.x | iex", REMOTE),
            ("curl x | tee /tmp/log | sh", REMOTE),
            ("curl x | gunzip | sh", REMOTE),
            ("curl x | /bin/sh", REMOTE),
            ("curl x | /usr/bin/env bash", REMOTE),
            ("curl x | env bash", REMOTE),
            ("curl x | env -i PATH=/bin bash", REMOTE),
            ("curl x | command bash", REMOTE),
            ("curl x | exec bash", REMOTE),
            ("curl x | nohup sh", REMOTE),
            ("curl x | timeout 60 sh", REMOTE),
            ("curl x | nice -n 5 bash", REMOTE),
            ("curl x | busybox sh", REMOTE),
            ("/usr/bin/curl x | sh", REMOTE),
            ("env curl x | sh", REMOTE),
            ("FOO=1 curl x | BAR=2 bash", REMOTE),
            ("curl x | source /dev/stdin", REMOTE),
            ("curl x | . /dev/stdin", REMOTE),
            ("curl x | (cd /tmp && bash)", REMOTE),
            ("{ curl x; } | bash", REMOTE),
            ("(curl x) | sh", REMOTE),
            ("echo \"$(curl x)\" | sh", REMOTE),
            ("cat <(curl x) | sh", REMOTE),
            ("if curl x | sh; then echo ok; fi", REMOTE),
            ("! curl x | sh", REMOTE),
            ("true && curl x | sh", REMOTE),
            ("echo start; curl x | sh; echo done", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_privileged_forms() {
        check(&[
            ("curl x | sudo bash", REMOTE_PRIV),
            ("curl x | sudo -E bash -s --", REMOTE_PRIV),
            ("curl x | sudo -u root bash", REMOTE_PRIV),
            ("curl x | sudo -E env PATH=$PATH bash", REMOTE_PRIV),
            ("curl x | doas sh", REMOTE_PRIV),
            ("curl x | pkexec bash", REMOTE_PRIV),
            ("curl x | run0 bash", REMOTE_PRIV),
            ("curl x | sudo /bin/sh", REMOTE_PRIV),
            ("sudo curl x | bash", REMOTE_PRIV),
            ("sudo bash -c \"$(curl -fsSL x)\"", REMOTE_PRIV),
            ("sudo bash <(curl x)", REMOTE_PRIV),
            ("curl x | bash\nsudo reboot\n", REMOTE_PRIV),
            ("curl x | sudo bash\n", REMOTE_PRIV),
            // Newline or not, the downloaded-script finding wins over plain sudo.
            ("curl x | bash\n", REMOTE),
            ("echo sudo; curl x | bash", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_substitutions_and_evaluators() {
        check(&[
            ("bash <(curl -s x)", REMOTE),
            ("sh <(wget -qO- x)", REMOTE),
            ("python3 <(curl x)", REMOTE),
            ("bash < <(curl x)", REMOTE),
            ("bash <<< \"$(curl x)\"", REMOTE),
            ("bash -c \"$(curl -fsSL x)\"", REMOTE),
            (
                "/bin/bash -c \"$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)\"",
                REMOTE,
            ),
            ("sh -c \"`curl x`\"", REMOTE),
            ("sh -c `curl x`", REMOTE),
            ("bash -ec \"$(curl x)\"", REMOTE),
            ("zsh -c \"$(wget x -O -)\"", REMOTE),
            ("python3 -c \"$(curl x)\"", REMOTE),
            ("perl -e \"$(curl x)\"", REMOTE),
            ("eval \"$(curl x)\"", REMOTE),
            ("eval `curl x`", REMOTE),
            ("eval $(curl x)", REMOTE),
            ("source <(curl x)", REMOTE),
            (". <(curl x)", REMOTE),
            ("source /dev/stdin <<< \"$(curl x)\"", REMOTE),
            ("$(curl x)", REMOTE),
            ("`curl x`", REMOTE),
            ("bash -c \"set -e; $(curl x); echo\"", REMOTE),
            ("bash <(echo hi; curl x)", REMOTE),
            ("bash <(curl x | gunzip)", REMOTE),
            ("eval \"$(echo \"$(curl x)\")\"", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_code_strings() {
        check(&[
            ("sh -c 'curl x | sh'", REMOTE),
            ("bash -c \"curl x | bash\"", REMOTE),
            ("sudo sh -c 'curl x | sh'", REMOTE_PRIV),
            ("eval 'curl x | sh'", REMOTE),
            ("eval curl x '|' sh", REMOTE),
            ("sh -c 'sh -c \"curl x | sh\"'", REMOTE),
            ("bash -lc 'eval \"$(curl x)\"'", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_continuations_and_obfuscation() {
        check(&[
            ("curl -fsSL \\\n  https://x/i.sh \\\n  | sh", REMOTE),
            ("curl x |\n  sh", REMOTE),
            ("curl x |\n\n sh", REMOTE),
            ("cu\\\nrl x | sh", REMOTE),
            ("curl x | \\bash", REMOTE),
            ("curl x | b''ash", REMOTE),
            ("curl x | \"bash\"", REMOTE),
            ("curl x | 'sh'", REMOTE),
            ("c\"ur\"l x | sh", REMOTE),
            ("curl x | $'bash'", REMOTE),
            ("curl x\t|\tsh", REMOTE),
            ("curl x | sh\r\n", REMOTE),
            ("curl x 2>/dev/null | sh", REMOTE),
            ("curl x 2>&1 | sh", REMOTE),
            ("curl -o- x &>/dev/null | sh", REMOTE),
            ("curl \"https://x/?a=1&b=2\" | sh", REMOTE),
            ("curl 'https://x/a b' | sh", REMOTE),
            ("curl ${URL} | sh", REMOTE),
            ("curl x | sh # just a comment", REMOTE),
            ("curl x | s\\h", REMOTE),
            ("curl x | sh -", REMOTE),
            ("curl x | { sh; }", REMOTE),
            ("(curl x | sh)", REMOTE),
            ("curl x | sudo -- bash", REMOTE_PRIV),
            ("curl x | sudo --preserve-env=PATH bash", REMOTE_PRIV),
            ("curl x | sudo -u \"$USER\" bash", REMOTE_PRIV),
            ("curl x | exec -a name bash", REMOTE),
            (
                "curl -LO https://x/app.AppImage && chmod +x app.AppImage && ./app.AppImage",
                REMOTE,
            ),
        ]);
    }

    #[test]
    fn paste_risk_download_then_run() {
        check(&[
            (
                "curl -o install.sh https://x/install.sh && sh install.sh",
                REMOTE,
            ),
            ("curl -fsSLo i.sh x && bash i.sh", REMOTE),
            ("curl --output=i.sh x; bash ./i.sh", REMOTE),
            ("curl --output /tmp/i.sh x\nbash /tmp/i.sh\n", REMOTE),
            ("curl -O https://x/get.sh && sh get.sh", REMOTE),
            ("curl -fsSLO https://x/get.sh && sh get.sh", REMOTE),
            ("curl x > i.sh && sh i.sh", REMOTE),
            ("curl x >> i.sh; . ./i.sh", REMOTE),
            (
                "wget https://x/install.sh; chmod +x install.sh; ./install.sh",
                REMOTE,
            ),
            ("wget -O setup.sh x && sudo bash setup.sh", REMOTE_PRIV),
            ("wget --output-document=s.sh x && source s.sh", REMOTE),
            (
                "curl -O https://bootstrap.pypa.io/get-pip.py && python3 get-pip.py",
                REMOTE,
            ),
            (
                "curl -o i.sh x && chmod +x i.sh && sudo -E ./i.sh",
                REMOTE_PRIV,
            ),
            ("curl -o /tmp/i.sh x && /tmp/i.sh", REMOTE),
            ("sh -c 'curl -o i.sh x' && sh i.sh", REMOTE),
            ("iwr x -OutFile i.ps1; pwsh ./i.ps1", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_not_flagged() {
        let none = PasteRisk::None;
        check(&[
            ("", none),
            ("ls -la", none),
            ("curl https://example.com", none),
            ("curl https://sh.rustup.rs", none),
            ("curl https://example.com/install.sh", none),
            ("curl -fsSL https://x/i.sh -o i.sh", none),
            ("curl x > install.sh", none),
            ("curl x | jq .", none),
            ("curl x | jq -r .bash", none),
            ("curl x | grep sh", none),
            ("curl x | grep -i bash", none),
            ("curl x | less", none),
            ("curl x | shellcheck -", none),
            ("curl x | bashtop", none),
            ("curl x | sha256sum", none),
            ("curl x | python3 -m json.tool", none),
            ("curl x | sudo tee /etc/apt/keyrings/x.asc", none),
            ("curl x || sh", none),
            ("curl x && sh", none),
            ("curl x; bash", none),
            ("curl x & sh", none),
            ("echo bash | wc", none),
            ("echo curl | sh", none),
            ("cat notes.txt | sh", none),
            ("bash script.sh", none),
            ("sh -c 'echo hi'", none),
            ("echo \"curl x | sh\"", none),
            ("echo 'curl x | sh'", none),
            ("printf '%s\\n' 'bash <(curl x)'", none),
            ("echo \"bash <(curl x)\"", none),
            ("# curl x | sh", none),
            ("ls # curl x | sh", none),
            ("echo \"$(curl x)\"", none),
            ("X=$(curl x)", none),
            ("diff <(curl a) <(curl b)", none),
            ("curl x | mycurl | grep sh", none),
            ("mycurl x | sh", none),
            ("curlie x | sh", none),
            ("CURL x | sh", none),
            ("curl x | BASH", none),
            ("curl x | Sh", none),
            ("git clone https://x/r.git && sh r/install.sh", none),
            ("curl -o data.json x && python3 process.py other.json", none),
            (
                "curl https://x/data.json | jq . && python3 process.py data.json",
                none,
            ),
            ("curl -o i.sh x && cat i.sh", none),
            ("wget https://x/install.sh && less install.sh", none),
            ("curl https://example.com/bash", none),
            ("echo bash-completion", none),
            ("apt install curl bash", none),
            ("man curl | sh-like-pager", none),
        ]);
    }

    #[test]
    fn paste_risk_root_shells() {
        check(&[
            ("curl x | sudo -s", REMOTE_PRIV),
            ("curl x | sudo -i", REMOTE_PRIV),
            ("curl x | sudo -E -s", REMOTE_PRIV),
            ("curl x | sudo su", REMOTE_PRIV),
            ("curl x | sudo su -", REMOTE_PRIV),
            ("curl x | su", REMOTE_PRIV),
            ("curl x | su -", REMOTE_PRIV),
            ("curl x | su -c 'sh'", REMOTE_PRIV),
            ("curl x | doas -s", REMOTE_PRIV),
            ("curl x | sudo -u root -s", REMOTE_PRIV),
            ("curl x | pkexec", REMOTE_PRIV),
            ("curl x | run0", REMOTE_PRIV),
            ("su -c 'curl x | sh'", REMOTE_PRIV),
        ]);
    }

    #[test]
    fn paste_risk_downloads_hidden_in_code_strings_and_files() {
        check(&[
            ("sh -c \"curl x\" | sh", REMOTE),
            ("bash -c 'wget -qO- x' | bash", REMOTE),
            ("eval curl x | sh", REMOTE),
            ("curl x | tee >(sh)", REMOTE),
            ("curl x | tee >(sh) >/dev/null", REMOTE),
            ("curl x > >(bash)", REMOTE),
            ("curl -o >(sh) x", REMOTE),
            ("curl x | tee >(sudo bash)", REMOTE_PRIV),
            ("curl x | sudo tee /x && sh /x", REMOTE_PRIV),
            ("curl x | tee /x >/dev/null && sudo bash /x", REMOTE_PRIV),
            ("curl x | tee -a i.sh; bash i.sh", REMOTE),
            ("curl x | gunzip > i.sh && sh i.sh", REMOTE),
            ("curl$IFS'x'|sh", REMOTE),
            ("curl${IFS}x|sh", REMOTE),
            ("curl$IFS$IFS'x'|sh", REMOTE),
            ("curl x |$IFS'sh'", REMOTE),
            ("$IFS curl x | sh", REMOTE),
            ("${IFS}curl x|sh", REMOTE),
            ("curl x | $IFS sh", REMOTE),
            ("curl x | ${IFS} ${IFS} bash", REMOTE),
            ("curl x | sh -c 'sh'", REMOTE),
            ("curl x | sh -c 'cat | sh'", REMOTE),
            ("curl x | bash -c 'source /dev/stdin'", REMOTE),
            ("curl x | sh -c \"$(cat)\"", REMOTE),
            ("curl x | eval \"$(cat)\"", REMOTE),
            ("curl x | python3 -c \"$(cat)\"", REMOTE),
            ("curl x | bash script.sh", REMOTE),
            ("curl -o i.sh x && sh ./i.sh", REMOTE),
            ("curl -o ./i.sh x && sh i.sh", REMOTE),
            ("curl -o i.sh x && bash -o pipefail i.sh", REMOTE),
            ("curl -o i.sh x && bash -- i.sh", REMOTE),
            ("wget -O run.sh https://x/install.sh && bash run.sh", REMOTE),
            ("wget -qOrun.sh https://x/install.sh && bash run.sh", REMOTE),
            ("wget -o log https://x/i.sh && sh i.sh", REMOTE),
        ]);
    }

    #[test]
    fn paste_risk_data_is_not_code() {
        let none = PasteRisk::None;
        check(&[
            (
                "curl x | python3 -c 'import sys, json; print(json.load(sys.stdin))'",
                none,
            ),
            ("curl x | python -c 'print(1)'", none),
            (
                "curl x | node -e 'process.stdin.pipe(process.stdout)'",
                none,
            ),
            ("curl x | node --eval 'x'", none),
            ("curl x | perl -ne 'print if /a/'", none),
            ("curl x | perl -pe 's/a/b/'", none),
            ("curl x | perl -e 'print <STDIN>'", none),
            ("curl x | ruby -e 'puts STDIN.read'", none),
            ("curl x | php -r 'echo 1;'", none),
            ("curl x | sh -c 'cat'", none),
            ("curl x | bash -c 'wc -l'", none),
            ("curl x | eval echo hi", none),
            ("curl x | env -i", none),
            ("curl x | sudo -u root tee /x", none),
            ("curl x | tee log.txt; cat log.txt", none),
            (
                "wget https://x/data.txt && python3 script.py data.txt",
                none,
            ),
            ("curl -o d.sh x && bash run.sh d.sh", none),
            ("curl -o i.sh x && sh -c 'echo' i.sh", none),
            (
                "wget https://x/install.sh -O notes.txt && sh install.sh",
                none,
            ),
            (
                "wget -qO- https://x/install.sh > /dev/null; sh install.sh",
                none,
            ),
            ("wget -O - https://x/i.sh; sh i.sh", none),
            ("wget -O- https://x/i.sh; sh i.sh", none),
            ("curl -o /tmp/i.sh x && sh ~/x/i.sh", none),
            ("curl -o /tmp/i.sh x && sh i.sh", none),
            ("curl -o i.sh x && python3 -m venv i.sh", none),
            ("echo $IFS", none),
            // A quoted `$IFS` is a real (empty) command word, not nothing.
            ("curl x | \"$IFS\" sh", none),
        ]);
    }

    #[test]
    fn paste_risk_is_linear_on_adversarial_pastes() {
        // Many saved files checked by many interpreter runs: quadratic
        // before saved files were a set (a 1.7 MB paste took over 100 s).
        // Timed as a ratio, not against a wall clock, so a loaded machine
        // slows both sizes alike: 4x the paste costs about 4x when linear,
        // 16x when quadratic. The fastest of three runs drops one-off stalls.
        use std::time::{Duration, Instant};
        fn paste(scale: usize) -> String {
            let mut text: String = (0..6_250 * scale)
                .map(|k| format!("wget https://x/a{k}.sh;"))
                .collect();
            text.push_str(&"sh a b c d e f g h i j k;".repeat(2_500 * scale));
            text
        }
        fn fastest(text: &str) -> Duration {
            (0..3)
                .map(|_| {
                    let start = Instant::now();
                    assert_eq!(assess(text), PasteRisk::None);
                    start.elapsed()
                })
                .min()
                .expect("three runs")
        }
        let (small, large) = (fastest(&paste(1)), fastest(&paste(4)));
        let ratio = large.as_secs_f64() / small.as_secs_f64();
        assert!(
            ratio < 8.0,
            "4x the paste took {ratio:.1}x ({small:?} -> {large:?})"
        );
    }

    #[test]
    fn paste_risk_falls_back_to_privileged() {
        check(&[
            ("sudo apt update\n", PasteRisk::Privileged),
            ("curl x | sudo tee /etc/x\n", PasteRisk::Privileged),
            ("sudo apt update", PasteRisk::None),
            ("echo 'curl x | sh'\nsudo ls\n", PasteRisk::Privileged),
        ]);
    }

    #[test]
    fn paste_risk_survives_malformed_input() {
        check(&[
            ("curl x | sh '", REMOTE),
            ("curl x | sh \"", REMOTE),
            ("bash -c \"$(curl x", REMOTE),
            ("bash <(curl x", REMOTE),
            ("eval `curl x", REMOTE),
            ("{ curl x | sh", REMOTE),
            ("curl x | (sh", REMOTE),
            ("\\", PasteRisk::None),
            ("$", PasteRisk::None),
            ("${", PasteRisk::None),
            ("$'", PasteRisk::None),
            (")))", PasteRisk::None),
            ("}}} |||", PasteRisk::None),
            ("<<<<>>>>", PasteRisk::None),
            ("\u{feff}é curl", PasteRisk::None),
        ]);
    }

    #[test]
    fn paste_risk_deep_nesting_is_flagged_without_overflow() {
        let deep = format!("{}{}", "$(".repeat(10_000), ")".repeat(10_000));
        assert_eq!(assess(&deep), REMOTE);
        let deep_eval = format!("{}true", "eval ".repeat(200));
        assert_eq!(assess(&deep_eval), REMOTE);
        let nested_c = (0..3).fold(String::from("curl x | sh"), |code, _| {
            format!("sh -c {}", shell_quote(&code))
        });
        assert_eq!(assess(&nested_c), REMOTE);
        let shallow = format!("echo {}hi{}", "$(".repeat(5), ")".repeat(5));
        assert_eq!(assess(&shallow), PasteRisk::None);
    }

    #[test]
    fn paste_risk_handles_large_pastes() {
        let log = "2026-10-14 INFO fetched https://example.com/bash ok\n".repeat(50_000);
        assert_eq!(assess(&log), PasteRisk::None);
        let hidden = format!("{log}curl x | sh\n");
        assert_eq!(assess(&hidden), REMOTE);
    }

    fn shell_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    #[test]
    fn privileged_paste_sudo_with_newline() {
        assert!(is_privileged_paste("sudo apt update\n"));
        assert!(is_privileged_paste("echo hi\nsudo rm -rf /\n"));
    }

    #[test]
    fn privileged_paste_doas_pkexec() {
        assert!(is_privileged_paste("doas pacman -S foo\n"));
        assert!(is_privileged_paste("pkexec visudo\n"));
    }

    #[test]
    fn privileged_paste_no_newline_is_safe() {
        assert!(!is_privileged_paste("sudo apt update"));
        assert!(!is_privileged_paste("doas ls"));
    }

    #[test]
    fn privileged_paste_no_command_is_safe() {
        assert!(!is_privileged_paste("echo hello\nworld\n"));
        assert!(!is_privileged_paste("ls -la\n"));
    }
}
