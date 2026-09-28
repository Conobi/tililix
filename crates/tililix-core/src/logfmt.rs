//! Pure log formatting and policy shared by every log source.
//!
//! GTK-free and I/O-free. The GTK crate supplies the clock, the output
//! stream and GLib's field plumbing; everything that decides what a text
//! line or a journal entry contains lives here so it can be property-tested.

use std::fmt::{self, Write as _};

use jiff::tz::TimeZone;
use jiff::Timestamp;
use log::{Level, LevelFilter};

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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// 10 000 cases by default; `PROPTEST_CASES` overrides it (the mutation
    /// run lowers it).
    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(10_000)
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
}
