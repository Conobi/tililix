//! One log format for everything the process prints: Rust `log` records,
//! libghostty-vt's internal logs and GLib/GTK/Adwaita messages go through
//! the same filter (`RUST_LOG`) and the same formatter. When stderr is the systemd journal, records become native
//! journal entries instead of text lines.

use std::cell::Cell;
use std::io::{IsTerminal, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::sync::OnceLock;

use glib::{LogField, LogLevel, LogLevels, LogWriterOutput};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use log::{Level, Log, Metadata, Record};
use tililix_core::cli::style;
use tililix_core::logfmt::{self, FatalMask, Filter, GlibSeverity, JournalKey, JournalRecord};

static LOGGER: OnceLock<Logger> = OnceLock::new();

thread_local! {
    /// Set while a record is being emitted, so a GLib message raised from
    /// inside our own output path is written as plain text, never recursing.
    static EMITTING: Cell<bool> = const { Cell::new(false) };
}

struct Logger {
    filter: Filter,
    journal: bool,
    colour: bool,
    tz: TimeZone,
}

/// A record from any source, before formatting.
struct Entry<'a> {
    level: Level,
    target: &'a str,
    message: &'a str,
    file: Option<&'a str>,
    line: Option<u32>,
    func: Option<&'a [u8]>,
    glib_domain: Option<&'a [u8]>,
    module_path: Option<&'a str>,
}

/// Install the unified logger and the GLib writer.
///
/// Must run first in `main`, before GTK or any other code logs: GLib's
/// writer can be set only once, and messages emitted earlier use GLib's own
/// format.
pub fn init() {
    let (filter, _spec, warning) =
        logfmt::effective_filter(std::env::var_os("RUST_LOG").as_deref());
    let (tz, tz_warning) = match TimeZone::try_system() {
        Ok(tz) => (tz, None),
        Err(e) => (
            TimeZone::UTC,
            Some(format!("local time zone unknown ({e}), logging in UTC")),
        ),
    };
    let max_level = filter.filter();
    let logger = LOGGER.get_or_init(|| Logger {
        filter,
        journal: stderr_is_journal(),
        colour: style::enabled(
            std::io::stderr().is_terminal(),
            std::env::var_os("NO_COLOR").as_deref(),
        ),
        tz,
    });
    if log::set_logger(logger).is_err() {
        return;
    }
    log::set_max_level(max_level);

    if !tililix_vt::log_bridge::install() {
        log::warn!("libghostty-vt refused the log callback; its messages are dropped");
    }

    let mask = FatalMask(fatal_mask().bits());
    glib::log_set_writer_func(move |level, fields| glib_writer(level, fields, mask));

    for w in [warning, tz_warning].into_iter().flatten() {
        log::warn!("{w}");
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.filter.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        if !self.filter.matches(record) {
            return;
        }
        let message = record.args().to_string();
        self.emit(&Entry {
            level: record.level(),
            target: record.target(),
            message: &message,
            file: record.file(),
            line: record.line(),
            func: None,
            glib_domain: None,
            module_path: record.module_path(),
        });
    }

    fn flush(&self) {}
}

impl Logger {
    fn emit(&self, entry: &Entry<'_>) {
        let nested = EMITTING.with(|e| e.replace(true));
        if !nested && self.journal && write_journal(entry) {
            EMITTING.with(|e| e.set(false));
            return;
        }
        let clock = logfmt::wall_clock(Timestamp::now(), &self.tz);
        let line = logfmt::format_record(
            Some(clock),
            entry.level,
            entry.target,
            entry.message,
            self.colour,
        );
        // Nothing sensible to do if stderr itself is gone.
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
        if !nested {
            EMITTING.with(|e| e.set(false));
        }
    }
}

