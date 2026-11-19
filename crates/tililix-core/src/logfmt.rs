//! Pure log formatting and policy shared by every log source.
//!
//! GTK-free and I/O-free. The GTK crate supplies the clock, the output
//! stream and GLib's field plumbing; everything that decides what a text
//! line or a journal entry contains lives here so it can be property-tested.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fmt::{self, Write as _};

use jiff::tz::TimeZone;
use jiff::Timestamp;
use log::{Level, LevelFilter};
use tililix_vt::log_bridge::{sanitize_target_segment, LossyBytes};

pub use env_filter::Filter;

// ---------------------------------------------------------------------------
// Escaping
// ---------------------------------------------------------------------------

/// Bidi controls and Unicode line separators (Trojan Source, CVE-2021-42574).
fn is_bidi_or_separator(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

fn escape_into(input: &str, out: &mut String, keep_lf: bool) {
    for c in input.chars() {
        match c {
            '\n' if keep_lf => out.push('\n'),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\u{0}'..='\u{1f}' | '\u{7f}' => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            '\u{80}'..='\u{9f}' => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c if is_bidi_or_separator(c) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
}

/// Appends `input` with C0, DEL, C1 and bidi/separator characters escaped.
///
/// Everything else, `\` included, is copied unchanged, so escaping is
/// idempotent but deliberately not injective: `\x1b` in the input and an
/// escaped ESC look the same.
pub fn escape_message(input: &str, out: &mut String) {
    escape_into(input, out, false);
}

/// [`escape_message`], except LF is kept: a journal `MESSAGE` may span lines.
pub fn escape_message_journal(input: &str, out: &mut String) {
    escape_into(input, out, true);
}

/// Escapes `input` into one whitespace-free, non-empty token (`""` → `-`).
pub fn token_escape(input: &str) -> String {
    if input.is_empty() {
        return "-".to_owned();
    }
    let unspaced: String = input
        .chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect();
    let mut out = String::with_capacity(unspaced.len());
    escape_message(&unspaced, &mut out);
    out
}

/// The target as shown in text output: a trailing `::imp` is dropped.
pub fn display_target(target: &str) -> String {
    token_escape(target.strip_suffix("::imp").unwrap_or(target))
}

// ---------------------------------------------------------------------------
// Caps
// ---------------------------------------------------------------------------

/// Largest number of message bytes formatted per record.
pub const MESSAGE_BYTE_CAP: usize = 16_384;
/// Largest number of lines one text record occupies.
pub const LINE_CAP: usize = 50;

/// The longest prefix of at most [`MESSAGE_BYTE_CAP`] bytes ending on a char
/// boundary, and how many bytes were cut.
pub fn cap16k(msg: &str) -> (&str, usize) {
    if msg.len() <= MESSAGE_BYTE_CAP {
        return (msg, 0);
    }
    let mut end = MESSAGE_BYTE_CAP;
    while !msg.is_char_boundary(end) {
        end -= 1;
    }
    (&msg[..end], msg.len() - end)
}

/// `msg` without its trailing `\n`s; a trailing `\r` is kept (and escaped later).
pub fn trim_trailing_lf(msg: &str) -> &str {
    msg.trim_end_matches('\n')
}

// ---------------------------------------------------------------------------
// Levels
// ---------------------------------------------------------------------------

/// Mirrors of GLib's `G_LOG_LEVEL_*` bits, so this crate stays GLib-free.
pub mod glib_level_bits {
    /// `G_LOG_LEVEL_ERROR`.
    pub const ERROR: u32 = 1 << 2;
    /// `G_LOG_LEVEL_CRITICAL`.
    pub const CRITICAL: u32 = 1 << 3;
    /// `G_LOG_LEVEL_WARNING`.
    pub const WARNING: u32 = 1 << 4;
    /// `G_LOG_LEVEL_MESSAGE`.
    pub const MESSAGE: u32 = 1 << 5;
    /// `G_LOG_LEVEL_INFO`.
    pub const INFO: u32 = 1 << 6;
    /// `G_LOG_LEVEL_DEBUG`.
    pub const DEBUG: u32 = 1 << 7;
}

/// GLib's six log levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlibSeverity {
    Error,
    Critical,
    Warning,
    Message,
    Info,
    Debug,
}

impl GlibSeverity {
    /// Every severity, most severe first.
    pub const ALL: [GlibSeverity; 6] = [
        GlibSeverity::Error,
        GlibSeverity::Critical,
        GlibSeverity::Warning,
        GlibSeverity::Message,
        GlibSeverity::Info,
        GlibSeverity::Debug,
    ];

    /// This severity's `G_LOG_LEVEL_*` bit.
    pub fn bit(self) -> u32 {
        match self {
            GlibSeverity::Error => glib_level_bits::ERROR,
            GlibSeverity::Critical => glib_level_bits::CRITICAL,
            GlibSeverity::Warning => glib_level_bits::WARNING,
            GlibSeverity::Message => glib_level_bits::MESSAGE,
            GlibSeverity::Info => glib_level_bits::INFO,
            GlibSeverity::Debug => glib_level_bits::DEBUG,
        }
    }
}

/// GLib's always-fatal mask, as read once at startup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FatalMask(pub u32);

impl FatalMask {
    /// Whether `sev`'s bit is set.
    pub fn contains(self, sev: GlibSeverity) -> bool {
        self.0 & sev.bit() != 0
    }
}

/// `MESSAGE` maps to `Warn`: GLib always shows it, and GTK uses it for its
/// last words before `_exit(1)`.
pub fn glib_to_log_level(sev: GlibSeverity) -> Level {
    match sev {
        GlibSeverity::Error | GlibSeverity::Critical => Level::Error,
        GlibSeverity::Warning | GlibSeverity::Message => Level::Warn,
        GlibSeverity::Info => Level::Info,
        GlibSeverity::Debug => Level::Debug,
    }
}

/// The syslog `PRIORITY` digit for `level`.
pub fn journal_priority(level: Level) -> u8 {
    match level {
        Level::Error => 3,
        Level::Warn => 4,
        Level::Info => 6,
        Level::Debug | Level::Trace => 7,
    }
}

/// The five-column level label of a text record.
pub fn level_label(level: Level) -> &'static str {
    match level {
        Level::Error => "ERROR",
        Level::Warn => "WARN ",
        Level::Info => "INFO ",
        Level::Debug => "DEBUG",
        Level::Trace => "TRACE",
    }
}

/// `(print_anyway, self_abort)` for a GLib message.
///
/// A fatal message is printed whatever `RUST_LOG` says. We abort ourselves
/// only for structured messages: for old-API ones `g_logv` already aborts
/// after the writer returns.
pub fn fatal_decision(sev: GlibSeverity, old_api: bool, mask: FatalMask) -> (bool, bool) {
    let print_anyway = mask.contains(sev) || sev == GlibSeverity::Error;
    (print_anyway, print_anyway && !old_api)
}

/// Whether the GLib writer can return before reading any field.
///
/// Invariant: never `true` for a message that must be printed regardless of
/// the level filter — `sev` in `mask`, or `sev == GlibSeverity::Error`.
pub fn writer_fast_path_drops(sev: GlibSeverity, max_level: LevelFilter, mask: FatalMask) -> bool {
    let (print_anyway, _) = fatal_decision(sev, false, mask);
    glib_to_log_level(sev) > max_level && !print_anyway
}

// ---------------------------------------------------------------------------
// Text records
// ---------------------------------------------------------------------------

/// Local wall-clock time of a record, to the millisecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallClock {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
}

impl fmt::Display for WallClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02}:{:02}:{:02}.{:03}",
            self.hour, self.minute, self.second, self.millis
        )
    }
}

/// `ts` in `tz`; milliseconds are truncated, never rounded.
pub fn wall_clock(ts: Timestamp, tz: &TimeZone) -> WallClock {
    let local = tz.to_datetime(ts);
    WallClock {
        hour: local.hour().unsigned_abs(),
        minute: local.minute().unsigned_abs(),
        second: local.second().unsigned_abs(),
        millis: (local.subsec_nanosecond() / 1_000_000).unsigned_abs() as u16,
    }
}

/// Clock column of a record formatted without a clock.
const NO_CLOCK: &str = "--:--:--.---";
const SGR_RESET: &str = "\x1b[0m";
const SGR_DIM: &str = "\x1b[2m";
const SGR_NUMBER: &str = "\x1b[1;36m";
const SGR_STRING: &str = "\x1b[32m";

/// Level colours after Python rich's `RichHandler`, except WARN is yellow.
fn label_sgr(level: Level) -> &'static str {
    match level {
        Level::Error => "\x1b[1;31m",
        Level::Warn => "\x1b[33m",
        Level::Info => "\x1b[34m",
        Level::Debug => "\x1b[32m",
        Level::Trace => SGR_DIM,
    }
}

/// Appends `text` wrapped in `sgr` and a reset, or bare without `colour`.
fn push_styled(out: &mut String, text: &str, sgr: &str, colour: bool) {
    if colour {
        out.push_str(sgr);
        out.push_str(text);
        out.push_str(SGR_RESET);
    } else {
        out.push_str(text);
    }
}

