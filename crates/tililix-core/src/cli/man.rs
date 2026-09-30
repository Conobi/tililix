//! The `tililix(1)` man page: `clap_mangen` renders the parts the grammar
//! knows (synopsis, options, each command's arguments), the rest is written
//! here. One page for the whole tool; clap's `help` command gets none.

use clap::{Arg, Command};
use clap_mangen::roff::{bold, roman, Roff};
use clap_mangen::Man;

use super::{command, EXAMPLES, OPEN_FLAGS, VERBS};

/// The one-line summary after the name.
const SUMMARY: &str = "a tiling terminal emulator for Linux";

/// DESCRIPTION; blank lines separate paragraphs.
const DESCRIPTION: &str = "\
Tililix is a tiling terminal emulator. Run without a command, tililix opens \
a new window, in the running Tililix if there is one.

The commands drive the running Tililix from a shell. Most act on a target \
pane: the pane the shell runs in (from TILILIX_PANE), or the one given with \
--pane. tililix list shows the pane numbers. Options go before or after the \
command; a command refuses the options it does not use.

Everything after -e or -- is the program to run and its arguments, passed on \
unchanged.";

/// EXIT STATUS: code and meaning.
const EXIT_CODES: &[(&str, &str)] = &[
    ("0", "Success."),
    (
        "1",
        "The request failed: no such pane or profile, a bad directory, a \
         command not found, a refused request, or errors in the config file.",
    ),
    ("2", "Usage error."),
    ("3", "Tililix is not running, or there is no session bus."),
];

/// ENVIRONMENT: variable and meaning.
const ENVIRONMENT: &[(&str, &str)] = &[
    (
        "TILILIX_PANE",
        "Set in every pane to that pane's number: the default target of the \
         commands. A reattached tmux session keeps the value it started with, \
         so pass --pane inside tmux.",
    ),
    (
        "NO_COLOR",
        "When set and not empty, output is never coloured. Otherwise colour \
         is used on a terminal only.",
    ),
    (
        "RUST_LOG",
        "The log filter of a running Tililix, such as tililix=debug; logs go \
         to standard error or to the systemd journal.",
    ),
];

/// What `roff` writes before each rendered piece; the page keeps only the first.
const ROFF_PREAMBLE: &str = ".ie \\n(.g .ds Aq \\(aq\n.el .ds Aq '\n";

/// The page as roff source.
pub fn render() -> String {
    let root = page_command();
    let man = Man::new(root.clone()).title("TILILIX");
    let mut out = Vec::new();
    // Writing into a Vec cannot fail.
    let sections = man
        .render_title(&mut out)
        .and_then(|()| man.render_name_section(&mut out))
        .and_then(|()| man.render_synopsis_section(&mut out))
        .and_then(|()| man.render_description_section(&mut out))
        .and_then(|()| render_commands(&root, &mut out))
        .and_then(|()| man.render_options_section(&mut out));
    sections.expect("writing to a Vec");
    let mut roff = Roff::new();
    examples(&mut roff);
    table(&mut roff, "EXIT STATUS", EXIT_CODES);
    table(&mut roff, "ENVIRONMENT", ENVIRONMENT);
    roff.control("SH", ["FILES"]);
    roff.control("TP", []);
    roff.text([bold("~/.config/tililix/config.toml")]);
    roff.text([roman(
        "Settings, profiles, colour schemes and key bindings; under \
         $XDG_CONFIG_HOME instead when that is set. tililix check reports \
         its problems.",
    )]);
    roff.control("SH", ["SEE ALSO"]);
    roff.text([roman("tililix help COMMAND, "), bold("tmux"), roman("(1)")]);
    out.extend(roff.render().into_bytes());
    let page = String::from_utf8_lossy(&out);
    match page.split_once(ROFF_PREAMBLE) {
        Some((before, after)) => {
            format!(
                "{before}{ROFF_PREAMBLE}{}",
                after.replace(ROFF_PREAMBLE, "")
            )
        }
        None => page.into_owned(),
    }
}

/// The grammar as the page shows it: its own summary and description; the
/// top-level options are those of a bare `tililix`, no command lists `-h`,
/// and the help's `code` quotes become plain quotes (roff has no backticks).
fn page_command() -> Command {
    command()
        .about(SUMMARY)
        .long_about(DESCRIPTION)
        .mut_args(|arg| {
            let open = OPEN_FLAGS.contains(&arg.get_id().as_str());
            let meta = matches!(arg.get_id().as_str(), "help" | "version");
            plain_quotes(arg.hide(!open && !meta))
        })
        .mut_subcommands(|verb| {
            verb.mut_arg("help", |arg| arg.hide(true))
                .mut_args(plain_quotes)
        })
}

