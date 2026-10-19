//! The crate's only `unsafe` code: `setlocale` and glibc's libintl calls.
//!
//! `setlocale` is not thread-safe (another thread reading the locale while it
//! changes is undefined behaviour), so [`set_locale_from_env`] checks itself
//! that the process has one thread before calling it.
//!
//! libintl is declared here, not through a binding crate: gettext-rs panics
//! on an interior NUL and on a non-UTF-8 catalogue result. glibc exports
//! these functions from `libc.so`, so nothing else is linked; `setlocale`
//! and the `LC_*` values come from the `libc` crate.

use std::ffi::{c_char, c_int, c_ulong, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::init::{thread_count, LocaleOutcome};

extern "C" {
    fn textdomain(domainname: *const c_char) -> *mut c_char;
    fn bindtextdomain(domainname: *const c_char, dirname: *const c_char) -> *mut c_char;
    fn bind_textdomain_codeset(domainname: *const c_char, codeset: *const c_char) -> *mut c_char;
    fn dcgettext(domainname: *const c_char, msgid: *const c_char, category: c_int) -> *mut c_char;
    fn dcngettext(
        domainname: *const c_char,
        msgid1: *const c_char,
        msgid2: *const c_char,
        n: c_ulong,
        category: c_int,
    ) -> *mut c_char;
}

/// Every category `LC_ALL` covers, retried one by one when `LC_ALL` fails.
const CATEGORIES: [(c_int, &str); 12] = [
    (libc::LC_CTYPE, "LC_CTYPE"),
    (libc::LC_NUMERIC, "LC_NUMERIC"),
    (libc::LC_TIME, "LC_TIME"),
    (libc::LC_COLLATE, "LC_COLLATE"),
    (libc::LC_MONETARY, "LC_MONETARY"),
    (libc::LC_MESSAGES, "LC_MESSAGES"),
    (libc::LC_PAPER, "LC_PAPER"),
    (libc::LC_NAME, "LC_NAME"),
    (libc::LC_ADDRESS, "LC_ADDRESS"),
    (libc::LC_TELEPHONE, "LC_TELEPHONE"),
    (libc::LC_MEASUREMENT, "LC_MEASUREMENT"),
    (libc::LC_IDENTIFICATION, "LC_IDENTIFICATION"),
];

/// `setlocale(LC_ALL, "")`, then each category alone if that fails. Not
/// called at all (`Refused`) unless this is the process's only thread.
pub(crate) fn set_locale_from_env() -> LocaleOutcome {
    match thread_count() {
        Some(1) => {}
        threads => return LocaleOutcome::Refused { threads },
    }
    // SAFETY: the process has exactly one thread, the one running this code,
    // so no other thread can exist while the setlocale calls below run.
    if unsafe { set_from_env(libc::LC_ALL) } {
        return LocaleOutcome::Set;
    }
    let failed: Vec<&'static str> = CATEGORIES
        .iter()
        // SAFETY: as above, still a single thread.
        .filter(|(category, _)| !unsafe { set_from_env(*category) })
        .map(|(_, name)| *name)
        .collect();
    if failed.len() == CATEGORIES.len() {
        LocaleOutcome::Failed
    } else {
        LocaleOutcome::Partial { failed }
    }
}

/// `setlocale(category, "")`; true on success.
///
/// # Safety
///
/// No other thread may exist (glibc's setlocale is not thread-safe).
unsafe fn set_from_env(category: c_int) -> bool {
    // SAFETY: "" is a valid C string; the caller guarantees a single thread.
    unsafe { !libc::setlocale(category, c"".as_ptr()).is_null() }
}

/// Binds the domain to `dir` with UTF-8 output and makes it the default domain.
pub(crate) fn bind_domain(dir: &Path) -> Result<(), String> {
    let dir_c = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| format!("{} holds a NUL byte", dir.display()))?;
    // SAFETY: every argument is a valid C string outliving the call; glibc
    // copies them and guards its domain list with a lock.
    unsafe {
        if bindtextdomain(DOMAIN_C.as_ptr(), dir_c.as_ptr()).is_null() {
            return Err(format!(
                "bindtextdomain: {}",
                std::io::Error::last_os_error()
            ));
        }
        if bind_textdomain_codeset(DOMAIN_C.as_ptr(), c"UTF-8".as_ptr()).is_null() {
            return Err(format!(
                "bind_textdomain_codeset: {}",
                std::io::Error::last_os_error()
            ));
        }
        if textdomain(DOMAIN_C.as_ptr()).is_null() {
            return Err(format!("textdomain: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// [`crate::DOMAIN`] as a C string.
pub(crate) const DOMAIN_C: &CStr = c"tililix";

/// The catalogue's translation of `key` (a msgid, or `ctxt\x04msgid`).
///
/// `None` when `key` holds a NUL byte, has no entry (glibc then returns the
/// very pointer it was given), or the entry is not UTF-8: never a lossy
/// decode, never a context-less fallback.
pub(crate) fn translate(key: &str) -> Option<String> {
    let key = CString::new(key).ok()?;
    // SAFETY: both strings are valid and NUL-terminated. The result is `key`'s
    // own pointer or points into a catalogue glibc keeps mapped; it is copied
    // before `key` is dropped.
    unsafe {
        let found = dcgettext(DOMAIN_C.as_ptr(), key.as_ptr(), libc::LC_MESSAGES);
        if found.is_null() || found.cast_const() == key.as_ptr() {
            return None;
        }
        CStr::from_ptr(found).to_str().ok().map(str::to_owned)
    }
}

/// The catalogue's form of `key`/`msgid_plural` for `n`; `None` as for
/// [`translate`] (no entry: glibc returns one of the two pointers it got).
pub(crate) fn translate_plural(key: &str, msgid_plural: &str, n: u32) -> Option<String> {
    let key = CString::new(key).ok()?;
    let plural = CString::new(msgid_plural).ok()?;
    // SAFETY: as in `translate`; the result is copied before either argument
    // is dropped.
    unsafe {
        let found = dcngettext(
            DOMAIN_C.as_ptr(),
            key.as_ptr(),
            plural.as_ptr(),
            c_ulong::from(n),
            libc::LC_MESSAGES,
        );
        if found.is_null()
            || found.cast_const() == key.as_ptr()
            || found.cast_const() == plural.as_ptr()
        {
            return None;
        }
        CStr::from_ptr(found).to_str().ok().map(str::to_owned)
    }
}