/// Colours the label's word only, so its padding stays plain.
fn push_label(out: &mut String, level: Level, colour: bool) {
    let label = level_label(level);
    let word = label.trim_end();
    push_styled(out, word, label_sgr(level), colour);
    out.push_str(&label[word.len()..]);
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// End of the standalone number starting at `start` (a digit), if it is one.
///
/// `digits[.digits]` followed by neither a word byte nor another `.digit`, so
/// `3fa9`, `1.2.3` and `16384px` stay plain.
fn number_end(bytes: &[u8], start: usize) -> Option<usize> {
    let digits = |from: usize| {
        from + bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let is_digit_at = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let mut end = digits(start);
    if bytes.get(end) == Some(&b'.') && is_digit_at(end + 1) {
        end = digits(end + 1);
    }
    let glued = bytes.get(end).is_some_and(|&b| is_word_byte(b))
        || (bytes.get(end) == Some(&b'.') && is_digit_at(end + 1));
    (!glued).then_some(end)
}

/// Appends one already-escaped line with numbers and quoted strings coloured.
///
/// Must run after [`escape_message`]: it only inserts SGR codes around
/// visible text, so stripping them gives back `escaped` exactly. Numbers
/// glued to a word (`utf8`, `x11`, `\x1b`) and quotes right after a word
/// character (`don't`) are left alone; an unclosed quote is plain.
fn highlight(escaped: &str, out: &mut String) {
    let bytes = escaped.as_bytes();
    let mut plain = 0;
    let mut i = 0;
    while i < bytes.len() {
        let after_word = i > 0 && is_word_byte(bytes[i - 1]);
        let span = match bytes[i] {
            q @ (b'\'' | b'"') if !after_word => escaped[i + 1..]
                .find(char::from(q))
                .map(|n| (i + n + 2, SGR_STRING)),
            b'0'..=b'9' if !after_word && (i == 0 || bytes[i - 1] != b'.') => {
                number_end(bytes, i).map(|end| (end, SGR_NUMBER))
            }
            _ => None,
        };
        match span {
            Some((end, sgr)) => {
                out.push_str(&escaped[plain..i]);
                push_styled(out, &escaped[i..end], sgr, true);
                i = end;
                plain = end;
            }
            None => i += 1,
        }
    }
    out.push_str(&escaped[plain..]);
}

/// One text record, newline-terminated: `[HH:MM:SS.mmm] LEVEL TARGET message`.
///
/// The message is capped to [`MESSAGE_BYTE_CAP`] bytes, stripped of trailing
/// LFs, split on `\n` only and escaped line by line. Continuation lines are
/// indented with spaces to the message column, and a record never exceeds
/// [`LINE_CAP`] lines. Nothing a message contains can start a line that looks
/// like a new record. With `colour`, rich-style SGR codes are added around
/// the clock, label, target, numbers and quoted strings; stripping them gives
/// back the plain record byte for byte.
pub fn format_record(
    clock: Option<WallClock>,
    level: Level,
    target: &str,
    msg: &str,
    colour: bool,
) -> String {
    let (capped, cut) = cap16k(msg);
    let lines: Vec<&str> = trim_trailing_lf(capped).split('\n').collect();
    let clock = format!(
        "[{}]",
        clock.map_or_else(|| NO_CLOCK.to_owned(), |c| c.to_string())
    );
    let target = display_target(target);
    let indent = " ".repeat(clock.len() + level_label(level).len() + target.chars().count() + 3);

    let mut out = String::with_capacity(capped.len() + indent.len() + 32);
    push_styled(&mut out, &clock, SGR_DIM, colour);
    out.push(' ');
    push_label(&mut out, level, colour);
    out.push(' ');
    push_styled(&mut out, &target, SGR_DIM, colour);
    out.push(' ');

    let shown = if lines.len() <= LINE_CAP {
        lines.len()
    } else {
        LINE_CAP - 1
    };
    let mut escaped = String::new();
    for (i, line) in lines.iter().take(shown).enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(&indent);
        }
        if colour {
            escaped.clear();
            escape_message(line, &mut escaped);
            highlight(&escaped, &mut out);
        } else {
            escape_message(line, &mut out);
        }
    }
    if lines.len() > LINE_CAP {
        let hidden = lines.len() - shown;
        out.push('\n');
        out.push_str(&indent);
        if cut > 0 {
            let _ = write!(out, "[… {hidden} more lines, {cut} bytes truncated]");
        } else {
            let _ = write!(out, "[… {hidden} more lines]");
        }
    } else if cut > 0 {
        let _ = write!(out, " [… truncated {cut} bytes]");
    }
    out.push('\n');
    out
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

/// The `log` target for a GLib domain.
///
/// No domain maps to `glib::nodomain`; `GLib-GIO` and `GLib-GObject` get
/// short names; anything else is sanitised. A domain that would land in our
/// own `tililix*` or `ghostty*` namespace gets a `glib::` prefix instead.
///
/// Callers can rely on the result: only `[a-z0-9_]` bytes plus the fixed
/// `glib::` prefix (never introduced by the input itself), at most 70 bytes
/// long, and never starting with `tililix` or `ghostty` — so a crafted
/// domain can never spoof one of our own log namespaces.
pub fn map_glib_domain(domain: Option<&[u8]>) -> Cow<'static, str> {
    match domain {
        None | Some(b"") => Cow::Borrowed("glib::nodomain"),
        Some(b"GLib-GIO") => Cow::Borrowed("gio"),
        Some(b"GLib-GObject") => Cow::Borrowed("gobject"),
        Some(raw) => {
            let segment = sanitize_target_segment(raw);
            if segment.starts_with("tililix") || segment.starts_with("ghostty") {
                Cow::Owned(format!("glib::{segment}"))
            } else {
                segment
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Journal
// ---------------------------------------------------------------------------

/// `SYSLOG_IDENTIFIER` of every journal entry we write.
pub const SYSLOG_IDENTIFIER: &str = "tililix";

/// The only journal fields we ever write; key names are static, never
/// derived from record content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JournalKey {
    Message,
    Priority,
    Target,
    SyslogIdentifier,
    GlibDomain,
    CodeFile,
    CodeLine,
    CodeFunc,
    CodeModule,
}

impl JournalKey {
    /// Every key, in emission order.
    pub const ALL: [JournalKey; 9] = [
        JournalKey::Message,
        JournalKey::Priority,
        JournalKey::Target,
        JournalKey::SyslogIdentifier,
        JournalKey::GlibDomain,
        JournalKey::CodeFile,
        JournalKey::CodeLine,
        JournalKey::CodeFunc,
        JournalKey::CodeModule,
    ];

    /// The journald field name (upper-case, as `journalctl -o verbose` shows it).
    pub fn as_str(self) -> &'static str {
        match self {
            JournalKey::Message => "MESSAGE",
            JournalKey::Priority => "PRIORITY",
            JournalKey::Target => "TARGET",
            JournalKey::SyslogIdentifier => "SYSLOG_IDENTIFIER",
            JournalKey::GlibDomain => "GLIB_DOMAIN",
            JournalKey::CodeFile => "CODE_FILE",
            JournalKey::CodeLine => "CODE_LINE",
            JournalKey::CodeFunc => "CODE_FUNC",
            JournalKey::CodeModule => "CODE_MODULE",
        }
    }
}

/// A record as the journal sink sees it, unescaped; `None` means "not
/// known" and omits the matching field. `func` and `glib_domain` are raw
/// GLib bytes, rendered lossily here.
#[derive(Debug, Clone, Copy)]
pub struct JournalRecord<'a> {
    pub level: Level,
    pub target: &'a str,
    pub message: &'a str,
    pub file: Option<&'a str>,
    pub line: Option<u32>,
    pub func: Option<&'a [u8]>,
    pub glib_domain: Option<&'a [u8]>,
    pub module_path: Option<&'a str>,
}

/// `escape_message(input)` as an owned field value.
fn escaped_bytes(input: &str) -> Cow<'static, [u8]> {
    let mut out = String::with_capacity(input.len());
    escape_message(input, &mut out);
    Cow::Owned(out.into_bytes())
}

/// The journal fields of `record`, every value escaped and valid UTF-8.
///
/// Keys come out in [`JournalKey::ALL`] order, each at most once.
/// `MESSAGE`, `PRIORITY`, `TARGET` and `SYSLOG_IDENTIFIER` are always
/// present; `GLIB_DOMAIN` only for a non-empty domain, the `CODE_*` fields
/// only when known. `MESSAGE` is capped at [`MESSAGE_BYTE_CAP`] input bytes
/// (with a ` [… truncated N bytes]` marker) and keeps its LFs, so a
/// multi-line message stays one entry.
pub fn journal_fields(record: &JournalRecord<'_>) -> Vec<(JournalKey, Cow<'static, [u8]>)> {
    let (capped, cut) = cap16k(record.message);
    let mut message = String::with_capacity(capped.len());
    escape_message_journal(trim_trailing_lf(capped), &mut message);
    if cut > 0 {
        let _ = write!(message, " [… truncated {cut} bytes]");
    }
    let mut fields = vec![
        (JournalKey::Message, Cow::Owned(message.into_bytes())),
        (
            JournalKey::Priority,
            Cow::Owned(journal_priority(record.level).to_string().into_bytes()),
        ),
        (
            JournalKey::Target,
            Cow::Owned(token_escape(record.target).into_bytes()),
        ),
        (
            JournalKey::SyslogIdentifier,
            Cow::Borrowed(SYSLOG_IDENTIFIER.as_bytes()),
        ),
    ];
    if let Some(domain) = record.glib_domain.filter(|d| !d.is_empty()) {
        let domain = token_escape(&LossyBytes(domain).to_string());
        fields.push((JournalKey::GlibDomain, Cow::Owned(domain.into_bytes())));
    }
    if let Some(file) = record.file {
        fields.push((JournalKey::CodeFile, escaped_bytes(file)));
    }
    if let Some(line) = record.line {
        fields.push((
            JournalKey::CodeLine,
            Cow::Owned(line.to_string().into_bytes()),
        ));
    }
    if let Some(func) = record.func {
        fields.push((
            JournalKey::CodeFunc,
            escaped_bytes(&LossyBytes(func).to_string()),
        ));
    }
    if let Some(module) = record.module_path {
        fields.push((JournalKey::CodeModule, escaped_bytes(module)));
    }
    fields
}