/// `arg` with the backticks of its help turned into single quotes.
fn plain_quotes(arg: Arg) -> Arg {
    let help = arg
        .get_help()
        .map(|help| help.to_string().replace('`', "'"));
    match help {
        Some(help) => arg.help(help),
        None => arg,
    }
}

/// COMMANDS: a subsection per visible verb with its usage, summary, and
/// arguments and options (clap_mangen's OPTIONS section, demoted).
fn render_commands(root: &Command, out: &mut Vec<u8>) -> std::io::Result<()> {
    let mut built = root.clone();
    built.build();
    let mut roff = Roff::new();
    roff.control("SH", ["COMMANDS"]);
    out.extend(roff.render().into_bytes());
    for verb in VERBS.iter().filter(|v| v.group.is_some()) {
        let sub = built
            .find_subcommand_mut(verb.name)
            .expect("every verb is a subcommand");
        let usage = sub.render_usage().to_string();
        let usage = usage.trim_start_matches("Usage: ").trim();
        let mut head = Roff::new();
        head.control("SS", [verb.name]);
        head.text([bold(usage)]);
        head.control("PP", []);
        head.text([roman(verb.about)]);
        out.extend(head.render().into_bytes());
        let mut options = Vec::new();
        Man::new(sub.clone()).render_options_section(&mut options)?;
        let options = String::from_utf8_lossy(&options);
        out.extend(
            options
                .lines()
                .filter(|line| !line.starts_with(".SH "))
                .flat_map(|line| [line, "\n"])
                .collect::<String>()
                .into_bytes(),
        );
    }
    Ok(())
}

/// EXAMPLES, as at the end of `tililix --help`.
fn examples(roff: &mut Roff) {
    roff.control("SH", ["EXAMPLES"]);
    for (i, example) in EXAMPLES.iter().enumerate() {
        if i > 0 {
            roff.control("br", []);
        }
        roff.text([roman(*example)]);
    }
}

/// A section of tagged paragraphs.
fn table(roff: &mut Roff, heading: &str, rows: &[(&str, &str)]) {
    roff.control("SH", [heading]);
    for (tag, text) in rows {
        roff.control("TP", []);
        roff.text([bold(*tag)]);
        roff.text([roman(*text)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::FLAGS;

    #[test]
    fn every_visible_verb_has_a_subsection_and_every_flag_appears() {
        let page = render();
        for verb in VERBS.iter().filter(|v| v.group.is_some()) {
            assert!(
                page.contains(&format!("\n.SS {}\n", verb.name)),
                "{}",
                verb.name
            );
        }
        for flag in FLAGS {
            // roff escapes the hyphens: `--cwd` is written `\-\-cwd`.
            let escaped = flag.spelling.replace('-', "\\-");
            assert!(page.contains(&escaped), "{}", flag.spelling);
        }
    }

    #[test]
    fn the_hand_written_sections_are_there_in_order() {
        let page = render();
        let at = |section: &str| {
            page.find(&format!("\n.SH {section}\n"))
                .unwrap_or_else(|| panic!("no {section}"))
        };
        let order = [
            "NAME",
            "SYNOPSIS",
            "DESCRIPTION",
            "COMMANDS",
            "OPTIONS",
            "EXAMPLES",
            "\"EXIT STATUS\"",
            "ENVIRONMENT",
            "FILES",
            "\"SEE ALSO\"",
        ];
        for pair in order.windows(2) {
            assert!(at(pair[0]) < at(pair[1]), "{pair:?}");
        }
        for (code, _) in EXIT_CODES {
            assert!(page.contains(&format!(".TP\n\\fB{code}\\fR\n")), "{code}");
        }
        for var in ["TILILIX_PANE", "NO_COLOR", "RUST_LOG"] {
            assert!(page.contains(&format!("\\fB{var}\\fR")), "{var}");
        }
        assert!(page.contains("config.toml"));
    }

    #[test]
    fn one_page_only_and_no_help_or_man_command() {
        let page = render();
        assert_eq!(
            page.matches("\n.TH ").count() + usize::from(page.starts_with(".TH ")),
            1
        );
        assert!(!page.contains("tililix\\-help"), "{page}");
        assert!(!page.contains(".SS help\n") && !page.contains(".SS man\n"));
        assert!(!page.contains('`') && !page.contains('\x1b'), "{page}");
        assert_eq!(page.matches(ROFF_PREAMBLE).count(), 1);
    }

    #[test]
    fn a_verb_lists_only_its_own_flags() {
        let page = render();
        let maximize = &page[page.find(".SS maximize").expect("maximize")..];
        let maximize = &maximize[..maximize.find(".SS rename").expect("rename")];
        assert!(maximize.contains("\\-\\-pane"), "{maximize}");
        assert!(!maximize.contains("\\-\\-cwd") && !maximize.contains("\\-\\-help"));
    }
}
