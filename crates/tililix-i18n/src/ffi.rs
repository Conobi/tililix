//! The crate's only `unsafe` code: glibc's libintl lookups (Task 3 adds
//! `setlocale` and the domain binding).
//!
//! libintl is declared here, not through a binding crate: gettext-rs panics
//! on an interior NUL and on a non-UTF-8 catalogue result. glibc exports
//! these functions from `libc.so`, so nothing else is linked.

use std::ffi::{c_char, c_int, c_ulong, CStr, CString};

extern "C" {
    fn dcgettext(domainname: *const c_char, msgid: *const c_char, category: c_int) -> *mut c_char;
    fn dcngettext(
        domainname: *const c_char,
        msgid1: *const c_char,
        msgid2: *const c_char,
        n: c_ulong,
        category: c_int,
    ) -> *mut c_char;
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