// ---------------------------------------------------------------------------
// Filter and output selection
// ---------------------------------------------------------------------------

/// Filter used when `RUST_LOG` is unset or unusable: [`DEBUG_FILTER`] in debug builds,
/// [`RELEASE_FILTER`] otherwise.
///
/// The `ghostty::*=error` directives quiet the libghostty-vt scopes whose
/// messages are driven by bytes a program writes to the terminal. They are
/// prefixes: `ghostty::osc` also covers `ghostty::osc_color`. `tililix`
/// covers every `tililix_*` crate the same way. The unscoped `ghostty`
/// target also logs program-triggerable warnings, so it is held at error
/// while `ghostty::` (longest match wins) keeps the scoped targets at warn.
pub const DEFAULT_FILTER: &str = if cfg!(debug_assertions) {
    DEBUG_FILTER
} else {
    RELEASE_FILTER
};

/// Debug builds: Tililix's own info messages show.
const DEBUG_FILTER: &str = "warn,tililix=info,ghostty=error,ghostty::=warn,ghostty::parser=error,ghostty::stream=error,ghostty::osc=error,ghostty::kitty=error,ghostty::terminal_apc=error,ghostty::terminal_dcs=error,ghostty::terminal_tmux=error,ghostty::simd_base64=error";

/// Release builds: warnings and errors only, so a terminal launch stays quiet.
const RELEASE_FILTER: &str = "warn,ghostty=error,ghostty::=warn,ghostty::parser=error,ghostty::stream=error,ghostty::osc=error,ghostty::kitty=error,ghostty::terminal_apc=error,ghostty::terminal_dcs=error,ghostty::terminal_tmux=error,ghostty::simd_base64=error";

const NON_UTF8_WARNING: &str = "RUST_LOG is not valid UTF-8; using default filter";
const NO_DIRECTIVES_WARNING: &str =
    "RUST_LOG has no level directives; using default filter (regex part ignored)";

/// Builds through `try_parse`; `Builder::parse` would `eprintln!` errors.
fn build_filter(spec: &str) -> Result<Filter, env_filter::ParseError> {
    Ok(env_filter::Builder::new().try_parse(spec)?.build())
}

fn default_filter() -> Filter {
    build_filter(DEFAULT_FILTER).expect("DEFAULT_FILTER is a valid filter spec")
}

/// True when every comma-separated piece before the first `/` is blank.
fn has_no_directives(spec: &str) -> bool {
    let directives = spec.split_once('/').map_or(spec, |(before, _)| before);
    directives.split(',').all(|piece| piece.trim().is_empty())
}

/// The filter for a raw `RUST_LOG`, the spec it came from, and at most one
/// warning to log once the logger is up.
///
/// Pure: the caller reads the environment. A usable spec replaces
/// [`DEFAULT_FILTER`] outright. Unusable input falls back to the default,
/// checked in this order: blank (silent), not UTF-8, no level directive
/// (any `/regex` is dropped), `try_parse` error. A spec without directives
/// never reaches `env_filter`, whose fallback for that case is a silent
/// global `error`.
pub fn effective_filter(raw: Option<&OsStr>) -> (Filter, Cow<'static, str>, Option<String>) {
    let fallback =
        |warning: Option<String>| (default_filter(), Cow::Borrowed(DEFAULT_FILTER), warning);
    let Some(raw) = raw else {
        return fallback(None);
    };
    let Some(spec) = raw.to_str() else {
        return fallback(Some(NON_UTF8_WARNING.to_owned()));
    };
    if spec.trim().is_empty() {
        return fallback(None);
    }
    if has_no_directives(spec) {
        return fallback(Some(NO_DIRECTIVES_WARNING.to_owned()));
    }
    match build_filter(spec) {
        Ok(filter) => (filter, Cow::Owned(spec.to_owned()), None),
        Err(err) => fallback(Some(format!(
            "ignoring invalid RUST_LOG ({err}); using default filter"
        ))),
    }
}

