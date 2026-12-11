//! What the agent learns about the host session besides its own environment.
//!
//! `flatpak-spawn --host` hands the agent the environment of the Flatpak
//! session helper, not the user's login environment; the systemd user manager
//! holds the latter. Everything here is bounded in time and size and fails to
//! "nothing learned", never to a refused start.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Variables kept from one `show-environment` answer.
pub const MAX_VARS: usize = 1024;
/// Longest value kept, in bytes.
pub const MAX_VALUE: usize = 64 * 1024;
/// Most output read from a helper command, in bytes.
pub const MAX_OUTPUT: usize = 1024 * 1024;

/// Runs `program` and returns its stdout when it exits successfully within
/// `timeout` with at most [`MAX_OUTPUT`] bytes; `None` otherwise (the child
/// is killed at the deadline). stdin and stderr are closed.
pub fn run_bounded(program: &OsStr, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("tililix-agent-helper".into())
        .spawn(move || {
            let mut text = Vec::new();
            let _ = stdout.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut text);
            let _ = tx.send(text);
        })
        .ok()?;
    let Ok(bytes) = rx.recv_timeout(timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let status = child.wait().ok()?;
    (status.success() && bytes.len() <= MAX_OUTPUT)
        .then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Parses the output of `systemctl --user show-environment`: one `NAME=value`
/// per line, a value with special characters written `$'…'`. Lines that do not
/// parse, names that are not identifiers and over-long values are skipped.
pub fn parse_show_environment(text: &str) -> Vec<(OsString, OsString)> {
    let mut out = Vec::new();
    for line in text.lines() {
        if out.len() >= MAX_VARS {
            break;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if !is_identifier(name) {
            continue;
        }
        let value = match value.strip_prefix("$'") {
            Some(quoted) => match quoted.strip_suffix('\'').and_then(unescape) {
                Some(bytes) => bytes,
                None => continue,
            },
            None => value.as_bytes().to_vec(),
        };
        if value.len() > MAX_VALUE || value.contains(&0) {
            continue;
        }
        out.push((OsString::from(name), OsString::from_vec(value)));
    }
    out
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Decodes the inside of a `$'…'` string: `\\ \' \" \n \t \r \a \b \f \v \e`,
/// `\xHH` and `\NNN` (octal). `None` for an escape it does not know or an
/// unescaped quote.
fn unescape(body: &str) -> Option<Vec<u8>> {
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => return None,
            b'\\' => {
                i += 1;
                let escape = *bytes.get(i)?;
                match escape {
                    b'\\' | b'\'' | b'"' => out.push(escape),
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'a' => out.push(7),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'v' => out.push(11),
                    b'e' => out.push(27),
                    b'x' => {
                        let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                        out.push(u8::from_str_radix(hex, 16).ok()?);
                        i += 2;
                    }
                    b'0'..=b'7' => {
                        let octal = std::str::from_utf8(bytes.get(i..i + 3)?).ok()?;
                        out.push(u8::from_str_radix(octal, 8).ok()?);
                        i += 2;
                    }
                    _ => return None,
                }
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    Some(out)
}

/// `own` with every variable of `session` replacing the same name (the
/// session manager's environment is closer to the user's login than the
/// session helper's).
pub fn merge(
    own: Vec<(OsString, OsString)>,
    session: Vec<(OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut merged: Vec<_> = own
        .into_iter()
        .filter(|(name, _)| !session.iter().any(|(s, _)| s == name))
        .collect();
    merged.extend(session);
    merged
}

/// The systemd user manager's environment; empty when there is none, it is slow, or it fails.
pub fn session_environment(timeout: Duration) -> Vec<(OsString, OsString)> {
    run_bounded(
        OsStr::new("systemctl"),
        &["--user", "show-environment"],
        timeout,
    )
    .map(|text| parse_show_environment(&text))
    .unwrap_or_default()
}

/// The shell field of a `getent passwd` line when it is a usable absolute path.
pub fn shell_from_passwd_line(line: &str) -> Option<OsString> {
    let shell = line.lines().next()?.split(':').nth(6)?;
    (!shell.is_empty() && !shell.contains('\0')).then(|| OsString::from(shell))
}

/// The login shell of `user` according to `getent passwd`, which, unlike a
/// static binary's own `getpwuid`, asks NSS (LDAP, SSSD, systemd-userdbd).
pub fn getent_shell(user: &OsStr, timeout: Duration) -> Option<OsString> {
    if user.is_empty()
        || user.as_bytes().starts_with(b"-")
        || user.as_bytes().iter().any(|b| *b == 0 || *b == b'\n')
    {
        return None;
    }
    let user = user.to_str()?;
    shell_from_passwd_line(&run_bounded(
        OsStr::new("getent"),
        &["passwd", user],
        timeout,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn os(s: &str) -> OsString {
        OsString::from(s)
    }

    #[test]
    fn plain_lines_become_variables() {
        let parsed = parse_show_environment("A=1\nPATH=/usr/bin:/bin\nEMPTY=\n");
        assert_eq!(
            parsed,
            vec![
                (os("A"), os("1")),
                (os("PATH"), os("/usr/bin:/bin")),
                (os("EMPTY"), os(""))
            ]
        );
    }

    #[test]
    fn dollar_quoted_values_are_decoded() {
        let parsed = parse_show_environment(
            "A=$'two\\nlines'\nB=$'it\\'s'\nC=$'back\\\\slash'\nD=$'\\x41\\101'\n",
        );
        assert_eq!(
            parsed,
            vec![
                (os("A"), os("two\nlines")),
                (os("B"), os("it's")),
                (os("C"), os("back\\slash")),
                (os("D"), os("AA")),
            ]
        );
    }

    #[test]
    fn bad_lines_are_skipped_without_losing_the_good_ones() {
        let parsed = parse_show_environment(
            "no equals sign\n=novalue\n1BAD=x\nHAS SPACE=x\nA=$'unterminated\nB=$'\\q'\nOK=yes\n",
        );
        assert_eq!(parsed, vec![(os("OK"), os("yes"))]);
    }

    #[test]
    fn the_output_is_bounded() {
        let many: String = (0..5000).map(|i| format!("V{i}=x\n")).collect();
        assert_eq!(parse_show_environment(&many).len(), MAX_VARS);
        let big = format!("BIG={}\nSMALL=1\n", "x".repeat(MAX_VALUE + 1));
        assert_eq!(parse_show_environment(&big), vec![(os("SMALL"), os("1"))]);
    }

    #[test]
    fn the_session_overrides_the_agents_own_and_keeps_the_rest() {
        let own = vec![
            (os("PATH"), os("/own")),
            (os("HOME"), os("/h")),
            (os("ONLY_OWN"), os("1")),
        ];
        let session = vec![(os("PATH"), os("/session")), (os("ONLY_SESSION"), os("2"))];
        let merged = merge(own, session);
        let get = |k: &str| merged.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("PATH"), Some(os("/session")));
        assert_eq!(get("HOME"), Some(os("/h")));
        assert_eq!(get("ONLY_OWN"), Some(os("1")));
        assert_eq!(get("ONLY_SESSION"), Some(os("2")));
        assert_eq!(merged.iter().filter(|(n, _)| n == "PATH").count(), 1);
    }

    fn script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tililix-hostenv-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        dir
    }

    #[test]
    fn a_command_that_answers_is_captured() {
        let dir = scratch("ok");
        let tool = script(&dir, "tool", "echo hello");
        let out = run_bounded(tool.as_os_str(), &[], Duration::from_secs(5)).expect("output");
        assert_eq!(out.trim(), "hello");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_slow_command_is_killed_at_the_deadline() {
        let dir = scratch("slow");
        let tool = script(&dir, "tool", "sleep 30");
        let started = std::time::Instant::now();
        assert!(run_bounded(tool.as_os_str(), &[], Duration::from_millis(200)).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_failing_or_flooding_command_gives_nothing() {
        assert!(run_bounded(
            OsStr::new("tililix-no-such-tool"),
            &[],
            Duration::from_secs(1)
        )
        .is_none());
        let dir = scratch("bad");
        let failing = script(&dir, "fail", "echo partial; exit 3");
        assert!(run_bounded(failing.as_os_str(), &[], Duration::from_secs(5)).is_none());
        let flood = script(&dir, "flood", "yes x | head -c 5000000");
        let out = run_bounded(flood.as_os_str(), &[], Duration::from_secs(5));
        assert!(
            out.is_none_or(|o| o.len() <= MAX_OUTPUT),
            "output must be capped"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_shell_is_the_seventh_passwd_field() {
        assert_eq!(
            shell_from_passwd_line("u:x:1000:1000:U:/home/u:/bin/zsh\n"),
            Some(os("/bin/zsh"))
        );
        assert_eq!(shell_from_passwd_line("u:x:1:1::/h:\n"), None);
        assert_eq!(shell_from_passwd_line("garbage"), None);
    }

    #[test]
    fn getent_refuses_an_unusable_user_name() {
        assert_eq!(getent_shell(OsStr::new(""), Duration::from_secs(1)), None);
        assert_eq!(
            getent_shell(OsStr::new("a\nb"), Duration::from_secs(1)),
            None
        );
        assert_eq!(
            getent_shell(OsStr::new("--help"), Duration::from_secs(1)),
            None
        );
    }
}