/// Route one GLib structured message through our logger.
fn glib_writer(level: LogLevel, fields: &[LogField<'_>], mask: FatalMask) -> LogWriterOutput {
    let sev = severity(level);
    if logfmt::writer_fast_path_drops(sev, log::max_level(), mask) {
        return LogWriterOutput::Handled;
    }
    let Some(logger) = LOGGER.get() else {
        return LogWriterOutput::Unhandled;
    };

    // GLib's default handler puts GLIB_OLD_LOG_API first for g_log() calls;
    // GLib aborts those itself when they are fatal.
    let old_api = fields
        .first()
        .is_some_and(|f| key_is(f, "GLIB_OLD_LOG_API"));
    let (mut message, mut domain, mut file, mut line, mut func) = (None, None, None, None, None);
    for field in fields {
        let value = field.value_bytes();
        if key_is(field, "MESSAGE") {
            message = value;
        } else if key_is(field, "GLIB_DOMAIN") {
            domain = value;
        } else if key_is(field, "CODE_FILE") {
            file = value;
        } else if key_is(field, "CODE_LINE") {
            line = value.and_then(|v| std::str::from_utf8(v).ok()?.parse().ok());
        } else if key_is(field, "CODE_FUNC") {
            func = value;
        }
    }

    let target = logfmt::map_glib_domain(domain);
    let log_level = logfmt::glib_to_log_level(sev);
    let (print_anyway, self_abort) = logfmt::fatal_decision(sev, old_api, mask);
    let enabled = logger
        .filter
        .enabled(&Metadata::builder().level(log_level).target(&target).build());
    if print_anyway || enabled {
        let message = String::from_utf8_lossy(message.unwrap_or_default());
        let file = file.map(String::from_utf8_lossy);
        logger.emit(&Entry {
            level: log_level,
            target: &target,
            message: &message,
            file: file.as_deref(),
            line,
            func,
            glib_domain: domain,
            module_path: None,
        });
    }
    if self_abort {
        std::process::abort();
    }
    LogWriterOutput::Handled
}

/// GLib field keys are ASCII constants, so `key()` (which unwraps UTF-8)
/// cannot fail in practice.
fn key_is(field: &LogField<'_>, key: &str) -> bool {
    field.key() == key
}

fn severity(level: LogLevel) -> GlibSeverity {
    match level {
        LogLevel::Error => GlibSeverity::Error,
        LogLevel::Critical => GlibSeverity::Critical,
        LogLevel::Warning => GlibSeverity::Warning,
        LogLevel::Message => GlibSeverity::Message,
        LogLevel::Info => GlibSeverity::Info,
        LogLevel::Debug => GlibSeverity::Debug,
    }
}

/// Write one native journal entry; `false` means the journal refused it.
fn write_journal(entry: &Entry<'_>) -> bool {
    let fields = logfmt::journal_fields(&JournalRecord {
        level: entry.level,
        target: entry.target,
        message: entry.message,
        file: entry.file,
        line: entry.line,
        func: entry.func,
        glib_domain: entry.glib_domain,
        module_path: entry.module_path,
    });
    let fields: Vec<LogField<'_>> = fields
        .iter()
        .map(|(key, value)| LogField::new(journal_key(*key), value))
        .collect();
    // Never pass LogLevel::Error: GLib treats it as fatal.
    let level = match entry.level {
        Level::Error => LogLevel::Critical,
        Level::Warn => LogLevel::Warning,
        Level::Info => LogLevel::Info,
        Level::Debug | Level::Trace => LogLevel::Debug,
    };
    glib::log_writer_journald(level, &fields) == LogWriterOutput::Handled
}

fn journal_key(key: JournalKey) -> &'static glib::GStr {
    match key {
        JournalKey::Message => glib::gstr!("MESSAGE"),
        JournalKey::Priority => glib::gstr!("PRIORITY"),
        JournalKey::Target => glib::gstr!("TARGET"),
        JournalKey::SyslogIdentifier => glib::gstr!("SYSLOG_IDENTIFIER"),
        JournalKey::GlibDomain => glib::gstr!("GLIB_DOMAIN"),
        JournalKey::CodeFile => glib::gstr!("CODE_FILE"),
        JournalKey::CodeLine => glib::gstr!("CODE_LINE"),
        JournalKey::CodeFunc => glib::gstr!("CODE_FUNC"),
        JournalKey::CodeModule => glib::gstr!("CODE_MODULE"),
    }
}

/// True when stderr is the stream systemd set up for us (`JOURNAL_STREAM`
/// names its device and inode); an inherited variable with stderr redirected
/// elsewhere keeps text output.
fn stderr_is_journal() -> bool {
    let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() else {
        return false;
    };
    let Ok(meta) = std::fs::File::from(fd).metadata() else {
        return false;
    };
    let stream = std::env::var("JOURNAL_STREAM").ok();
    logfmt::journal_stream_matches(stream.as_deref(), meta.dev(), meta.ino())
}

/// GLib's always-fatal mask (set from `G_DEBUG=fatal-warnings` and friends).
/// GLib only exposes it through the setter, so read it by swapping it out
/// and straight back.
fn fatal_mask() -> LogLevels {
    let mask = glib::log_set_always_fatal(LogLevels::empty());
    glib::log_set_always_fatal(mask);
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_keys_match_core_names() {
        for key in JournalKey::ALL {
            assert_eq!(journal_key(key).as_str(), key.as_str());
        }
    }

    #[test]
    fn mirrored_glib_bits_match_glib() {
        use tililix_core::logfmt::glib_level_bits as bits;
        assert_eq!(bits::ERROR, glib::ffi::G_LOG_LEVEL_ERROR);
        assert_eq!(bits::CRITICAL, glib::ffi::G_LOG_LEVEL_CRITICAL);
        assert_eq!(bits::WARNING, glib::ffi::G_LOG_LEVEL_WARNING);
        assert_eq!(bits::MESSAGE, glib::ffi::G_LOG_LEVEL_MESSAGE);
        assert_eq!(bits::INFO, glib::ffi::G_LOG_LEVEL_INFO);
        assert_eq!(bits::DEBUG, glib::ffi::G_LOG_LEVEL_DEBUG);
    }
}