/// Whether `JOURNAL_STREAM` names exactly the `(dev, ino)` of our stderr.
///
/// An inherited `JOURNAL_STREAM` whose stderr was redirected elsewhere does
/// not match, so text output is chosen.
pub fn journal_stream_matches(journal_stream: Option<&str>, dev: u64, ino: u64) -> bool {
    journal_stream.is_some_and(|value| value == format!("{dev}:{ino}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::{Metadata, Record};
    use proptest::prelude::*;
    use regex::Regex;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::LazyLock;

    /// 64 cases by default, so the suite stays fast; `PROPTEST_CASES` raises it
    /// for a deeper run.
    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(64)
    }

    /// Characters the escaper must handle, mixed into generated strings.
    ///
    /// Includes non-ASCII Unicode `Zs` space separators (`\u{a0}`,
    /// `\u{1680}`, `\u{202f}`, `\u{205f}`, `\u{3000}`) since `any::<char>()`
    /// almost never samples them and `token_escape` must collapse all of
    /// `char::is_whitespace`, not just ASCII space/tab/newline.
    const TRICKY: &[char] = &[
        '\0', '\t', '\n', '\r', '\x1b', '\x7f', '\u{85}', '\u{9f}', '\u{61c}', '\u{200e}',
        '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{2028}', '\u{2029}', '\\',
        ' ', '\u{a0}', '\u{1680}', '\u{202f}', '\u{205f}', '\u{3000}', ':', 'é',
    ];

    fn tricky_string(max: usize) -> impl Strategy<Value = String> {
        // Ranges drawn independently of `TRICKY`'s fixed points, so the
        // proptest shrinker also explores interior code points of each
        // multi-char escaped range (not just its endpoints).
        let c0 = proptest::char::range('\u{0}', '\u{1f}');
        let del_c1 = proptest::char::range('\u{7f}', '\u{9f}');
        let bidi_embed = proptest::char::range('\u{202a}', '\u{202e}');
        let bidi_isolate = proptest::char::range('\u{2066}', '\u{2069}');
        // EN QUAD .. HAIR SPACE: the contiguous Unicode whitespace block
        // `TRICKY`'s fixed points don't cover.
        let unicode_space = proptest::char::range('\u{2000}', '\u{200a}');
        proptest::collection::vec(
            prop_oneof![
                2 => any::<char>(),
                2 => proptest::sample::select(TRICKY),
                1 => c0,
                1 => del_c1,
                1 => bidi_embed,
                1 => bidi_isolate,
                1 => unicode_space,
            ],
            0..max,
        )
        .prop_map(String::from_iter)
    }

    /// Strings whose byte length straddles [`MESSAGE_BYTE_CAP`], built from
    /// an ASCII filler plus a tail mixing 1–4 byte chars, so the cut point
    /// often lands mid-character rather than neatly between chars.
    fn near_cap_string() -> impl Strategy<Value = String> {
        let tail_char = prop_oneof![
            4 => Just('a'),
            2 => Just('é'),
            2 => Just('€'),
            1 => Just('😀'),
        ];
        proptest::collection::vec(tail_char, 0..48).prop_map(|tail| {
            let mut s = "a".repeat(MESSAGE_BYTE_CAP - 24);
            s.extend(tail);
            s
        })
    }

    /// A tricky-but-`\n`-free body, for building inputs with a controlled
    /// run of trailing newlines on top.
    fn body_no_trailing_lf() -> impl Strategy<Value = String> {
        tricky_string(32).prop_map(|s| s.trim_end_matches('\n').to_owned())
    }

    /// C0, DEL, C1 (all `char::is_control`) plus the escaped bidi set.
    fn forbidden(c: char) -> bool {
        c.is_control()
            || matches!(
                c,
                '\u{61c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
    }

    fn escaped(input: &str) -> String {
        let mut out = String::new();
        escape_message(input, &mut out);
        out
    }

    #[test]
    fn escape_examples() {
        assert_eq!(escaped("a\tb\rc\nd"), "a\\tb\\rc\\nd");
        assert_eq!(escaped("\x1b[31m\x7f\0"), "\\x1b[31m\\x7f\\x00");
        assert_eq!(
            escaped("\u{85}\u{202e}\u{2028}"),
            "\\u{85}\\u{202e}\\u{2028}"
        );
        assert_eq!(escaped("back\\slash é"), "back\\slash é");
        let mut journal = String::new();
        escape_message_journal("a\nb\x1bc", &mut journal);
        assert_eq!(journal, "a\nb\\x1bc");
    }

    #[test]
    fn token_examples() {
        assert_eq!(token_escape(""), "-");
        assert_eq!(token_escape("a b\tc\u{a0}d"), "a_b_c_d");
        assert_eq!(token_escape("x\x1by"), "x\\x1by");
        assert_eq!(
            display_target("tililix::terminal_widget::imp"),
            "tililix::terminal_widget"
        );
        assert_eq!(display_target("::imp"), "-");
        assert_eq!(display_target("gtk"), "gtk");
    }

    #[test]
    fn cap_examples() {
        assert_eq!(cap16k("short"), ("short", 0));
        let exact = "a".repeat(MESSAGE_BYTE_CAP);
        assert_eq!(cap16k(&exact), (exact.as_str(), 0));
        let over = format!("{}é", "a".repeat(MESSAGE_BYTE_CAP - 1));
        let (kept, cut) = cap16k(&over);
        assert_eq!((kept.len(), cut), (MESSAGE_BYTE_CAP - 1, 2));
        assert_eq!(trim_trailing_lf("a\r\n\n"), "a\r");
        assert_eq!(trim_trailing_lf("\n"), "");
    }

    #[test]
    fn label_and_priority_agree() {
        let glib = [
            (GlibSeverity::Error, Level::Error, "ERROR", 3),
            (GlibSeverity::Critical, Level::Error, "ERROR", 3),
            (GlibSeverity::Warning, Level::Warn, "WARN ", 4),
            (GlibSeverity::Message, Level::Warn, "WARN ", 4),
            (GlibSeverity::Info, Level::Info, "INFO ", 6),
            (GlibSeverity::Debug, Level::Debug, "DEBUG", 7),
        ];
        for (sev, level, label, priority) in glib {
            assert_eq!(glib_to_log_level(sev), level, "{sev:?}");
            assert_eq!(level_label(glib_to_log_level(sev)), label, "{sev:?}");
            assert_eq!(
                journal_priority(glib_to_log_level(sev)),
                priority,
                "{sev:?}"
            );
        }
        let rust = [
            (Level::Error, "ERROR", 3),
            (Level::Warn, "WARN ", 4),
            (Level::Info, "INFO ", 6),
            (Level::Debug, "DEBUG", 7),
            (Level::Trace, "TRACE", 7),
        ];
        for (level, label, priority) in rust {
            assert_eq!(level_label(level), label);
            assert_eq!(journal_priority(level), priority);
        }
        let bits: Vec<u32> = GlibSeverity::ALL.iter().map(|s| s.bit()).collect();
        assert_eq!(bits, [1 << 2, 1 << 3, 1 << 4, 1 << 5, 1 << 6, 1 << 7]);
    }

    #[test]
    fn fatal_decision_truth_table() {
        for sev in GlibSeverity::ALL {
            for old_api in [false, true] {
                for subset in 0u32..64 {
                    let mask = FatalMask(subset << 2);
                    let print_anyway = mask.0 & sev.bit() != 0 || sev == GlibSeverity::Error;
                    assert_eq!(
                        fatal_decision(sev, old_api, mask),
                        (print_anyway, print_anyway && !old_api),
                        "{sev:?} old_api={old_api} mask={:#x}",
                        mask.0
                    );
                }
            }
        }
    }

    fn any_level_filter() -> impl Strategy<Value = LevelFilter> {
        proptest::sample::select(vec![
            LevelFilter::Off,
            LevelFilter::Error,
            LevelFilter::Warn,
            LevelFilter::Info,
            LevelFilter::Debug,
            LevelFilter::Trace,
        ])
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn fast_path_never_drops_print_anyway(
            sev in proptest::sample::select(GlibSeverity::ALL.to_vec()),
            max in any_level_filter(),
            mask in any::<u32>(),
        ) {
            let mask = FatalMask(mask);
            if writer_fast_path_drops(sev, max, mask) {
                prop_assert!(!fatal_decision(sev, false, mask).0);
                prop_assert!(!fatal_decision(sev, true, mask).0);
            }
        }
    }

    #[test]
    fn fast_path_examples() {
        let warn = LevelFilter::Warn;
        assert!(writer_fast_path_drops(
            GlibSeverity::Debug,
            warn,
            FatalMask(0)
        ));
        assert!(!writer_fast_path_drops(
            GlibSeverity::Warning,
            warn,
            FatalMask(0)
        ));
        assert!(!writer_fast_path_drops(
            GlibSeverity::Warning,
            LevelFilter::Off,
            FatalMask(glib_level_bits::WARNING)
        ));
        assert!(!writer_fast_path_drops(
            GlibSeverity::Error,
            LevelFilter::Off,
            FatalMask(0)
        ));
    }

    #[test]
    fn wall_clock_truncates_and_pads() {
        let cet = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").expect("valid POSIX TZ");
        let winter: Timestamp = "2026-01-15T12:00:00.123999Z".parse().expect("timestamp");
        let summer: Timestamp = "2026-07-15T12:00:00.999Z".parse().expect("timestamp");
        let early: Timestamp = "2026-07-15T01:02:03.004Z".parse().expect("timestamp");
        assert_eq!(wall_clock(winter, &cet).to_string(), "13:00:00.123");
        assert_eq!(wall_clock(summer, &cet).to_string(), "14:00:00.999");
        assert_eq!(
            wall_clock(early, &TimeZone::UTC).to_string(),
            "01:02:03.004"
        );
    }

    /// Strings long enough to hit the byte and line caps.
    fn long_string() -> impl Strategy<Value = String> {
        (tricky_string(48), 0usize..900).prop_map(|(unit, times)| unit.repeat(times))
    }

    /// Short pieces joined by `\n`, straddling [`LINE_CAP`] cheaply.
    fn many_lines() -> impl Strategy<Value = String> {
        proptest::collection::vec(tricky_string(8), 0..120).prop_map(|lines| lines.join("\n"))
    }

    /// Short tricky text, many-line text, or text past the byte cap.
    fn any_message() -> impl Strategy<Value = String> {
        prop_oneof![tricky_string(64), many_lines(), long_string()]
    }

    fn any_level() -> impl Strategy<Value = Level> {
        proptest::sample::select(vec![
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ])
    }

    fn any_clock() -> impl Strategy<Value = Option<WallClock>> {
        proptest::option::of((0u8..24, 0u8..60, 0u8..60, 0u16..1000).prop_map(
            |(hour, minute, second, millis)| WallClock {
                hour,
                minute,
                second,
                millis,
            },
        ))
    }

    static LINE_START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\[(\d\d:\d\d:\d\d\.\d{3}|--:--:--\.---)\] |^ ").expect("regex")
    });
    static HEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\[(\d\d:\d\d:\d\d\.\d{3}|--:--:--\.---)\] (ERROR|WARN |INFO |DEBUG|TRACE) \S+ ",
        )
        .expect("regex")
    });
    static SGR: LazyLock<Regex> = LazyLock::new(|| Regex::new("\x1b\\[[0-9;]*m").expect("regex"));

    const CLOCK: WallClock = WallClock {
        hour: 11,
        minute: 35,
        second: 6,
        millis: 848,
    };

    #[test]
    fn format_record_examples() {
        assert_eq!(
            format_record(Some(CLOCK), Level::Warn, "gdk", "Broken accounting", false),
            "[11:35:06.848] WARN  gdk Broken accounting\n"
        );
        assert_eq!(
            format_record(None, Level::Info, "tililix::config_watcher::imp", "", false),
            "[--:--:--.---] INFO  tililix::config_watcher \n"
        );
        assert_eq!(
            format_record(
                Some(CLOCK),
                Level::Error,
                "x",
                "one\n12:00:00.000 ERROR forged\n",
                false
            ),
            "[11:35:06.848] ERROR x one\n                       12:00:00.000 ERROR forged\n"
        );
        assert_eq!(
            format_record(Some(CLOCK), Level::Debug, "a b", "\x1b[2J", true),
            "\x1b[2m[11:35:06.848]\x1b[0m \x1b[32mDEBUG\x1b[0m \x1b[2ma_b\x1b[0m \\x1b[2J\n"
        );
    }

    #[test]
    fn format_record_colour_examples() {
        assert_eq!(
            format_record(
                Some(CLOCK),
                Level::Info,
                "t",
                "cols 80 at 0.25 of 'utf8'",
                true
            ),
            "\x1b[2m[11:35:06.848]\x1b[0m \x1b[34mINFO\x1b[0m  \x1b[2mt\x1b[0m cols \
             \x1b[1;36m80\x1b[0m at \x1b[1;36m0.25\x1b[0m of \x1b[32m'utf8'\x1b[0m\n"
        );
        assert_eq!(
            format_record(None, Level::Warn, "t", "x11 v1.2.3 3fa9 \"a 1\"\n7 don't", true),
            "\x1b[2m[--:--:--.---]\x1b[0m \x1b[33mWARN\x1b[0m  \x1b[2mt\x1b[0m \
             x11 v1.2.3 3fa9 \x1b[32m\"a 1\"\x1b[0m\n                       \x1b[1;36m7\x1b[0m don't\n"
        );
    }

    #[test]
    fn colour_strips_to_plain_examples() {
        let long = format!("{} tail", "9 ".repeat(MESSAGE_BYTE_CAP));
        let many = vec!["'q' 4"; 60].join("\n");
        for msg in [
            "",
            "size 16384 of bi.cono.tililix.Tililix1 in utf8/x11",
            "unbalanced 'quote and \"other 12",
            "\x1b[31mred\x1b[0m \u{202e}3'\u{2066}\"\r\n\t4\n\n\"5\x07\"",
            "path \\x1b[2J 0x1f 1e5 -3 7.",
            long.as_str(),
            many.as_str(),
        ] {
            for level in [
                Level::Error,
                Level::Warn,
                Level::Info,
                Level::Debug,
                Level::Trace,
            ] {
                let plain = format_record(Some(CLOCK), level, "t", msg, false);
                let coloured = format_record(Some(CLOCK), level, "t", msg, true);
                assert_eq!(SGR.replace_all(&coloured, ""), plain, "{msg:?}");
            }
        }
    }

    #[test]
    fn format_record_caps_examples() {
        let many = vec!["l"; 60].join("\n");
        let out = format_record(Some(CLOCK), Level::Info, "t", &many, false);
        assert_eq!(out.lines().count(), LINE_CAP);
        assert!(out.ends_with("[… 11 more lines]\n"), "{out}");
        let exact = vec!["l"; LINE_CAP].join("\n");
        let out = format_record(Some(CLOCK), Level::Info, "t", &exact, false);
        assert_eq!(out.lines().count(), LINE_CAP);
        assert!(!out.contains('…'), "{out}");
        let long = "x".repeat(MESSAGE_BYTE_CAP + 10);
        let out = format_record(Some(CLOCK), Level::Info, "t", &long, false);
        assert!(out.ends_with(" [… truncated 10 bytes]\n"), "{out}");
        let both = format!("{many}{}", "y".repeat(MESSAGE_BYTE_CAP));
        let out = format_record(Some(CLOCK), Level::Info, "t", &both, false);
        assert!(
            out.ends_with("[… 11 more lines, 119 bytes truncated]\n"),
            "{out}"
        );
    }

    #[test]
    fn map_glib_domain_examples() {
        assert_eq!(map_glib_domain(None), "glib::nodomain");
        assert_eq!(map_glib_domain(Some(b"")), "glib::nodomain");
        assert_eq!(map_glib_domain(Some(b"GLib-GIO")), "gio");
        assert_eq!(map_glib_domain(Some(b"GLib-GObject")), "gobject");
        assert_eq!(map_glib_domain(Some(b"Gtk")), "gtk");
        assert_eq!(map_glib_domain(Some(b"Adwaita")), "adwaita");
        assert_eq!(map_glib_domain(Some(b"GLib")), "glib");
        assert_eq!(map_glib_domain(Some(b"Tililix")), "glib::tililix");
        assert_eq!(map_glib_domain(Some(b"ghostty::x")), "glib::ghostty__x");
        assert_eq!(map_glib_domain(Some(b"\xff")), "_");
    }

    #[test]
    fn map_glib_domain_prefix_guard_and_length_bound() {
        assert_eq!(map_glib_domain(None), "glib::nodomain");
        assert_eq!(
            map_glib_domain(Some(&[b"tililix".as_slice(), &[b'x'; 100]].concat())).len(),
            70
        );
        assert_eq!(
            map_glib_domain(Some(&[b"ghostty".as_slice(), &[b'x'; 100]].concat())).len(),
            70
        );
    }

    static SAFE_DIRECTIVE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[a-z0-9_:]+$").expect("regex"));

    /// Domain bytes covering pure noise, the known GLib/GTK/Pango domain
    /// names, and `tililix`/`ghostty`-prefixed strings (mixed case) with a
    /// random suffix — so `map_glib_domain`'s prefix guard and 70-byte bound
    /// get exercised deliberately, not left to chance from pure randomness.
    fn any_domain_bytes() -> impl Strategy<Value = Vec<u8>> {
        let random_bytes = proptest::collection::vec(any::<u8>(), 0..120);
        let known = prop_oneof![
            Just(b"GLib-GIO".to_vec()),
            Just(b"GLib-GObject".to_vec()),
            Just(b"Gtk".to_vec()),
            Just(b"Adwaita".to_vec()),
            Just(b"GLib".to_vec()),
            Just(b"Pango".to_vec()),
            Just(b"".to_vec()),
        ];
        let adversarial_prefix = prop_oneof![
            Just(b"tililix".to_vec()),
            Just(b"TILILIX".to_vec()),
            Just(b"ghostty".to_vec()),
            Just(b"GhOsTtY".to_vec()),
        ];
        let adversarial = (
            adversarial_prefix,
            proptest::collection::vec(any::<u8>(), 0..120),
        )
            .prop_map(|(prefix, suffix)| [prefix.as_slice(), suffix.as_slice()].concat());
        prop_oneof![random_bytes, known, adversarial]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn domain_target_is_safe_directive(domain in proptest::option::of(any_domain_bytes())) {
            let target = map_glib_domain(domain.as_deref());
            prop_assert!(SAFE_DIRECTIVE.is_match(&target), "{target:?}");
            prop_assert!(target.len() <= 70);
            prop_assert!(!target.starts_with("tililix") && !target.starts_with("ghostty"));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn every_text_line_is_head_or_continuation(
            clock in any_clock(),
            level in any_level(),
            target in tricky_string(24),
            msg in any_message(),
            colour in any::<bool>(),
        ) {
            let out = format_record(clock, level, &target, &msg, colour);
            let out = SGR.replace_all(&out, "");
            prop_assert!(out.ends_with('\n'));
            for line in out.lines() {
                prop_assert!(LINE_START.is_match(line), "{line:?}");
            }
        }

        /// **escaped-output-has-no-control-chars**, at the record level: LF
        /// only ends lines, and nothing else escapes the escaper.
        #[test]
        fn record_escaped_output_has_no_control_chars(
            clock in any_clock(),
            level in any_level(),
            target in tricky_string(24),
            msg in any_message(),
        ) {
            let out = format_record(clock, level, &target, &msg, false);
            let body = out.strip_suffix('\n').expect("newline-terminated");
            prop_assert!(!body.split('\n').any(|line| line.chars().any(forbidden)), "{out:?}");
        }

        #[test]
        fn text_head_has_fixed_layout(
            clock in any_clock(),
            level in any_level(),
            target in tricky_string(24),
            msg in any_message(),
        ) {
            let out = format_record(clock, level, &target, &msg, false);
            let first = out.lines().next().expect("at least one line");
            prop_assert!(HEAD.is_match(first), "{first:?}");
        }

        #[test]
        fn colour_only_adds_sgr(
            clock in any_clock(),
            level in any_level(),
            target in tricky_string(24),
            msg in any_message(),
        ) {
            let plain = format_record(clock, level, &target, &msg, false);
            let coloured = format_record(clock, level, &target, &msg, true);
            prop_assert_eq!(SGR.replace_all(&coloured, ""), plain);
        }

        /// Oracle built without `format_record`'s helpers: one output line
        /// per input piece up to the line cap, each exactly the prefix or a
        /// full-width indent followed by the escaped piece, markers last.
        #[test]
        fn text_lines_follow_input_structure(
            clock in any_clock(),
            level in any_level(),
            target in tricky_string(24),
            msg in any_message(),
        ) {
            let (capped, cut) = cap16k(&msg);
            let pieces: Vec<&str> = trim_trailing_lf(capped).split('\n').collect();
            let out = format_record(clock, level, &target, &msg, false);
            let body = out.strip_suffix('\n').expect("newline-terminated");
            let lines: Vec<&str> = body.split('\n').collect();
            prop_assert_eq!(lines.len(), pieces.len().min(LINE_CAP));

            let clock = clock.map_or_else(
                || "--:--:--.---".to_owned(),
                |c| format!("{:02}:{:02}:{:02}.{:03}", c.hour, c.minute, c.second, c.millis),
            );
            let prefix = format!("[{clock}] {} {} ", level_label(level), display_target(&target));
            let indent = " ".repeat(prefix.chars().count());
            let line_capped = pieces.len() > LINE_CAP;
            for (i, line) in lines.iter().enumerate() {
                let lead = if i == 0 { prefix.as_str() } else { indent.as_str() };
                let rest = line.strip_prefix(lead);
                prop_assert!(rest.is_some(), "line {i} lacks {lead:?}: {line:?}");
                let rest = rest.expect("checked above");
                let last = i + 1 == lines.len();
                if line_capped && last {
                    let hidden = pieces.len() - (LINE_CAP - 1);
                    let marker = if cut > 0 {
                        format!("[… {hidden} more lines, {cut} bytes truncated]")
                    } else {
                        format!("[… {hidden} more lines]")
                    };
                    prop_assert_eq!(rest, marker.as_str());
                    continue;
                }
                let piece = escaped(pieces[i]);
                if last && cut > 0 {
                    prop_assert_eq!(rest, format!("{piece} [… truncated {cut} bytes]"));
                } else {
                    prop_assert_eq!(rest, piece.as_str());
                }
            }
        }

        #[test]
        fn format_respects_caps(level in any_level(), msg in any_message()) {
            let (kept, cut) = cap16k(&msg);
            prop_assert!(kept.len() <= MESSAGE_BYTE_CAP);
            prop_assert_eq!(kept.len() + cut, msg.len());
            prop_assert!(msg.starts_with(kept));
            let out = format_record(Some(CLOCK), level, "t", &msg, false);
            prop_assert!(out.lines().count() <= LINE_CAP);
            if cut > 0 {
                let last = out.lines().last().expect("at least one line");
                prop_assert!(
                    last.ends_with(&format!(" [… truncated {cut} bytes]"))
                        || last.ends_with(&format!(", {cut} bytes truncated]")),
                    "{last:?}"
                );
            }
        }
    }

    /// Midnight, a DST transition instant (and the millisecond before it),
    /// a pre-1970 sub-second instant, and the last millisecond of a day —
    /// each expected string is worked out from the calendar/TZ rules
    /// independently of `wall_clock`, not derived by calling it.
    #[test]
    fn wall_clock_edge_cases() {
        // (a) Midnight, UTC.
        let midnight: Timestamp = "2026-06-01T00:00:00Z".parse().expect("timestamp");
        assert_eq!(
            wall_clock(midnight, &TimeZone::UTC).to_string(),
            "00:00:00.000"
        );

        // (b) CET -> CEST spring-forward, 2026-03-29: POSIX rule `M3.5.0`
        // (last Sunday of March, default 02:00 local standard time) puts
        // the jump at 01:00 UTC, 02:00 CET -> 03:00 CEST.
        let cet = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").expect("valid POSIX TZ");
        let at_transition: Timestamp = "2026-03-29T01:00:00Z".parse().expect("timestamp");
        let just_before: Timestamp = "2026-03-29T00:59:59.999Z".parse().expect("timestamp");
        assert_eq!(wall_clock(at_transition, &cet).to_string(), "03:00:00.000");
        assert_eq!(wall_clock(just_before, &cet).to_string(), "01:59:59.999");

        // (c) One millisecond before the Unix epoch: 1969-12-31T23:59:59.999Z.
        // Catches truncation-toward-zero bugs, where a negative instant's
        // sub-second part would come out negative (or wrap) instead of 999.
        let pre_epoch = Timestamp::from_millisecond(-1).expect("valid timestamp");
        assert_eq!(
            wall_clock(pre_epoch, &TimeZone::UTC).to_string(),
            "23:59:59.999"
        );

        // (d) The last millisecond of a day must not roll over to the next.
        let end_of_day: Timestamp = "2026-06-01T23:59:59.999Z".parse().expect("timestamp");
        assert_eq!(
            wall_clock(end_of_day, &TimeZone::UTC).to_string(),
            "23:59:59.999"
        );
    }

    /// Exhaustively checks every Unicode scalar against `forbidden`, which is
    /// written independently of `is_bidi_or_separator` (explicit ranges, no
    /// call into the implementation), so a drifted escape set is caught even
    /// if the implementation and this test were edited by the same mistake.
    #[test]
    fn escape_set_is_exact() {
        for code_point in 0..=0x0010_FFFFu32 {
            // `char::from_u32` returns `None` for the surrogate range
            // (D800..=DFFF), which is not a valid scalar value.
            let Some(c) = char::from_u32(code_point) else {
                continue;
            };
            let input = c.to_string();

            let out = escaped(&input);
            assert_eq!(
                out != input,
                forbidden(c),
                "escape_message U+{code_point:04X} ({c:?}): got {out:?}"
            );

            let mut journal = String::new();
            escape_message_journal(&input, &mut journal);
            let journal_should_change = c != '\n' && forbidden(c);
            assert_eq!(
                journal != input,
                journal_should_change,
                "escape_message_journal U+{code_point:04X} ({c:?}): got {journal:?}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn escaped_output_has_no_control_chars(input in tricky_string(64)) {
            let out = escaped(&input);
            prop_assert!(!out.chars().any(forbidden), "{out:?}");
            let mut journal = String::new();
            escape_message_journal(&input, &mut journal);
            prop_assert!(!journal.chars().any(|c| c != '\n' && forbidden(c)), "{journal:?}");
        }

        #[test]
        fn escaping_is_idempotent(input in tricky_string(64)) {
            let once = escaped(&input);
            prop_assert_eq!(escaped(&once), once);
        }

        #[test]
        fn escaping_is_identity_on_safe_text(input in tricky_string(64)) {
            let safe: String = input.chars().filter(|&c| !forbidden(c)).collect();
            prop_assert_eq!(escaped(&safe), safe);
        }

        #[test]
        fn displayed_target_is_one_token(input in tricky_string(64)) {
            for token in [token_escape(&input), display_target(&input)] {
                prop_assert!(!token.is_empty());
                prop_assert!(
                    !token.chars().any(|c| c.is_whitespace() || forbidden(c)),
                    "{token:?}"
                );
            }
        }

        #[test]
        fn cap16k_respects_byte_boundary(msg in near_cap_string()) {
            let (kept, cut) = cap16k(&msg);
            prop_assert!(kept.len() <= MESSAGE_BYTE_CAP);
            prop_assert_eq!(kept.len() + cut, msg.len());
            prop_assert!(msg.starts_with(kept));
            if msg.len() <= MESSAGE_BYTE_CAP {
                prop_assert_eq!(cut, 0);
                prop_assert_eq!(kept, msg.as_str());
            } else {
                // `kept` is maximal: the next char (if any) would not fit.
                if let Some(next) = msg[kept.len()..].chars().next() {
                    prop_assert!(kept.len() + next.len_utf8() > MESSAGE_BYTE_CAP);
                }
            }
        }

        #[test]
        fn trim_trailing_lf_strips_exactly_the_trailing_run(
            body in body_no_trailing_lf(),
            lf_count in 0usize..20,
        ) {
            let input = format!("{body}{}", "\n".repeat(lf_count));
            prop_assert_eq!(trim_trailing_lf(&input), body.as_str());
        }

        #[test]
        fn trim_trailing_lf_never_ends_with_lf(input in tricky_string(64)) {
            prop_assert!(!trim_trailing_lf(&input).ends_with('\n'));
        }
    }

    fn field<'a>(
        fields: &'a [(JournalKey, Cow<'static, [u8]>)],
        key: JournalKey,
    ) -> Option<&'a str> {
        fields
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| std::str::from_utf8(v).expect("journal values are UTF-8"))
    }

    fn keys(fields: &[(JournalKey, Cow<'static, [u8]>)]) -> Vec<JournalKey> {
        fields.iter().map(|(k, _)| *k).collect()
    }

    fn bare_record(message: &str) -> JournalRecord<'_> {
        JournalRecord {
            level: Level::Info,
            target: "t",
            message,
            file: None,
            line: None,
            func: None,
            glib_domain: None,
            module_path: None,
        }
    }

    #[test]
    fn journal_fields_for_rust_record() {
        let fields = journal_fields(&JournalRecord {
            level: Level::Warn,
            target: "tililix::config_watcher",
            message: "failed to watch",
            file: Some("crates/tililix-gtk/src/config_watcher.rs"),
            line: Some(42),
            func: None,
            glib_domain: None,
            module_path: Some("tililix::config_watcher"),
        });
        assert_eq!(
            keys(&fields),
            [
                JournalKey::Message,
                JournalKey::Priority,
                JournalKey::Target,
                JournalKey::SyslogIdentifier,
                JournalKey::CodeFile,
                JournalKey::CodeLine,
                JournalKey::CodeModule
            ]
        );
        assert_eq!(field(&fields, JournalKey::Message), Some("failed to watch"));
        assert_eq!(field(&fields, JournalKey::Priority), Some("4"));
        assert_eq!(
            field(&fields, JournalKey::Target),
            Some("tililix::config_watcher")
        );
        assert_eq!(
            field(&fields, JournalKey::SyslogIdentifier),
            Some("tililix")
        );
        assert_eq!(
            field(&fields, JournalKey::CodeFile),
            Some("crates/tililix-gtk/src/config_watcher.rs")
        );
        assert_eq!(field(&fields, JournalKey::CodeLine), Some("42"));
        assert_eq!(
            field(&fields, JournalKey::CodeModule),
            Some("tililix::config_watcher")
        );
    }

    #[test]
    fn journal_fields_for_glib_structured_record() {
        let fields = journal_fields(&JournalRecord {
            level: Level::Warn,
            target: "gdk",
            message: "forged\nPRIORITY=0",
            file: Some("../gtk/gdk/gdkvulkancontext.c"),
            line: Some(1939),
            func: Some(b"gdk_vulkan_debug_report"),
            glib_domain: Some(b"Gdk"),
            module_path: None,
        });
        assert_eq!(
            keys(&fields),
            [
                JournalKey::Message,
                JournalKey::Priority,
                JournalKey::Target,
                JournalKey::SyslogIdentifier,
                JournalKey::GlibDomain,
                JournalKey::CodeFile,
                JournalKey::CodeLine,
                JournalKey::CodeFunc
            ]
        );
        assert_eq!(
            field(&fields, JournalKey::Message),
            Some("forged\nPRIORITY=0")
        );
        assert_eq!(field(&fields, JournalKey::Priority), Some("4"));
        assert_eq!(field(&fields, JournalKey::GlibDomain), Some("Gdk"));
        assert_eq!(
            field(&fields, JournalKey::CodeFunc),
            Some("gdk_vulkan_debug_report")
        );
    }

    #[test]
    fn journal_fields_for_glib_old_api_record() {
        let fields = journal_fields(&JournalRecord {
            level: Level::Error,
            target: "adwaita",
            message: "bad\x1b",
            file: None,
            line: None,
            func: None,
            glib_domain: Some(b"Adwaita \xff"),
            module_path: None,
        });
        assert_eq!(
            keys(&fields),
            [
                JournalKey::Message,
                JournalKey::Priority,
                JournalKey::Target,
                JournalKey::SyslogIdentifier,
                JournalKey::GlibDomain
            ]
        );
        assert_eq!(field(&fields, JournalKey::Message), Some("bad\\x1b"));
        assert_eq!(field(&fields, JournalKey::Priority), Some("3"));
        assert_eq!(
            field(&fields, JournalKey::GlibDomain),
            Some("Adwaita_\\xff")
        );
    }

    #[test]
    fn journal_fields_for_ghostty_record() {
        let fields = journal_fields(&JournalRecord {
            level: Level::Debug,
            target: "ghostty::stream",
            message: "unknown cursor shape: \u{202e}x",
            file: None,
            line: None,
            func: None,
            glib_domain: None,
            module_path: None,
        });
        assert_eq!(
            keys(&fields),
            [
                JournalKey::Message,
                JournalKey::Priority,
                JournalKey::Target,
                JournalKey::SyslogIdentifier
            ]
        );
        assert_eq!(
            field(&fields, JournalKey::Message),
            Some("unknown cursor shape: \\u{202e}x")
        );
        assert_eq!(field(&fields, JournalKey::Priority), Some("7"));
        assert_eq!(field(&fields, JournalKey::Target), Some("ghostty::stream"));
    }

    /// Only the text path strips `::imp`; the journal keeps the real target
    /// so `journalctl TARGET=…` matches what the code logged under.
    #[test]
    fn journal_target_keeps_imp_suffix() {
        let fields = journal_fields(&JournalRecord {
            target: "tililix::terminal_widget::imp",
            ..bare_record("m")
        });
        assert_eq!(
            field(&fields, JournalKey::Target),
            Some("tililix::terminal_widget::imp")
        );
    }

    #[test]
    fn journal_message_keeps_newlines_escapes_esc() {
        let fields = journal_fields(&bare_record("a\nb\x1bc\n\n"));
        assert_eq!(field(&fields, JournalKey::Message), Some("a\nb\\x1bc"));
    }

    /// Hostile values in the optional fields, an empty GLib domain, a
    /// whitespace-only target, and a message past the byte cap — expected
    /// strings written out by hand.
    #[test]
    fn journal_fields_hostile_examples() {
        let fields = journal_fields(&JournalRecord {
            level: Level::Trace,
            target: " \t",
            message: "ok",
            file: Some("src/a\rb\u{202e}.rs"),
            line: Some(0),
            func: Some(b"f\x1b[31m\xc3"),
            glib_domain: Some(b""),
            module_path: Some("m\u{2028}n"),
        });
        assert_eq!(field(&fields, JournalKey::Priority), Some("7"));
        assert_eq!(field(&fields, JournalKey::Target), Some("__"));
        assert_eq!(field(&fields, JournalKey::GlibDomain), None);
        assert_eq!(
            field(&fields, JournalKey::CodeFile),
            Some("src/a\\rb\\u{202e}.rs")
        );
        assert_eq!(field(&fields, JournalKey::CodeLine), Some("0"));
        assert_eq!(
            field(&fields, JournalKey::CodeFunc),
            Some("f\\x1b[31m\\xc3")
        );
        assert_eq!(field(&fields, JournalKey::CodeModule), Some("m\\u{2028}n"));

        let empty_target = journal_fields(&JournalRecord {
            target: "",
            ..bare_record("")
        });
        assert_eq!(field(&empty_target, JournalKey::Target), Some("-"));
        assert_eq!(field(&empty_target, JournalKey::Message), Some(""));

        let huge = format!("{}\n\n", "x".repeat(MESSAGE_BYTE_CAP + 6));
        let fields = journal_fields(&bare_record(&huge));
        let expected = format!("{} [… truncated 8 bytes]", "x".repeat(MESSAGE_BYTE_CAP));
        assert_eq!(field(&fields, JournalKey::Message), Some(expected.as_str()));
    }

    #[test]
    fn journal_key_names() {
        let names: Vec<&str> = JournalKey::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "MESSAGE",
                "PRIORITY",
                "TARGET",
                "SYSLOG_IDENTIFIER",
                "GLIB_DOMAIN",
                "CODE_FILE",
                "CODE_LINE",
                "CODE_FUNC",
                "CODE_MODULE"
            ]
        );
    }

    const NO_DIRECTIVES: &str =
        "RUST_LOG has no level directives; using default filter (regex part ignored)";

    fn enabled(filter: &Filter, level: Level, target: &str) -> bool {
        filter.enabled(&Metadata::builder().level(level).target(target).build())
    }

    fn default_debug() -> String {
        format!("{:?}", effective_filter(None).0)
    }

    #[test]
    fn effective_filter_default() {
        for raw in [None, Some(""), Some("   \t")] {
            let (filter, spec, warning) = effective_filter(raw.map(OsStr::new));
            assert_eq!(spec, DEFAULT_FILTER, "{raw:?}");
            assert_eq!(warning, None, "{raw:?}");
            assert_eq!(format!("{filter:?}"), default_debug());
        }
    }

    #[test]
    fn the_default_is_info_in_debug_builds_and_warn_in_release_builds() {
        let info = Record::builder()
            .level(log::Level::Info)
            .target("tililix_gtk::tab")
            .build();
        let warn = Record::builder()
            .level(log::Level::Warn)
            .target("tililix_gtk::tab")
            .build();
        let (filter, _, _) = effective_filter(None);
        assert_eq!(filter.matches(&info), cfg!(debug_assertions));
        assert!(filter.matches(&warn), "warnings always show");
        assert_eq!(
            DEFAULT_FILTER.contains("tililix=info"),
            cfg!(debug_assertions)
        );
    }

    #[test]
    fn effective_filter_non_utf8_warns() {
        let (filter, spec, warning) = effective_filter(Some(OsStr::from_bytes(b"warn,\xff")));
        assert_eq!(spec, DEFAULT_FILTER);
        assert_eq!(
            warning.as_deref(),
            Some("RUST_LOG is not valid UTF-8; using default filter")
        );
        assert_eq!(format!("{filter:?}"), default_debug());
    }

    #[test]
    fn effective_filter_invalid_warns() {
        for raw in ["warn,foo=loud", "info/a/b", "a=b=c", "info/("] {
            let (filter, spec, warning) = effective_filter(Some(OsStr::new(raw)));
            assert_eq!(spec, DEFAULT_FILTER, "{raw}");
            let warning = warning.expect("an invalid spec warns");
            assert!(
                warning.starts_with("ignoring invalid RUST_LOG ("),
                "{warning}"
            );
            assert!(warning.ends_with("); using default filter"), "{warning}");
            assert_eq!(format!("{filter:?}"), default_debug(), "{raw}");
        }
    }

    #[test]
    fn effective_filter_no_directives_warns() {
        for raw in ["/foo", "/(", ",", " , ", " , /x", ",/a/b"] {
            let (filter, spec, warning) = effective_filter(Some(OsStr::new(raw)));
            assert_eq!(spec, DEFAULT_FILTER, "{raw}");
            assert_eq!(warning.as_deref(), Some(NO_DIRECTIVES), "{raw}");
            assert_eq!(
                format!("{filter:?}"),
                default_debug(),
                "{raw}: the regex must be dropped"
            );
        }
    }

    #[test]
    fn effective_filter_regex_applies() {
        let (filter, spec, warning) = effective_filter(Some(OsStr::new("info/keep")));
        assert_eq!(spec, "info/keep");
        assert_eq!(warning, None);
        let matches = |msg: &str| {
            filter.matches(
                &Record::builder()
                    .level(Level::Info)
                    .target("t")
                    .args(format_args!("{msg}"))
                    .build(),
            )
        };
        assert!(matches("keep me"));
        assert!(!matches("drop me"));
    }

    /// A user spec replaces the default rather than merging into it.
    #[test]
    fn effective_filter_user_spec_replaces_default() {
        let (filter, spec, warning) = effective_filter(Some(OsStr::new("gtk=debug")));
        assert_eq!(spec, "gtk=debug");
        assert_eq!(warning, None);
        assert!(enabled(&filter, Level::Debug, "gtk"));
        assert!(!enabled(&filter, Level::Error, "tililix_gtk"));
        assert!(!enabled(&filter, Level::Error, "ghostty::terminal"));
    }

    #[test]
    fn default_filter_quiets_program_scopes() {
        let (filter, _, _) = effective_filter(None);
        for quiet in [
            "ghostty::stream_terminal",
            "ghostty::osc",
            "ghostty::osc_color",
            "ghostty::simd_base64",
            "ghostty::parser",
            "ghostty::kitty",
            "ghostty::terminal_apc",
            "ghostty::terminal_dcs",
            "ghostty::terminal_tmux",
        ] {
            assert!(
                !enabled(&filter, Level::Warn, quiet),
                "{quiet} must be quiet at warn"
            );
            assert!(
                enabled(&filter, Level::Error, quiet),
                "{quiet} still shows errors"
            );
        }
        for loud in ["ghostty::terminal", "ghostty::terminal_c", "ghostty::os"] {
            assert!(
                enabled(&filter, Level::Warn, loud),
                "{loud} must show warnings"
            );
            assert!(!enabled(&filter, Level::Info, loud), "{loud} info is off");
        }
        for ours in ["tililix", "tililix_gtk", "tililix_vt::paste"] {
            assert!(enabled(&filter, Level::Info, ours), "{ours} info is on");
            assert!(!enabled(&filter, Level::Debug, ours), "{ours} debug is off");
        }
        assert!(enabled(&filter, Level::Warn, "gtk"));
        assert!(!enabled(&filter, Level::Info, "gtk"));

        // The unscoped `ghostty` target carries program-triggerable
        // warnings; quieting it must not leak into the scoped targets.
        assert!(!enabled(&filter, Level::Warn, "ghostty"));
        assert!(enabled(&filter, Level::Error, "ghostty"));
        assert!(enabled(&filter, Level::Warn, "ghostty::terminal"));
        assert!(enabled(&filter, Level::Warn, "ghostty::terminal_c"));
        assert!(!enabled(&filter, Level::Warn, "ghostty::osc"));

        // The ghostty rate-limit summary is Tililix's own diagnostic; it
        // must survive the ghostty quieting or rate limiting goes silent.
        assert!(enabled(&filter, Level::Warn, "tililix_vt::log_bridge"));
    }

    #[test]
    fn journal_stream_parse_examples() {
        assert!(journal_stream_matches(Some("8:12345"), 8, 12345));
        for other in [
            None,
            Some(""),
            Some("8:12346"),
            Some(" 8:12345"),
            Some("8:12345\n"),
            Some("08:12345"),
            Some("8:12345:1"),
            Some("0x8:12345"),
            Some("812345"),
            Some(":12345"),
            Some("8:"),
            Some("a:12345"),
            Some("8:b"),
            Some("+8:12345"),
            Some("8:+12345"),
            Some("-8:12345"),
            Some("8:-12345"),
            Some("18446744073709551616:12345"),
            Some("8:18446744073709551616"),
        ] {
            assert!(!journal_stream_matches(other, 8, 12345), "{other:?}");
        }
    }

    /// Malformed `JOURNAL_STREAM` shapes — no separator, non-digit halves, a
    /// signed prefix, an overflowing decimal run, an extra colon, or stray
    /// whitespace — mixed with well-formed `"dev:ino"` pairs so the
    /// generator also produces occasional matches.
    fn journal_stream_strategy() -> impl Strategy<Value = Option<String>> {
        let dev_ino = || (any::<u64>(), any::<u64>());
        let malformed = prop_oneof![
            Just(String::new()),
            "[0-9]{1,25}",
            "[a-zA-Z]{1,6}:[a-zA-Z]{1,6}",
            "[+-][0-9]{1,5}:[0-9]{1,5}",
            "[0-9]{1,5}:[+-][0-9]{1,5}",
            "[0-9]{20,25}:[0-9]{1,5}",
            "[0-9]{1,5}:[0-9]{20,25}",
            dev_ino().prop_map(|(d, i)| format!("{d}:{i}:{d}")),
            dev_ino().prop_map(|(d, i)| format!(" {d}:{i}")),
            dev_ino().prop_map(|(d, i)| format!("{d}:{i}\n")),
        ];
        let well_formed = dev_ino().prop_map(|(d, i)| format!("{d}:{i}"));
        proptest::option::of(prop_oneof![3 => malformed, 1 => well_formed])
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// The predicate is exact-string equality against `"dev:ino"`, for
        /// any input, including malformed shapes that resemble but do not
        /// parse as a `(dev, ino)` pair — the implementation never parses
        /// `journal_stream` at all, so it cannot panic on it.
        #[test]
        fn journal_stream_matches_agrees_with_oracle(
            journal_stream in journal_stream_strategy(),
            dev in any::<u64>(),
            ino in any::<u64>(),
        ) {
            let expected = journal_stream.as_deref() == Some(format!("{dev}:{ino}").as_str());
            prop_assert_eq!(journal_stream_matches(journal_stream.as_deref(), dev, ino), expected);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn zero_directive_specs_detected(
            spec in prop_oneof!["[ ,\t]{0,6},[ ,\t]{0,6}(/.{0,8})?", "[ \t]{0,6}/.{0,8}"]
        ) {
            let (filter, used, warning) = effective_filter(Some(OsStr::new(&spec)));
            prop_assert_eq!(used.as_ref(), DEFAULT_FILTER);
            prop_assert_eq!(warning.as_deref(), Some(NO_DIRECTIVES));
            prop_assert_eq!(format!("{filter:?}"), default_debug());
        }
    }

    /// `PRIORITY` digits, restated from the spec table rather than read
    /// from `journal_priority`.
    fn priority_oracle(level: Level) -> &'static str {
        match level {
            Level::Error => "3",
            Level::Warn => "4",
            Level::Info => "6",
            Level::Debug | Level::Trace => "7",
        }
    }

    /// Lossy UTF-8 rendering (`\xNN` per invalid byte), written against
    /// `std::str::from_utf8` rather than `LossyBytes`.
    fn lossy_oracle(mut bytes: &[u8]) -> String {
        let mut out = String::new();
        loop {
            match std::str::from_utf8(bytes) {
                Ok(valid) => {
                    out.push_str(valid);
                    return out;
                }
                Err(err) => {
                    let (valid, rest) = bytes.split_at(err.valid_up_to());
                    out.push_str(std::str::from_utf8(valid).expect("valid prefix"));
                    let bad = err.error_len().unwrap_or(rest.len());
                    for byte in &rest[..bad] {
                        out.push_str(&format!("\\x{byte:02x}"));
                    }
                    bytes = &rest[bad..];
                }
            }
        }
    }

    #[derive(Debug, Clone)]
    struct OwnedRecord {
        level: Level,
        target: String,
        message: String,
        file: Option<String>,
        line: Option<u32>,
        func: Option<Vec<u8>>,
        glib_domain: Option<Vec<u8>>,
        module_path: Option<String>,
    }

    impl OwnedRecord {
        fn borrow(&self) -> JournalRecord<'_> {
            JournalRecord {
                level: self.level,
                target: &self.target,
                message: &self.message,
                file: self.file.as_deref(),
                line: self.line,
                func: self.func.as_deref(),
                glib_domain: self.glib_domain.as_deref(),
                module_path: self.module_path.as_deref(),
            }
        }
    }

    /// Raw bytes: pure noise, or tricky text (controls, bidi, CR) as bytes.
    fn hostile_bytes() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            proptest::collection::vec(any::<u8>(), 0..24),
            tricky_string(24).prop_map(String::into_bytes),
        ]
    }

    /// Every field hostile and every optional field independently absent:
    /// messages short, many-line, near and far past the byte cap; file names
    /// that were non-UTF-8 upstream (rendered lossy, as the GTK side does).
    fn any_record() -> impl Strategy<Value = OwnedRecord> {
        let file = prop_oneof![
            tricky_string(24),
            hostile_bytes().prop_map(|b| LossyBytes(&b).to_string()),
        ];
        let domain = prop_oneof![any_domain_bytes(), hostile_bytes()];
        (
            any_level(),
            tricky_string(24),
            prop_oneof![3 => any_message(), 1 => near_cap_string()],
            proptest::option::of(file),
            proptest::option::of(any::<u32>()),
            proptest::option::of(hostile_bytes()),
            proptest::option::of(domain),
            proptest::option::of(tricky_string(24)),
        )
            .prop_map(
                |(level, target, message, file, line, func, glib_domain, module_path)| {
                    OwnedRecord {
                        level,
                        target,
                        message,
                        file,
                        line,
                        func,
                        glib_domain,
                        module_path,
                    }
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Also pins emission order: keys appear in `JournalKey::ALL` order.
        #[test]
        fn journal_fields_have_fixed_key_set(record in any_record()) {
            let fields = journal_fields(&record.borrow());
            let keys = keys(&fields);
            for required in [
                JournalKey::Message,
                JournalKey::Priority,
                JournalKey::Target,
                JournalKey::SyslogIdentifier,
            ] {
                prop_assert_eq!(keys.iter().filter(|&&k| k == required).count(), 1, "{:?}", required);
            }
            let in_order: Vec<JournalKey> =
                JournalKey::ALL.iter().copied().filter(|k| keys.contains(k)).collect();
            prop_assert_eq!(&in_order, &keys);
        }

        #[test]
        fn journal_values_are_escaped(record in any_record()) {
            let fields = journal_fields(&record.borrow());
            for (key, value) in &fields {
                let text = std::str::from_utf8(value).expect("journal values are UTF-8");
                let lf_allowed = *key == JournalKey::Message;
                prop_assert!(
                    !text.chars().any(|c| forbidden(c) && !(lf_allowed && c == '\n')),
                    "{key:?}: {text:?}"
                );
            }
            let (capped, cut) = cap16k(&record.message);
            let mut expected = String::new();
            escape_message_journal(trim_trailing_lf(capped), &mut expected);
            if cut > 0 {
                expected.push_str(&format!(" [… truncated {cut} bytes]"));
            }
            prop_assert_eq!(field(&fields, JournalKey::Message), Some(expected.as_str()));
        }

        /// Every value against its table formula; lossy decoding and
        /// priorities come from test-side oracles.
        #[test]
        fn journal_values_match_table(record in any_record()) {
            let fields = journal_fields(&record.borrow());
            prop_assert_eq!(field(&fields, JournalKey::Priority), Some(priority_oracle(record.level)));
            let target = field(&fields, JournalKey::Target).expect("TARGET");
            prop_assert_eq!(target, token_escape(&record.target));
            prop_assert!(!target.is_empty() && !target.contains(char::is_whitespace));
            prop_assert_eq!(field(&fields, JournalKey::SyslogIdentifier), Some("tililix"));
            if let Some(domain) = field(&fields, JournalKey::GlibDomain) {
                let raw = record.glib_domain.as_deref().expect("domain known");
                prop_assert_eq!(domain, token_escape(&lossy_oracle(raw)));
                prop_assert!(!domain.contains(char::is_whitespace));
            }
            if let Some(file) = field(&fields, JournalKey::CodeFile) {
                prop_assert_eq!(file, escaped(record.file.as_deref().expect("file known")));
            }
            if let Some(func) = field(&fields, JournalKey::CodeFunc) {
                let raw = record.func.as_deref().expect("func known");
                prop_assert_eq!(func, escaped(&lossy_oracle(raw)));
            }
            if let Some(module) = field(&fields, JournalKey::CodeModule) {
                let raw = record.module_path.as_deref().expect("module known");
                prop_assert_eq!(module, escaped(raw));
            }
        }

        #[test]
        fn journal_optional_fields_present_iff_known(record in any_record()) {
            let fields = journal_fields(&record.borrow());
            let known_domain = record.glib_domain.as_ref().is_some_and(|d| !d.is_empty());
            prop_assert_eq!(field(&fields, JournalKey::GlibDomain).is_some(), known_domain);
            prop_assert_eq!(field(&fields, JournalKey::CodeFile).is_some(), record.file.is_some());
            prop_assert_eq!(field(&fields, JournalKey::CodeFunc).is_some(), record.func.is_some());
            prop_assert_eq!(
                field(&fields, JournalKey::CodeModule).is_some(),
                record.module_path.is_some()
            );
            let line = record.line.map(|l| l.to_string());
            prop_assert_eq!(field(&fields, JournalKey::CodeLine), line.as_deref());
        }
    }
}
