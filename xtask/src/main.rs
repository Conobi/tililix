//! `cargo xtask <command>`: the registration table and the process entry point.

use std::io::{stderr, stdout};
use std::process::ExitCode;

use xtask::cli::{dispatch, Command};
use xtask::{diacritics, fetch_test_data, gen_unicode, refresh_emoji_vs};

/// Every subcommand, in `help` order.
const COMMANDS: &[Command] = &[
    Command {
        name: "gen-unicode",
        usage: gen_unicode::USAGE,
        summary: gen_unicode::SUMMARY,
        run: gen_unicode::run,
    },
    Command {
        name: "refresh-emoji-vs",
        usage: refresh_emoji_vs::USAGE,
        summary: refresh_emoji_vs::SUMMARY,
        run: refresh_emoji_vs::run,
    },
    Command {
        name: "fetch-test-data",
        usage: fetch_test_data::USAGE,
        summary: fetch_test_data::SUMMARY,
        run: fetch_test_data::run,
    },
    Command {
        name: "diacritics",
        usage: diacritics::USAGE,
        summary: diacritics::SUMMARY,
        run: diacritics::run,
    },
];

/// Runs the subcommand named by the first argument; the exit code is the subcommand's (2 for a usage error).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(dispatch(COMMANDS, &args, &mut stdout(), &mut stderr()))
}
