//! Every `unsafe` block of tililix-render, one section per owner, each behind a safe fn.

// == thread cpu clock ==

/// CPU time of the calling thread. `CLOCK_THREAD_CPUTIME_ID` cannot fail on Linux; if it
/// ever did, zero is returned rather than a wall-clock substitute.
pub(crate) fn thread_cpu_time() -> std::time::Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec for the duration of the call.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    if rc != 0 {
        return std::time::Duration::ZERO;
    }
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nanos = u32::try_from(ts.tv_nsec).unwrap_or(0);
    std::time::Duration::new(secs, nanos)
}

// == pango cairo font options ==

/// Hint style of `ctx`'s Cairo font options; `None` when the context has none set.
pub(crate) fn context_hint_style(ctx: &pango::Context) -> Option<cairo::HintStyle> {
    use glib::translate::ToGlibPtr;
    let raw = ToGlibPtr::<*mut pango::ffi::PangoContext>::to_glib_none(ctx).0;
    // SAFETY: `raw` is borrowed from `ctx`, alive for the whole call. The options are owned
    // by the context (transfer none) and only read here, before anything can replace them.
    unsafe {
        let options = pangocairo::ffi::pango_cairo_context_get_font_options(raw);
        if options.is_null() {
            return None;
        }
        Some(cairo::HintStyle::from(
            cairo::ffi::cairo_font_options_get_hint_style(options),
        ))
    }
}

// == pango font face ==

/// "family\u{1f}face" of the face `font` was loaded from; empty when Pango has no face for
/// it, as for faces fontconfig synthesises (embolden, oblique matrix), where the binding's
/// non-null `Font::face` would panic.
pub(crate) fn font_face_name(font: &pango::Font) -> String {
    use glib::translate::{from_glib_none, ToGlibPtr};
    use pango::prelude::*;
    let raw = ToGlibPtr::<*mut pango::ffi::PangoFont>::to_glib_none(font).0;
    // SAFETY: `raw` is borrowed from `font`, alive for the whole call. The face is owned by
    // the fontmap (transfer none); `from_glib_none` takes its own reference before use.
    let face: Option<pango::FontFace> = unsafe {
        let face = pango::ffi::pango_font_get_face(raw);
        (!face.is_null()).then(|| from_glib_none(face))
    };
    face.map(|face| format!("{}\u{1f}{}", face.family().name(), face.face_name()))
        .unwrap_or_default()
}

// == pango / harfbuzz ==

// == epoxy / gl ==

// == egl harness ==
