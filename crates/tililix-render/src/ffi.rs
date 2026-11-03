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

// == pango weight ==

/// The `pango::Weight` of the integer `PangoWeight` value `weight`: a named weight gets its
/// variant, any other value (350 → Semilight is named, 450 is not) the binding's catch-all,
/// so it reaches Pango unchanged. This is the binding's own conversion; it is `unsafe` only
/// because `from_glib` is, and an enum conversion has no precondition.
pub(crate) fn pango_weight_from_raw(weight: i32) -> pango::Weight {
    // SAFETY: `PangoWeight` is a plain C int enum; the conversion only maps the integer and
    // keeps any unnamed value as is.
    unsafe { glib::translate::from_glib(weight) }
}

// == pango / harfbuzz ==

pub(crate) use pango_hb::{
    glyph_is_color, ot_feature_characters, ot_feature_input_glyphs, ot_feature_label,
    ot_feature_tags, OtTable,
};

/// Pango glyph attributes and HarfBuzz OpenType layout and name tables. The fonts are the
/// caller's; nothing here outlives the borrowed `pango::Font`.
mod pango_hb {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    use std::ptr::null_mut;

    use glib::translate::ToGlibPtr;

    /// An OpenType table that carries a FeatureList.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum OtTable {
        /// Glyph substitution: ligatures, stylistic sets, character variants.
        Gsub,
        /// Glyph positioning: kerning, mark placement.
        Gpos,
    }

    impl OtTable {
        /// The table's `hb_tag_t` (big-endian ASCII).
        fn tag(self) -> u32 {
            match self {
                OtTable::Gsub => u32::from_be_bytes(*b"GSUB"),
                OtTable::Gpos => u32::from_be_bytes(*b"GPOS"),
            }
        }
    }

    #[link(name = "harfbuzz")]
    extern "C" {
        /// The face of an `hb_font_t`; owned by the font, no reference transferred.
        fn hb_font_get_face(font: *mut c_void) -> *mut c_void;
        /// Writes up to `*feature_count` tags from `start_offset`, stores how many it wrote and
        /// returns the table's total.
        fn hb_ot_layout_table_get_feature_tags(
            face: *mut c_void,
            table_tag: u32,
            start_offset: c_uint,
            feature_count: *mut c_uint,
            feature_tags: *mut u32,
        ) -> c_uint;
        /// Name ids of a feature's UI strings; returns false when the feature has none.
        fn hb_ot_layout_feature_get_name_ids(
            face: *mut c_void,
            table_tag: u32,
            feature_index: c_uint,
            label_id: *mut c_uint,
            tooltip_id: *mut c_uint,
            sample_id: *mut c_uint,
            num_named_parameters: *mut c_uint,
            first_param_id: *mut c_uint,
        ) -> c_int;
        /// Copies a `name` table string as UTF-8; returns its full length without the NUL.
        fn hb_ot_name_get_utf8(
            face: *mut c_void,
            name_id: c_uint,
            language: *const c_void,
            text_size: *mut c_uint,
            text: *mut c_char,
        ) -> c_uint;
        /// Interned `hb_language_t` for a BCP 47 tag.
        fn hb_language_from_string(tag: *const c_char, len: c_int) -> *const c_void;
        /// Writes up to `*char_count` of the characters a cvNN feature's parameters name,
        /// stores how many it wrote and returns the total; zero for any other feature.
        fn hb_ot_layout_feature_get_characters(
            face: *mut c_void,
            table_tag: u32,
            feature_index: c_uint,
            start_offset: c_uint,
            char_count: *mut c_uint,
            characters: *mut u32,
        ) -> c_uint;
        /// Writes up to `*lookup_count` lookup indexes of a feature, stores how many it
        /// wrote and returns the total.
        fn hb_ot_layout_feature_get_lookups(
            face: *mut c_void,
            table_tag: u32,
            feature_index: c_uint,
            start_offset: c_uint,
            lookup_count: *mut c_uint,
            lookup_indexes: *mut c_uint,
        ) -> c_uint;
        /// Adds a lookup's glyphs to the given sets; each set may be NULL.
        fn hb_ot_layout_lookup_collect_glyphs(
            face: *mut c_void,
            table_tag: u32,
            lookup_index: c_uint,
            glyphs_before: *mut c_void,
            glyphs_input: *mut c_void,
            glyphs_after: *mut c_void,
            glyphs_output: *mut c_void,
        );
        /// A new empty set, or HarfBuzz's inert empty set when allocation fails; never NULL.
        fn hb_set_create() -> *mut c_void;
        /// Drops the caller's reference.
        fn hb_set_destroy(set: *mut c_void);
        /// Advances `*codepoint` to the next member (start from `HB_SET_VALUE_INVALID`);
        /// false past the last one.
        fn hb_set_next(set: *const c_void, codepoint: *mut u32) -> c_int;
    }

    // PangoGlyphVisAttr is `guint is_cluster_start : 1; guint is_color : 1;`, which
    // pango-sys declares as one `guint` named `is_cluster_start`. GCC and Clang (the only
    // compilers Pango's Linux ABI is built with) allocate bitfields from the low bit of the
    // word on little-endian targets and from the high bit on big-endian ones;
    // `the_cluster_start_bit_is_where_the_layout_puts_it` checks the first field against
    // what Pango wrote.
    /// The `is_cluster_start` bit of PangoGlyphVisAttr's word.
    #[cfg(target_endian = "little")]
    const VIS_ATTR_IS_CLUSTER_START: c_uint = 1;
    #[cfg(target_endian = "big")]
    const VIS_ATTR_IS_CLUSTER_START: c_uint = 1 << (c_uint::BITS - 1);
    /// The `is_color` bit, next to `is_cluster_start` in allocation order.
    #[cfg(target_endian = "little")]
    const VIS_ATTR_IS_COLOR: c_uint = VIS_ATTR_IS_CLUSTER_START << 1;
    #[cfg(target_endian = "big")]
    const VIS_ATTR_IS_COLOR: c_uint = VIS_ATTR_IS_CLUSTER_START >> 1;

    /// PangoGlyphVisAttr of the shaped glyph as its raw bitfield word.
    fn vis_attr_word(info: &pango::GlyphInfo) -> c_uint {
        let ptr: *const pango_sys::PangoGlyphInfo = info.to_glib_none().0;
        // SAFETY: `ptr` points at the GlyphInfo borrowed for this call; `attr` is a plain
        // `guint` bitfield word (layout above), read by value.
        unsafe { (*ptr).attr.is_cluster_start }
    }

    /// Whether Pango marked the shaped glyph as a colour glyph (COLR, CBDT/sbix, SVG).
    pub(crate) fn glyph_is_color(info: &pango::GlyphInfo) -> bool {
        vis_attr_word(info) & VIS_ATTR_IS_COLOR != 0
    }

    /// The HarfBuzz face behind `font`, valid while `font` lives; None for a font without one
    /// or whose fontmap is gone (a fontconfig font only holds its fontmap weakly, and Pango
    /// dereferences it unchecked when it creates the hb_font).
    fn hb_face(font: &pango::Font) -> Option<*mut c_void> {
        let raw: *mut pango_sys::PangoFont = font.to_glib_none().0;
        // SAFETY: `raw` is a live PangoFont for the borrow; the fontmap is returned without a
        // reference and only compared with NULL.
        if unsafe { pango_sys::pango_font_get_font_map(raw) }.is_null() {
            return None;
        }
        // SAFETY: `raw` is a live PangoFont with a live fontmap. Pango returns the font's cached
        // hb_font_t (owned by the font, no reference transferred) or NULL.
        let hb_font = unsafe { pango_sys::pango_font_get_hb_font(raw) }.cast_mut();
        if hb_font.is_null() {
            return None;
        }
        // SAFETY: `hb_font` is non-null and owned by `font`, which outlives this call.
        let face = unsafe { hb_font_get_face(hb_font) };
        (!face.is_null()).then_some(face)
    }

    /// Feature tags of `table` in FeatureList order (position = feature index), duplicates kept.
    pub(crate) fn ot_feature_tags(font: &pango::Font, table: OtTable) -> Vec<[u8; 4]> {
        let Some(face) = hb_face(font) else {
            return Vec::new();
        };
        let mut none: c_uint = 0;
        // SAFETY: `face` lives as long as `font`; a zero count with a NULL array only returns
        // the total.
        let total = unsafe {
            hb_ot_layout_table_get_feature_tags(face, table.tag(), 0, &mut none, null_mut())
        };
        let mut tags = vec![0u32; total as usize];
        let mut count = total;
        // SAFETY: `tags` has `count` writable u32 slots; HarfBuzz writes at most `count` tags
        // and stores how many it wrote.
        unsafe {
            hb_ot_layout_table_get_feature_tags(face, table.tag(), 0, &mut count, tags.as_mut_ptr())
        };
        tags.truncate(count as usize);
        tags.into_iter().map(u32::to_be_bytes).collect()
    }

    /// `hb_ot_name_id_t` meaning "no name".
    const NAME_ID_INVALID: c_uint = 0xFFFF;

    /// The font's English UI label for feature `index` of `table` (ssNN/cvNN names), raw:
    /// untrusted text, invalid UTF-8 replaced. Callers sanitise it.
    pub(crate) fn ot_feature_label(
        font: &pango::Font,
        table: OtTable,
        index: u32,
    ) -> Option<String> {
        let face = hb_face(font)?;
        let mut label: c_uint = NAME_ID_INVALID;
        // SAFETY: `face` lives as long as `font`; NULL is allowed for every id we do not read.
        let found = unsafe {
            hb_ot_layout_feature_get_name_ids(
                face,
                table.tag(),
                index,
                &mut label,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if found == 0 || label == NAME_ID_INVALID {
            return None;
        }
        // SAFETY: a static two-byte tag; HarfBuzz copies and interns it.
        let english = unsafe { hb_language_from_string(c"en".as_ptr(), 2) };
        let mut probe: c_uint = 0;
        // SAFETY: a zero size with a NULL buffer only returns the length.
        let len = unsafe { hb_ot_name_get_utf8(face, label, english, &mut probe, null_mut()) };
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len as usize + 1];
        let mut size = len + 1;
        // SAFETY: `buf` has `size` writable bytes; HarfBuzz writes at most `size` bytes
        // including the NUL and stores the text length back in `size`.
        unsafe { hb_ot_name_get_utf8(face, label, english, &mut size, buf.as_mut_ptr().cast()) };
        buf.truncate(size as usize);
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Most characters or lookups read from one feature: font data sizes the buffers, and a
    /// preview needs only a few.
    const MAX_FEATURE_ITEMS: c_uint = 1024;

    /// The characters cvNN feature `index` of `table` declares it changes, in the font's
    /// order; empty when the font names none. Invalid scalars are dropped.
    pub(crate) fn ot_feature_characters(
        font: &pango::Font,
        table: OtTable,
        index: u32,
    ) -> Vec<char> {
        let Some(face) = hb_face(font) else {
            return Vec::new();
        };
        let mut chars = vec![0u32; MAX_FEATURE_ITEMS as usize];
        let mut count = MAX_FEATURE_ITEMS;
        // SAFETY: `face` lives as long as `font`; `chars` has `count` writable slots and
        // HarfBuzz writes at most `count` characters, storing how many it wrote.
        unsafe {
            hb_ot_layout_feature_get_characters(
                face,
                table.tag(),
                index,
                0,
                &mut count,
                chars.as_mut_ptr(),
            )
        };
        chars.truncate(count.min(MAX_FEATURE_ITEMS) as usize);
        chars.into_iter().filter_map(char::from_u32).collect()
    }

    /// An owned `hb_set_t`, destroyed on drop.
    struct HbSet(*mut c_void);

    impl HbSet {
        fn new() -> Self {
            // SAFETY: no input; the result is never NULL and is owned by the new value.
            Self(unsafe { hb_set_create() })
        }

        /// Members in ascending order.
        fn members(&self) -> Vec<u32> {
            const HB_SET_VALUE_INVALID: u32 = u32::MAX;
            let mut members = Vec::new();
            let mut next = HB_SET_VALUE_INVALID;
            // SAFETY: `self.0` is a live set owned by `self`; `next` is a valid u32 slot.
            while unsafe { hb_set_next(self.0, &mut next) } != 0 {
                members.push(next);
            }
            members
        }
    }

    impl Drop for HbSet {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from `hb_set_create` and is released exactly once.
            unsafe { hb_set_destroy(self.0) }
        }
    }

    /// Glyph ids feature `index` of `table` may substitute or position: the input glyphs of
    /// its lookups, ascending. Contextual lookups list their whole input sequence.
    pub(crate) fn ot_feature_input_glyphs(
        font: &pango::Font,
        table: OtTable,
        index: u32,
    ) -> Vec<u32> {
        let Some(face) = hb_face(font) else {
            return Vec::new();
        };
        let mut lookups = vec![0 as c_uint; MAX_FEATURE_ITEMS as usize];
        let mut count = MAX_FEATURE_ITEMS;
        // SAFETY: `face` lives as long as `font`; `lookups` has `count` writable slots and
        // HarfBuzz writes at most `count` indexes, storing how many it wrote.
        unsafe {
            hb_ot_layout_feature_get_lookups(
                face,
                table.tag(),
                index,
                0,
                &mut count,
                lookups.as_mut_ptr(),
            )
        };
        lookups.truncate(count.min(MAX_FEATURE_ITEMS) as usize);
        let input = HbSet::new();
        for lookup in lookups {
            // SAFETY: `face` lives as long as `font`; `input.0` is a live set; NULL is allowed
            // for the sets not read. An index past the table's lookups adds nothing.
            unsafe {
                hb_ot_layout_lookup_collect_glyphs(
                    face,
                    table.tag(),
                    lookup,
                    null_mut(),
                    input.0,
                    null_mut(),
                    null_mut(),
                )
            };
        }
        input.members()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use pango::prelude::*;

        /// Pango marks the one glyph of a one-letter run as a cluster start: the bit the
        /// layout assumption names must hold it, and the colour bit must not. Pango writes only
        /// those two bits of the word; the rest is whatever the heap held, so it is masked off.
        #[test]
        fn the_cluster_start_bit_is_where_the_layout_puts_it() {
            crate::font::fonts::font_common::init();
            let font_map = pangocairo::FontMap::new();
            let ctx = font_map.create_context();
            let desc = pango::FontDescription::from_string("Fira Mono 20");
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrFontDesc::new(&desc));
            let items = pango::itemize(&ctx, "a", 0, 1, &attrs, None);
            let mut glyphs = pango::GlyphString::new();
            pango::shape(
                "a",
                items.first().expect("one item").analysis(),
                &mut glyphs,
            );
            let info = glyphs.glyph_info().first().expect("one glyph");
            let written = VIS_ATTR_IS_CLUSTER_START | VIS_ATTR_IS_COLOR;
            assert_eq!(vis_attr_word(info) & written, VIS_ATTR_IS_CLUSTER_START);
            assert!(!glyph_is_color(info), "Fira Mono has no colour glyphs");
        }
    }
}

// == fontconfig private config ==

#[cfg(feature = "bundled-nerd-symbols")]
pub(crate) use fc_private::sealed_memfd;
pub(crate) use fc_private::FcConfig;

/// The renderer's private fontconfig configuration and the sealed memfd the bundled icon font
/// is read from. Fontconfig and PangoFT2 have no sys crate here, so both are linked by name, as
/// tililix-gtk's `ffi.rs` does.
mod fc_private {
    use std::ffi::{c_int, c_uchar, c_void, CString};
    use std::ptr::NonNull;

    /// fontconfig's `FcFontSet`.
    #[repr(C)]
    pub(super) struct FcFontSet {
        pub(super) nfont: c_int,
        pub(super) _sfont: c_int,
        pub(super) fonts: *mut *mut c_void,
    }

    /// `FcResultMatch`.
    pub(super) const FC_RESULT_MATCH: c_int = 0;

    #[link(name = "fontconfig")]
    extern "C" {
        /// The default configuration files (honours FONTCONFIG_FILE), fonts not built; a new
        /// reference, or NULL.
        fn FcInitLoadConfig() -> *mut c_void;
        /// Parses a configuration document held in memory; FcFalse on a parse error.
        fn FcConfigParseAndLoadFromMemory(
            config: *mut c_void,
            buffer: *const c_uchar,
            complain: c_int,
        ) -> c_int;
        /// Loads the font list of the configured directories (cached, caches written if stale).
        fn FcConfigBuildFonts(config: *mut c_void) -> c_int;
        /// Scans one file into the application font set; FcFalse when nothing was added.
        fn FcConfigAppFontAddFile(config: *mut c_void, file: *const c_uchar) -> c_int;
        /// Drops one reference.
        pub(super) fn FcConfigDestroy(config: *mut c_void);
        /// A new empty pattern, or NULL.
        pub(super) fn FcPatternCreate() -> *mut c_void;
        /// Appends a copy of `s` to `object`'s values.
        pub(super) fn FcPatternAddString(
            p: *mut c_void,
            object: *const std::ffi::c_char,
            s: *const c_uchar,
        ) -> c_int;
        /// The `n`-th string value of `object`, owned by the pattern.
        pub(super) fn FcPatternGetString(
            p: *const c_void,
            object: *const std::ffi::c_char,
            n: c_int,
            s: *mut *mut c_uchar,
        ) -> c_int;
        pub(super) fn FcPatternDestroy(p: *mut c_void);
        /// A new empty object set, or NULL.
        pub(super) fn FcObjectSetCreate() -> *mut c_void;
        pub(super) fn FcObjectSetAdd(os: *mut c_void, object: *const std::ffi::c_char) -> c_int;
        pub(super) fn FcObjectSetDestroy(os: *mut c_void);
        /// Fonts of `config` (NULL: the current one) matching `p`, with `os`'s objects; a new set.
        pub(super) fn FcFontList(
            config: *mut c_void,
            p: *mut c_void,
            os: *mut c_void,
        ) -> *mut FcFontSet;
        pub(super) fn FcFontSetDestroy(s: *mut FcFontSet);
    }

    #[link(name = "pangoft2-1.0")]
    extern "C" {
        /// Makes `fcconfig` the map's configuration; the map takes its own reference.
        fn pango_fc_font_map_set_config(fcfontmap: *mut c_void, fcconfig: *mut c_void);
    }

    /// One owned reference to an FcConfig. Dropping it releases that reference only; a font
    /// map it was attached to keeps its own.
    pub(crate) struct FcConfig(NonNull<c_void>);

    impl FcConfig {
        /// Fontconfig's default configuration, loaded afresh (honours FONTCONFIG_FILE), its fonts
        /// not yet built; None when fontconfig cannot allocate it.
        pub(crate) fn load() -> Option<Self> {
            // SAFETY: no preconditions; the result is a new reference or NULL.
            NonNull::new(unsafe { FcInitLoadConfig() }).map(Self)
        }

        /// Parses `xml` as one more configuration file; false when fontconfig rejects it (it says
        /// why on stderr). `<selectfont>` rules must come before `build_fonts` to filter the list.
        pub(crate) fn parse(&self, xml: &str) -> bool {
            let Ok(xml) = CString::new(xml) else {
                return false;
            };
            // SAFETY: the config is live; `xml` is NUL-terminated and outlives the call.
            unsafe { FcConfigParseAndLoadFromMemory(self.0.as_ptr(), xml.as_ptr().cast(), 1) != 0 }
        }

        /// Loads the configured directories' fonts through fontconfig's on-disk caches, filtered
        /// by the `<selectfont>` rules parsed so far.
        pub(crate) fn build_fonts(&self) -> bool {
            // SAFETY: the config is live and used by this thread only for the call.
            unsafe { FcConfigBuildFonts(self.0.as_ptr()) != 0 }
        }

        /// Scans `path` now as an application font: scan rules and `<selectfont>` apply, and no
        /// cache is written.
        pub(crate) fn add_font_file(&self, path: &str) -> bool {
            let Ok(path) = CString::new(path) else {
                return false;
            };
            // SAFETY: the config is live; `path` is NUL-terminated and outlives the call.
            unsafe { FcConfigAppFontAddFile(self.0.as_ptr(), path.as_ptr().cast()) != 0 }
        }

        /// Makes this configuration `map`'s own; several maps can share one. False, and nothing
        /// changed, when `map` is not a PangoFcFontMap.
        pub(crate) fn attach(&self, map: &pango::FontMap) -> bool {
            use glib::prelude::ObjectExt;
            use glib::translate::ToGlibPtr;
            let Some(fc_map) = glib::Type::from_name("PangoFcFontMap") else {
                return false;
            };
            if !map.type_().is_a(fc_map) {
                return false;
            }
            let raw = ToGlibPtr::<*mut pango::ffi::PangoFontMap>::to_glib_none(map).0;
            // SAFETY: `raw` is a live PangoFcFontMap (type checked above) borrowed for the call,
            // and `self.0` a live config we hold a reference to. Pango takes its own reference,
            // so dropping ours later leaves the map's.
            unsafe { pango_fc_font_map_set_config(raw.cast(), self.0.as_ptr()) };
            true
        }
    }

    impl Drop for FcConfig {
        fn drop(&mut self) {
            // SAFETY: `self.0` holds one reference, released exactly once here.
            unsafe { FcConfigDestroy(self.0.as_ptr()) }
        }
    }

    /// A memfd named `name` holding `bytes`, then sealed against writes, shrinking, growing and
    /// further seals; close-on-exec, so no child inherits it.
    #[cfg(feature = "bundled-nerd-symbols")]
    pub(crate) fn sealed_memfd(
        name: &std::ffi::CStr,
        bytes: &[u8],
    ) -> std::io::Result<std::os::fd::OwnedFd> {
        use std::io::Write;
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: `name` is NUL-terminated and outlives the call; the flags are plain bits.
        let raw = unsafe {
            libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh descriptor that nothing else owns or closes.
        let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw) });
        file.write_all(bytes)?;
        let seals =
            libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        // SAFETY: `file` owns an open descriptor for the call; F_ADD_SEALS reads one int argument.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(OwnedFd::from(file))
    }
}

// == epoxy / gl ==

/// Every GL call of the crate: libepoxy opened at run time, a `GL_VERSION` read that runs before
/// glow is built, and one safe wrapper per GL operation. Every wrapper needs the context the
/// table was loaded on to be current on the calling thread; sizes and slice lengths handed to
/// the driver are checked here, so no wrapper lets GL read or write outside a Rust buffer.
pub(crate) mod epoxy_gl {
    use std::collections::HashSet;
    use std::ffi::{c_char, c_void, CStr};
    use std::marker::PhantomData;

    use glow::HasContext;

    use crate::gl::buffers::sealed::{Attrib, AttribKind};
    use crate::gl::buffers::Instance;
    use crate::types::GlError;

    /// The soname libepoxy 1.x installs.
    pub(crate) const EPOXY_SONAME: &str = "libepoxy.so.0";

    /// Entry points the crate calls, checked before glow is built so a broken driver is an
    /// error rather than a glow panic. Timer queries are optional (`GlCaps::timer_query`).
    pub(crate) const REQUIRED_SYMBOLS: &[&str] = &[
        "glGetString",
        "glGetStringi",
        "glGetIntegerv",
        "glGetError",
        "glEnable",
        "glDisable",
        "glBlendFunc",
        "glViewport",
        "glScissor",
        "glClearColor",
        "glClear",
        "glPixelStorei",
        "glGenTextures",
        "glDeleteTextures",
        "glBindTexture",
        "glActiveTexture",
        "glTexParameteri",
        "glTexImage2D",
        "glTexSubImage2D",
        "glGenFramebuffers",
        "glDeleteFramebuffers",
        "glBindFramebuffer",
        "glFramebufferTexture2D",
        "glCheckFramebufferStatus",
        "glDrawBuffers",
        "glGenBuffers",
        "glDeleteBuffers",
        "glBindBuffer",
        "glBufferData",
        "glGenVertexArrays",
        "glBindVertexArray",
        "glEnableVertexAttribArray",
        "glDisableVertexAttribArray",
        "glVertexAttribPointer",
        "glVertexAttribIPointer",
        "glVertexAttribDivisor",
        "glCreateShader",
        "glShaderSource",
        "glCompileShader",
        "glGetShaderiv",
        "glGetShaderInfoLog",
        "glDeleteShader",
        "glCreateProgram",
        "glAttachShader",
        "glDetachShader",
        "glLinkProgram",
        "glGetProgramiv",
        "glGetProgramInfoLog",
        "glDeleteProgram",
        "glUseProgram",
        "glGetUniformLocation",
        "glGetUniformBlockIndex",
        "glUniformBlockBinding",
        "glBindBufferBase",
        "glBufferSubData",
        "glUniform1i",
        "glUniform2f",
        "glUniform4f",
        "glDrawArrays",
        "glDrawArraysInstanced",
        "glFenceSync",
        "glDeleteSync",
        "glFlush",
        "glFinish",
        "glReadPixels",
        "glCopyBufferSubData",
    ];

    /// Highest attribute count of an instance type; inputs 0..this are reset before each draw.
    const MAX_INSTANCE_ATTRIBS: u32 = 6;

    /// `GL_GPU_DISJOINT_EXT` (EXT_disjoint_timer_query); glow does not define it.
    const GPU_DISJOINT_EXT: u32 = 0x8FBB;

    /// `glGetString`.
    type GetStringFn = unsafe extern "system" fn(u32) -> *const u8;
    /// `glGetGraphicsResetStatus` and its ARB / EXT / KHR variants.
    type ResetStatusFn = unsafe extern "system" fn() -> u32;

    /// libepoxy, kept open for as long as glow holds its dispatch pointers.
    pub(crate) struct Epoxy {
        lib: libloading::Library,
    }

    impl Epoxy {
        /// Opens [`EPOXY_SONAME`]; a missing library is `GlError::Load`.
        pub(crate) fn open() -> Result<Self, GlError> {
            // SAFETY: libepoxy's initialisers only set up its own dispatch tables.
            let lib = unsafe { libloading::Library::new(EPOXY_SONAME) }
                .map_err(|e| GlError::Load(format!("{EPOXY_SONAME}: {e}")))?;
            Ok(Self { lib })
        }

        /// The dispatch pointer libepoxy exports as `epoxy_<name>`; null for a name it does not know.
        pub(crate) fn proc_address(&self, name: &str) -> *const c_void {
            let symbol = format!("epoxy_{name}");
            // SAFETY: `epoxy_<name>` is an exported variable of function-pointer type; reading it
            // yields libepoxy's resolver stub or the resolved entry point, valid while `lib` is open.
            unsafe {
                match self.lib.get::<*const *const c_void>(symbol.as_bytes()) {
                    Ok(entry) => **entry,
                    Err(_) => std::ptr::null(),
                }
            }
        }
    }

    /// The first of `names` that `lookup` cannot resolve, as `MissingSymbol`.
    pub(crate) fn check_symbols(
        lookup: &mut dyn FnMut(&str) -> *const c_void,
        names: &[&str],
    ) -> Result<(), GlError> {
        for name in names {
            if lookup(name).is_null() {
                return Err(GlError::MissingSymbol((*name).to_owned()));
            }
        }
        Ok(())
    }

    /// `glGetString(GL_VERSION)` through `lookup`, read before glow exists so an old driver or a
    /// missing context is an error instead of a glow panic. None when the context gives nothing.
    pub(crate) fn version_string(lookup: &mut dyn FnMut(&str) -> *const c_void) -> Option<String> {
        let entry = lookup("glGetString");
        if entry.is_null() {
            return None;
        }
        // SAFETY: `lookup` returns the named GL entry point (the `Gl::load_with` contract), and
        // glGetString's prototype is `GetStringFn`.
        let get_string = unsafe { std::mem::transmute::<*const c_void, GetStringFn>(entry) };
        // SAFETY: GL_VERSION is a valid name; the result is null or a NUL-terminated string.
        let text = unsafe { get_string(glow::VERSION) };
        if text.is_null() {
            return None;
        }
        // SAFETY: non-null and NUL-terminated (above), owned by the driver for the context's life.
        let text = unsafe { CStr::from_ptr(text.cast::<c_char>()) };
        text.to_str().ok().map(str::to_owned)
    }

    /// glow's function table plus the library and extension entry point it depends on.
    /// `!Send`: the table belongs to the context current on the owner thread.
    pub(crate) struct RawGl {
        ctx: glow::Context,
        reset: Option<ResetStatusFn>,
        /// glMaxShaderCompilerThreadsKHR or its ARB alias resolved.
        parallel_compile: bool,
        library: Option<Epoxy>,
        _not_send: PhantomData<*const ()>,
    }

    /// A texture's storage: internal format, upload format and type, bytes per texel.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct TexelFormat {
        pub(crate) internal: u32,
        pub(crate) format: u32,
        pub(crate) ty: u32,
        pub(crate) bytes: usize,
    }

    impl TexelFormat {
        /// Pictures (premultiplied linear) and rgba8 shader images: stored as sRGB, encoded on
        /// write, decoded on sample.
        pub(crate) const SRGB8_ALPHA8: Self =
            Self::new(glow::SRGB8_ALPHA8, glow::RGBA, glow::UNSIGNED_BYTE, 4);
        /// The opacity limit and r8 shader images.
        pub(crate) const R8: Self = Self::new(glow::R8, glow::RED, glow::UNSIGNED_BYTE, 1);
        /// 16-bit buffers.
        pub(crate) const RGBA16F: Self = Self::new(glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT, 8);
        /// 32-bit buffers.
        pub(crate) const RGBA32F: Self = Self::new(glow::RGBA32F, glow::RGBA, glow::FLOAT, 16);
        /// Letter-shift sums (x, y device px).
        pub(crate) const RG32F: Self = Self::new(glow::RG32F, glow::RG, glow::FLOAT, 8);
        /// The cell grid and its blank stand-in.
        pub(crate) const RGBA32UI: Self =
            Self::new(glow::RGBA32UI, glow::RGBA_INTEGER, glow::UNSIGNED_INT, 16);

        const fn new(internal: u32, format: u32, ty: u32, bytes: usize) -> Self {
            Self {
                internal,
                format,
                ty,
                bytes,
            }
        }
    }

    impl RawGl {
        /// Builds glow's table; call only after `check_symbols` passed and `version_string`
        /// returned a version the caller accepted.
        pub(crate) fn new(lookup: &mut dyn FnMut(&str) -> *const c_void) -> Self {
            // SAFETY: the caller checked the symbols and read GL_VERSION, so a context is current
            // and glow's constructor (glGetString, glGetIntegerv, glGetStringi) has its entry points.
            let ctx = unsafe { glow::Context::from_loader_function(|name| lookup(name)) };
            Self {
                ctx,
                reset: None,
                parallel_compile: false,
                library: None,
                _not_send: PhantomData,
            }
        }

        /// Keeps libepoxy open for the table's lifetime.
        pub(crate) fn keep_library(&mut self, library: Epoxy) {
            self.library = Some(library);
        }

        /// Resolves `name`, a `glGetGraphicsResetStatus` variant the context supports.
        pub(crate) fn load_reset_status(
            &mut self,
            lookup: &mut dyn FnMut(&str) -> *const c_void,
            name: &str,
        ) {
            let entry = lookup(name);
            if entry.is_null() {
                return;
            }
            // SAFETY: `name` is a glGetGraphicsResetStatus variant, whose prototype is `ResetStatusFn`.
            self.reset =
                Some(unsafe { std::mem::transmute::<*const c_void, ResetStatusFn>(entry) });
        }

        /// Whether `reset_status` can ask the driver.
        pub(crate) fn has_reset_status(&self) -> bool {
            self.reset.is_some()
        }

        /// Records whether `glMaxShaderCompilerThreadsKHR` or its ARB alias resolves.
        pub(crate) fn load_parallel_compile(
            &mut self,
            lookup: &mut dyn FnMut(&str) -> *const c_void,
        ) {
            self.parallel_compile = [
                "glMaxShaderCompilerThreadsKHR",
                "glMaxShaderCompilerThreadsARB",
            ]
            .iter()
            .any(|name| !lookup(name).is_null());
        }

        /// Whether `max_shader_compiler_threads` reaches the driver.
        pub(crate) fn has_parallel_compile(&self) -> bool {
            self.parallel_compile
        }

        /// `glGetGraphicsResetStatus`; None when the context has no robustness entry point.
        pub(crate) fn reset_status(&self) -> Option<u32> {
            // SAFETY: resolved by `load_reset_status` for this context; takes no argument.
            self.reset.map(|status| unsafe { status() })
        }

        /// Extension names the context reports.
        pub(crate) fn extensions(&self) -> &HashSet<String> {
            self.ctx.supported_extensions()
        }

        /// `glGetString` for GL_VENDOR / GL_RENDERER.
        pub(crate) fn string(&self, name: u32) -> String {
            // SAFETY: context current; callers pass GL_VENDOR or GL_RENDERER, which never return null.
            unsafe { self.ctx.get_parameter_string(name) }
        }

        /// `glGetIntegerv` of a single-valued parameter.
        pub(crate) fn integer(&self, name: u32) -> i32 {
            // SAFETY: context current; callers pass single-valued parameters only, so GL writes one int.
            unsafe { self.ctx.get_parameter_i32(name) }
        }

        /// `glGetError`: one pending flag, `NO_ERROR` when clean.
        pub(crate) fn error(&self) -> u32 {
            // SAFETY: context current.
            unsafe { self.ctx.get_error() }
        }

        /// Deletes a `GLsync` made by `fence`; 0 is ignored, a non-fence value is a GL error.
        pub(crate) fn delete_fence(&self, raw: usize) {
            if raw == 0 {
                return;
            }
            // SAFETY: context current; GL validates the sync name and deletes it at most once.
            unsafe { self.ctx.delete_sync(glow::NativeFence(raw as _)) }
        }

        /// Allocates a clamped 2D texture with `filter` for minification and magnification,
        /// filled from `pixels` (tight rows, first row first) or left undefined when None.
        /// `format` is `RED` or `RGBA`, unsigned bytes.
        pub(crate) fn texture_new(
            &self,
            internal: u32,
            format: u32,
            size: (u32, u32),
            filter: u32,
            pixels: Option<&[u8]>,
        ) -> Result<glow::NativeTexture, GlError> {
            let bytes = bytes_per_pixel(format)?;
            self.texture_new_typed(
                TexelFormat {
                    internal,
                    format,
                    ty: glow::UNSIGNED_BYTE,
                    bytes,
                },
                size,
                filter,
                pixels,
            )
        }

        /// Allocates a clamped 2D texture of `texel` with `filter` for minification and
        /// magnification, filled from `pixels` (tight rows of `texel.bytes`-byte texels, first
        /// row first) or left undefined when None. Integer formats need `NEAREST`.
        pub(crate) fn texture_new_typed(
            &self,
            texel: TexelFormat,
            size: (u32, u32),
            filter: u32,
            pixels: Option<&[u8]>,
        ) -> Result<glow::NativeTexture, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            if let Some(pixels) = pixels {
                let needed = size.0 as usize * size.1 as usize * texel.bytes;
                if pixels.len() < needed {
                    return Err(GlError::Other(format!(
                        "{} bytes for a {}x{} texture, {needed} needed",
                        pixels.len(),
                        size.0,
                        size.1
                    )));
                }
            }
            // SAFETY: context current; `pixels`, when present, covers width × height texels of
            // `texel` (checked above) and unpacking is reset to tight rows before the upload.
            unsafe {
                let texture = self.ctx.create_texture().map_err(GlError::Other)?;
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (parameter, value) in [
                    (glow::TEXTURE_MIN_FILTER, filter),
                    (glow::TEXTURE_MAG_FILTER, filter),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    self.ctx
                        .tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
                }
                self.unpack_rows(0, 0, 0);
                self.ctx.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    texel.internal as i32,
                    width,
                    height,
                    0,
                    texel.format,
                    texel.ty,
                    glow::PixelUnpackData::Slice(pixels),
                );
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
                Ok(texture)
            }
        }

        /// A shader image: `REPEAT` on both axes, `LINEAR_MIPMAP_LINEAR` / `LINEAR` with its
        /// mipmaps generated, filled from `pixels` (exactly width × height texels of `texel`,
        /// tight rows, first row at t = 0). Uploaded with alignment 1, so odd-width one-byte
        /// rows need no padding.
        pub(crate) fn texture_new_tiling(
            &self,
            texel: TexelFormat,
            size: (u32, u32),
            pixels: &[u8],
        ) -> Result<glow::NativeTexture, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            let needed = size.0 as usize * size.1 as usize * texel.bytes;
            if pixels.len() != needed {
                return Err(GlError::Other(format!(
                    "{} bytes for a {}x{} image, {needed} needed",
                    pixels.len(),
                    size.0,
                    size.1
                )));
            }
            // SAFETY: context current; `pixels` holds exactly width × height texels of `texel`
            // (checked above) and unpacking is reset to tight rows, alignment 1, before the
            // upload.
            unsafe {
                let texture = self.ctx.create_texture().map_err(GlError::Other)?;
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (parameter, value) in [
                    (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
                    (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                    (glow::TEXTURE_WRAP_S, glow::REPEAT),
                    (glow::TEXTURE_WRAP_T, glow::REPEAT),
                ] {
                    self.ctx
                        .tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
                }
                self.unpack_rows(0, 0, 0);
                self.ctx.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    texel.internal as i32,
                    width,
                    height,
                    0,
                    texel.format,
                    texel.ty,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
                self.ctx.generate_mipmap(glow::TEXTURE_2D);
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
                Ok(texture)
            }
        }

        /// Unpack state for the next upload: alignment 1, row length (0 = tight) and skips.
        fn unpack_rows(&self, row_length: i32, skip_pixels: i32, skip_rows: i32) {
            // SAFETY: context current; these pixel-store parameters accept any non-negative value.
            unsafe {
                self.ctx.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                self.ctx
                    .pixel_store_i32(glow::UNPACK_ROW_LENGTH, row_length);
                self.ctx
                    .pixel_store_i32(glow::UNPACK_SKIP_PIXELS, skip_pixels);
                self.ctx.pixel_store_i32(glow::UNPACK_SKIP_ROWS, skip_rows);
            }
        }

        /// Frees a texture made by `texture_new`.
        pub(crate) fn texture_delete(&self, texture: glow::NativeTexture) {
            // SAFETY: context current; deleting a stale name is a GL no-op.
            unsafe { self.ctx.delete_texture(texture) }
        }

        /// The vertex array the painter binds for every draw (core profiles need one).
        pub(crate) fn vertex_array_new(&self) -> Result<glow::NativeVertexArray, GlError> {
            // SAFETY: context current.
            let created = unsafe { self.ctx.create_vertex_array() };
            created.map_err(GlError::Other)
        }

        /// Binds `vertex_array`, or none.
        pub(crate) fn bind_vertex_array(&self, vertex_array: Option<glow::NativeVertexArray>) {
            // SAFETY: context current; the array belongs to this context.
            unsafe { self.ctx.bind_vertex_array(vertex_array) }
        }

        /// Compiles and links a program; a compile or link failure is `Shader` with the info log,
        /// prefixed by the stage ("vertex:", "fragment:", "link:").
        pub(crate) fn program_new(
            &self,
            vertex: &str,
            fragment: &str,
        ) -> Result<glow::NativeProgram, GlError> {
            let vs = self.shader(glow::VERTEX_SHADER, vertex)?;
            let fs = match self.shader(glow::FRAGMENT_SHADER, fragment) {
                Ok(fs) => fs,
                Err(err) => {
                    self.shader_delete(vs);
                    return Err(err);
                }
            };
            // SAFETY: context current; both shaders are live and deleted below on every path.
            let linked = unsafe {
                match self.ctx.create_program() {
                    Ok(program) => {
                        self.ctx.attach_shader(program, vs);
                        self.ctx.attach_shader(program, fs);
                        self.ctx.link_program(program);
                        self.ctx.detach_shader(program, vs);
                        self.ctx.detach_shader(program, fs);
                        if self.ctx.get_program_link_status(program) {
                            Ok(program)
                        } else {
                            let log = self.ctx.get_program_info_log(program);
                            self.ctx.delete_program(program);
                            Err(GlError::Shader(format!("link: {log}")))
                        }
                    }
                    Err(err) => Err(GlError::Other(err)),
                }
            };
            self.shader_delete(vs);
            self.shader_delete(fs);
            linked
        }

        /// One compiled stage; on failure the shader is deleted and its log is the error text.
        fn shader(&self, kind: u32, source: &str) -> Result<glow::NativeShader, GlError> {
            // SAFETY: context current; `kind` is VERTEX_SHADER or FRAGMENT_SHADER.
            unsafe {
                let shader = self.ctx.create_shader(kind).map_err(GlError::Other)?;
                self.ctx.shader_source(shader, source);
                self.ctx.compile_shader(shader);
                if self.ctx.get_shader_compile_status(shader) {
                    return Ok(shader);
                }
                let log = self.ctx.get_shader_info_log(shader);
                self.ctx.delete_shader(shader);
                let stage = if kind == glow::VERTEX_SHADER {
                    "vertex"
                } else {
                    "fragment"
                };
                Err(GlError::Shader(format!("{stage}: {log}")))
            }
        }

        /// Frees a shader object (programs keep their own copy once linked).
        pub(crate) fn shader_delete(&self, shader: glow::NativeShader) {
            // SAFETY: context current; the shader is detached from every program.
            unsafe { self.ctx.delete_shader(shader) }
        }

        /// Starts compiling one stage and returns at once; the result is read later with
        /// `shader_done` / `shader_compiled`.
        pub(crate) fn shader_start(
            &self,
            kind: u32,
            source: &str,
        ) -> Result<glow::NativeShader, GlError> {
            // SAFETY: context current; `kind` is VERTEX_SHADER or FRAGMENT_SHADER; GL copies
            // `source` before returning.
            unsafe {
                let shader = self.ctx.create_shader(kind).map_err(GlError::Other)?;
                self.ctx.shader_source(shader, source);
                self.ctx.compile_shader(shader);
                Ok(shader)
            }
        }

        /// `GL_COMPLETION_STATUS` of a shader; never waits. Only on a context with parallel
        /// shader compile.
        pub(crate) fn shader_done(&self, shader: glow::NativeShader) -> bool {
            // SAFETY: context current; callers ask only when the context lists the extension.
            unsafe { self.ctx.get_shader_completion_status(shader) }
        }

        /// `GL_COMPILE_STATUS`; waits for the compile.
        pub(crate) fn shader_compiled(&self, shader: glow::NativeShader) -> bool {
            // SAFETY: context current; the shader is live.
            unsafe { self.ctx.get_shader_compile_status(shader) }
        }

        /// The shader's info log.
        pub(crate) fn shader_log(&self, shader: glow::NativeShader) -> String {
            // SAFETY: context current; glow sizes the buffer from GL_INFO_LOG_LENGTH.
            unsafe { self.ctx.get_shader_info_log(shader) }
        }

        /// A new program with `vs` and `fs` attached, link started; returns at once.
        pub(crate) fn program_start(
            &self,
            vs: glow::NativeShader,
            fs: glow::NativeShader,
        ) -> Result<glow::NativeProgram, GlError> {
            // SAFETY: context current; both shaders are live objects of this context.
            unsafe {
                let program = self.ctx.create_program().map_err(GlError::Other)?;
                self.ctx.attach_shader(program, vs);
                self.ctx.attach_shader(program, fs);
                self.ctx.link_program(program);
                Ok(program)
            }
        }

        /// `GL_COMPLETION_STATUS` of a program; never waits. Only with parallel shader compile.
        pub(crate) fn program_done(&self, program: glow::NativeProgram) -> bool {
            // SAFETY: as `shader_done`.
            unsafe { self.ctx.get_program_completion_status(program) }
        }

        /// `GL_LINK_STATUS`; waits for the link.
        pub(crate) fn program_linked(&self, program: glow::NativeProgram) -> bool {
            // SAFETY: context current; the program is live.
            unsafe { self.ctx.get_program_link_status(program) }
        }

        /// The program's info log.
        pub(crate) fn program_log(&self, program: glow::NativeProgram) -> String {
            // SAFETY: context current; glow sizes the buffer from GL_INFO_LOG_LENGTH.
            unsafe { self.ctx.get_program_info_log(program) }
        }

        /// Detaches `shader` from `program`.
        pub(crate) fn program_detach(
            &self,
            program: glow::NativeProgram,
            shader: glow::NativeShader,
        ) {
            // SAFETY: context current; detaching a shader that is not attached is a GL error only.
            unsafe { self.ctx.detach_shader(program, shader) }
        }

        /// Frees a program.
        pub(crate) fn program_delete(&self, program: glow::NativeProgram) {
            // SAFETY: context current; deleting a stale name is a GL error only.
            unsafe { self.ctx.delete_program(program) }
        }

        /// Binds uniform block `name` of `program` to `binding`; false when the program has
        /// no such active block.
        pub(crate) fn uniform_block_bind(
            &self,
            program: glow::NativeProgram,
            name: &str,
            binding: u32,
        ) -> bool {
            // SAFETY: context current; `name` is one of the crate's identifiers (no NUL).
            unsafe {
                match self.ctx.get_uniform_block_index(program, name) {
                    Some(index) => {
                        self.ctx.uniform_block_binding(program, index, binding);
                        true
                    }
                    None => false,
                }
            }
        }

        /// A uniform buffer of `size` bytes; contents undefined until written.
        pub(crate) fn uniform_buffer_new(
            &self,
            size: usize,
        ) -> Result<glow::NativeBuffer, GlError> {
            let size = i32::try_from(size)
                .map_err(|_| GlError::Other(format!("{size} bytes exceed GLsizeiptr")))?;
            // SAFETY: context current; GL allocates `size` bytes and reads no client memory.
            unsafe {
                let buffer = self.ctx.create_buffer().map_err(GlError::Other)?;
                self.ctx.bind_buffer(glow::UNIFORM_BUFFER, Some(buffer));
                self.ctx
                    .buffer_data_size(glow::UNIFORM_BUFFER, size, glow::DYNAMIC_DRAW);
                self.ctx.bind_buffer(glow::UNIFORM_BUFFER, None);
                Ok(buffer)
            }
        }

        /// Writes `bytes` at offset 0 of `buffer`. GL checks the range against the buffer's
        /// size (a longer slice is `GL_INVALID_VALUE`), so nothing is written outside it.
        pub(crate) fn uniform_buffer_write(&self, buffer: glow::NativeBuffer, bytes: &[u8]) {
            // SAFETY: context current; GL copies `bytes`, a valid slice, before returning.
            unsafe {
                self.ctx.bind_buffer(glow::UNIFORM_BUFFER, Some(buffer));
                self.ctx
                    .buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, bytes);
                self.ctx.bind_buffer(glow::UNIFORM_BUFFER, None);
            }
        }

        /// A pixel-pack buffer of `size` bytes, contents undefined: where
        /// `read_pixels_to_buffer` lands on the GPU.
        pub(crate) fn pack_buffer_new(&self, size: u32) -> Result<glow::NativeBuffer, GlError> {
            let size = gl_int(size)?;
            // SAFETY: context current; GL allocates `size` bytes and reads no client memory.
            unsafe {
                let buffer = self.ctx.create_buffer().map_err(GlError::Other)?;
                self.ctx.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(buffer));
                self.ctx
                    .buffer_data_size(glow::PIXEL_PACK_BUFFER, size, glow::STREAM_COPY);
                self.ctx.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                Ok(buffer)
            }
        }

        /// Reads the `size` RGBA float texels at the origin of the bound read framebuffer into
        /// `buffer` at offset 0, on the GPU: nothing reaches client memory, nothing waits.
        /// `buffer` holds at least size.0 × size.1 × 16 bytes (GL refuses a shorter one).
        pub(crate) fn read_pixels_to_buffer(
            &self,
            buffer: glow::NativeBuffer,
            size: (u32, u32),
        ) -> Result<(), GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            // SAFETY: context current; with a pack buffer bound the pointer argument is offset
            // 0 into that buffer, which GL bounds-checks; the binding is cleared afterwards so
            // later client-memory reads are not redirected.
            unsafe {
                self.ctx.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(buffer));
                self.ctx.read_pixels(
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::FLOAT,
                    glow::PixelPackData::BufferOffset(0),
                );
                self.ctx.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
            Ok(())
        }

        /// Copies `len` bytes of `src` at `src_offset` to `dst` at `dst_offset` on the GPU.
        /// GL checks both ranges against the buffers' sizes and refuses overlapping ranges
        /// within one buffer (`GL_INVALID_VALUE`), so nothing outside them is touched.
        pub(crate) fn copy_buffer_sub_data(
            &self,
            src: glow::NativeBuffer,
            src_offset: u32,
            dst: glow::NativeBuffer,
            dst_offset: u32,
            len: u32,
        ) -> Result<(), GlError> {
            let (from, to, len) = (gl_int(src_offset)?, gl_int(dst_offset)?, gl_int(len)?);
            // SAFETY: context current; both buffers belong to this context and GL validates
            // the ranges before copying.
            unsafe {
                self.ctx.bind_buffer(glow::COPY_READ_BUFFER, Some(src));
                self.ctx.bind_buffer(glow::COPY_WRITE_BUFFER, Some(dst));
                self.ctx.copy_buffer_sub_data(
                    glow::COPY_READ_BUFFER,
                    glow::COPY_WRITE_BUFFER,
                    from,
                    to,
                    len,
                );
                self.ctx.bind_buffer(glow::COPY_READ_BUFFER, None);
                self.ctx.bind_buffer(glow::COPY_WRITE_BUFFER, None);
            }
            Ok(())
        }

        /// Binds `buffer` (or none) to uniform-block binding point `binding`.
        pub(crate) fn bind_uniform_buffer(&self, binding: u32, buffer: Option<glow::NativeBuffer>) {
            // SAFETY: context current; GL 3.3 / GLES 3.0 have at least 24 / 36 binding points.
            unsafe {
                self.ctx
                    .bind_buffer_base(glow::UNIFORM_BUFFER, binding, buffer)
            }
        }

        /// Minification and magnification filter (`NEAREST` or `LINEAR`) of `texture`.
        pub(crate) fn texture_filter(&self, texture: glow::NativeTexture, filter: u32) {
            // SAFETY: context current; `texture` is a live 2D texture.
            unsafe {
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                for parameter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    self.ctx
                        .tex_parameter_i32(glow::TEXTURE_2D, parameter, filter as i32);
                }
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
            }
        }

        /// Lets the driver use as many compiler threads as it likes; nothing without the entry
        /// point.
        pub(crate) fn max_shader_compiler_threads(&self, count: u32) {
            if self.parallel_compile {
                // SAFETY: context current; the KHR or ARB entry point resolved (glow calls the
                // one that loaded).
                unsafe { self.ctx.max_shader_compiler_threads(count) }
            }
        }

        /// (offset, array stride) of each named member of `program`'s active uniform blocks;
        /// None for a name the program does not have.
        #[cfg(feature = "test-egl")]
        pub(crate) fn uniform_layout(
            &self,
            program: glow::NativeProgram,
            names: &[&str],
        ) -> Vec<Option<(i32, i32)>> {
            // SAFETY: context current; names are test identifiers (no NUL); each query reads
            // one index and glow sizes the result from it.
            unsafe {
                let indices = self.ctx.get_uniform_indices(program, names);
                indices
                    .iter()
                    .map(|index| {
                        index.map(|i| {
                            let first = |pname| {
                                self.ctx
                                    .get_active_uniforms_parameter(program, &[i], pname)
                                    .first()
                                    .copied()
                                    .unwrap_or(-1)
                            };
                            (
                                first(glow::UNIFORM_OFFSET),
                                first(glow::UNIFORM_ARRAY_STRIDE),
                            )
                        })
                    })
                    .collect()
            }
        }

        /// `GL_UNIFORM_BLOCK_DATA_SIZE` of block `name`; None when it is not active.
        #[cfg(feature = "test-egl")]
        pub(crate) fn uniform_block_size(
            &self,
            program: glow::NativeProgram,
            name: &str,
        ) -> Option<i32> {
            // SAFETY: context current; `name` has no NUL.
            unsafe {
                self.ctx
                    .get_uniform_block_index(program, name)
                    .map(|index| {
                        self.ctx.get_active_uniform_block_parameter_i32(
                            program,
                            index,
                            glow::UNIFORM_BLOCK_DATA_SIZE,
                        )
                    })
            }
        }

        /// Makes `program` current, or none.
        pub(crate) fn use_program(&self, program: Option<glow::NativeProgram>) {
            // SAFETY: context current; programs are linked before use.
            unsafe { self.ctx.use_program(program) }
        }

        /// Location of uniform `name` in `program`; None when absent or optimised out.
        pub(crate) fn uniform_location(
            &self,
            program: glow::NativeProgram,
            name: &str,
        ) -> Option<glow::NativeUniformLocation> {
            // SAFETY: context current; `name` is a plain identifier.
            unsafe { self.ctx.get_uniform_location(program, name) }
        }

        /// Sets an int / sampler uniform of the current program; None is a no-op.
        pub(crate) fn uniform_i32(
            &self,
            location: Option<&glow::NativeUniformLocation>,
            value: i32,
        ) {
            // SAFETY: context current; a type mismatch is a GL error, never memory access.
            unsafe { self.ctx.uniform_1_i32(location, value) }
        }

        /// Sets a float uniform of the current program; None is a no-op.
        pub(crate) fn uniform_f32(
            &self,
            location: Option<&glow::NativeUniformLocation>,
            value: f32,
        ) {
            // SAFETY: as `uniform_i32`.
            unsafe { self.ctx.uniform_1_f32(location, value) }
        }

        /// Sets a vec2 uniform of the current program; None is a no-op.
        pub(crate) fn uniform_vec2(
            &self,
            location: Option<&glow::NativeUniformLocation>,
            value: [f32; 2],
        ) {
            // SAFETY: as `uniform_i32`.
            unsafe { self.ctx.uniform_2_f32(location, value[0], value[1]) }
        }

        /// Sets a vec4 uniform of the current program; None is a no-op.
        pub(crate) fn uniform_vec4(
            &self,
            location: Option<&glow::NativeUniformLocation>,
            value: [f32; 4],
        ) {
            // SAFETY: as `uniform_i32`.
            unsafe {
                self.ctx
                    .uniform_4_f32(location, value[0], value[1], value[2], value[3])
            }
        }

        /// A new, empty array buffer.
        pub(crate) fn buffer_new(&self) -> Result<glow::NativeBuffer, GlError> {
            // SAFETY: context current.
            let created = unsafe { self.ctx.create_buffer() };
            created.map_err(GlError::Other)
        }

        /// Replaces `buffer`'s whole store with `items` (orphaning the old one); returns bytes sent.
        pub(crate) fn buffer_upload<T: Instance>(
            &self,
            buffer: glow::NativeBuffer,
            items: &[T],
        ) -> u64 {
            let bytes = instance_bytes(items);
            // SAFETY: context current; GL copies `bytes`, a valid slice, before returning.
            unsafe {
                self.ctx.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                self.ctx
                    .buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
                self.ctx.bind_buffer(glow::ARRAY_BUFFER, None);
            }
            bytes.len() as u64
        }

        /// Frees an array buffer.
        pub(crate) fn buffer_delete(&self, buffer: glow::NativeBuffer) {
            // SAFETY: context current; deleting a stale name is a GL no-op.
            unsafe { self.ctx.delete_buffer(buffer) }
        }

        /// Points inputs `attribs` of the bound vertex array at `buffer`, one step per instance,
        /// starting at instance `first`; every other instance input is disabled.
        pub(crate) fn instance_attribs(
            &self,
            buffer: glow::NativeBuffer,
            attribs: &[Attrib],
            stride: i32,
            first: u32,
        ) {
            let base = i64::from(first) * i64::from(stride);
            self.no_attribs();
            // SAFETY: context current with a vertex array bound (the painter binds it); offsets
            // stay inside the buffer because `first` ≤ its instance count and buffers hold at
            // most i32::MAX bytes.
            unsafe {
                self.ctx.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                for attrib in attribs {
                    let offset = i32::try_from(base + i64::from(attrib.offset))
                        .expect("instance buffers hold at most i32::MAX bytes");
                    self.ctx.enable_vertex_attrib_array(attrib.location);
                    match attrib.kind {
                        AttribKind::Int => self.ctx.vertex_attrib_pointer_i32(
                            attrib.location,
                            attrib.size,
                            attrib.ty,
                            stride,
                            offset,
                        ),
                        AttribKind::Float { normalized } => self.ctx.vertex_attrib_pointer_f32(
                            attrib.location,
                            attrib.size,
                            attrib.ty,
                            normalized,
                            stride,
                            offset,
                        ),
                    }
                    self.ctx.vertex_attrib_divisor(attrib.location, 1);
                }
                self.ctx.bind_buffer(glow::ARRAY_BUFFER, None);
            }
        }

        /// Disables every instance input (draws that read only uniforms and gl_VertexID).
        pub(crate) fn no_attribs(&self) {
            // SAFETY: context current; GL 3.3 and GLES 3.0 have at least 16 vertex inputs.
            unsafe {
                for location in 0..MAX_INSTANCE_ATTRIBS {
                    self.ctx.disable_vertex_attrib_array(location);
                }
            }
        }

        /// A framebuffer with `texture` as colour attachment 0; incomplete is `Framebuffer(status)`.
        pub(crate) fn framebuffer_for(
            &self,
            texture: glow::NativeTexture,
        ) -> Result<glow::NativeFramebuffer, GlError> {
            // SAFETY: context current; `texture` is a live 2D texture of this context.
            unsafe {
                let framebuffer = self.ctx.create_framebuffer().map_err(GlError::Other)?;
                self.ctx
                    .bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                self.ctx.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(texture),
                    0,
                );
                let status = self.ctx.check_framebuffer_status(glow::FRAMEBUFFER);
                self.ctx.bind_framebuffer(glow::FRAMEBUFFER, None);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    self.ctx.delete_framebuffer(framebuffer);
                    return Err(GlError::Framebuffer(status));
                }
                Ok(framebuffer)
            }
        }

        /// A framebuffer with `textures` as colour attachments 0.. in order (1 to 4) and its draw
        /// buffers set to all of them; incomplete is `Framebuffer(status)`.
        pub(crate) fn framebuffer_for_many(
            &self,
            textures: &[glow::NativeTexture],
        ) -> Result<glow::NativeFramebuffer, GlError> {
            if !(1..=4).contains(&textures.len()) {
                return Err(GlError::Other(format!(
                    "{} colour attachments, 1 to 4 allowed",
                    textures.len()
                )));
            }
            // SAFETY: context current; every texture is a live 2D texture of this context and
            // at most 4 attachments are used (GL 3.3 / GLES 3.0 guarantee 4 draw buffers).
            unsafe {
                let framebuffer = self.ctx.create_framebuffer().map_err(GlError::Other)?;
                self.ctx
                    .bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                let buffers: Vec<u32> = (0u32..)
                    .zip(textures)
                    .map(|(i, texture)| {
                        let attachment = glow::COLOR_ATTACHMENT0 + i;
                        self.ctx.framebuffer_texture_2d(
                            glow::FRAMEBUFFER,
                            attachment,
                            glow::TEXTURE_2D,
                            Some(*texture),
                            0,
                        );
                        attachment
                    })
                    .collect();
                self.ctx.draw_buffers(&buffers);
                let status = self.ctx.check_framebuffer_status(glow::FRAMEBUFFER);
                self.ctx.bind_framebuffer(glow::FRAMEBUFFER, None);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    self.ctx.delete_framebuffer(framebuffer);
                    return Err(GlError::Framebuffer(status));
                }
                Ok(framebuffer)
            }
        }

        /// Frees a framebuffer (its texture stays).
        pub(crate) fn framebuffer_delete(&self, framebuffer: glow::NativeFramebuffer) {
            // SAFETY: context current; deleting a stale name is a GL no-op.
            unsafe { self.ctx.delete_framebuffer(framebuffer) }
        }

        /// Draw and read target; None is the context's default framebuffer.
        pub(crate) fn bind_framebuffer(&self, framebuffer: Option<glow::NativeFramebuffer>) {
            // SAFETY: context current; the framebuffer belongs to this context.
            unsafe { self.ctx.bind_framebuffer(glow::FRAMEBUFFER, framebuffer) }
        }

        /// Uploads the `(x, y, w, h)` rect of an atlas whose CPU copy is `stride` texels wide and
        /// tightly packed in `pixels`; the same rect of `texture` receives it.
        pub(crate) fn texture_upload_rect(
            &self,
            texture: glow::NativeTexture,
            format: u32,
            stride: u32,
            rect: (u32, u32, u32, u32),
            pixels: &[u8],
        ) -> Result<(), GlError> {
            let (x, y, w, h) = rect;
            if w == 0 || h == 0 {
                return Ok(());
            }
            let bpp = bytes_per_pixel(format)? as u64;
            let last =
                (u64::from(y) + u64::from(h) - 1) * u64::from(stride) + u64::from(x) + u64::from(w);
            if u64::from(x) + u64::from(w) > u64::from(stride) || last * bpp > pixels.len() as u64 {
                return Err(GlError::Other(format!(
                    "rect {rect:?} outside a {stride}-texel-wide atlas of {} bytes",
                    pixels.len()
                )));
            }
            let (gx, gy, gw, gh, gstride) = (
                gl_int(x)?,
                gl_int(y)?,
                gl_int(w)?,
                gl_int(h)?,
                gl_int(stride)?,
            );
            // SAFETY: context current; with row length `stride` and skips (x, y), GL reads rows
            // y..y+h and columns x..x+w of `pixels`, inside the slice by the check above.
            unsafe {
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                self.unpack_rows(gstride, gx, gy);
                self.ctx.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    gx,
                    gy,
                    gw,
                    gh,
                    format,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
                self.unpack_rows(0, 0, 0);
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
            }
            Ok(())
        }

        /// Allocates an `RGBA32UI` texture of `size` texels, nearest-filtered and clamped, its
        /// contents undefined until `texture_upload_rows_rgba32ui` writes them.
        pub(crate) fn texture_new_rgba32ui(
            &self,
            size: (u32, u32),
        ) -> Result<glow::NativeTexture, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            // SAFETY: context current; no client memory is read (no pixel data).
            unsafe {
                let texture = self.ctx.create_texture().map_err(GlError::Other)?;
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (parameter, value) in [
                    (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                    (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    self.ctx
                        .tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
                }
                self.ctx.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA32UI as i32,
                    width,
                    height,
                    0,
                    glow::RGBA_INTEGER,
                    glow::UNSIGNED_INT,
                    glow::PixelUnpackData::Slice(None),
                );
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
                Ok(texture)
            }
        }

        /// Uploads rows `first..first + count` of an `RGBA32UI` texture `width` texels wide;
        /// `texels` holds the whole texture, 16 native-endian bytes per texel, row 0 first.
        pub(crate) fn texture_upload_rows_rgba32ui(
            &self,
            texture: glow::NativeTexture,
            width: u32,
            first: u32,
            count: u32,
            texels: &[u8],
        ) -> Result<(), GlError> {
            if width == 0 || count == 0 {
                return Ok(());
            }
            let row_bytes = u64::from(width) * 16;
            let start = u64::from(first).saturating_mul(row_bytes);
            let end = (u64::from(first) + u64::from(count)).saturating_mul(row_bytes);
            let rows = usize::try_from(start)
                .ok()
                .zip(usize::try_from(end).ok())
                .and_then(|(start, end)| texels.get(start..end))
                .ok_or_else(|| {
                    GlError::Other(format!(
                        "rows {first}+{count} outside a {width}-texel-wide grid of {} bytes",
                        texels.len()
                    ))
                })?;
            let (gwidth, gfirst, gcount) = (gl_int(width)?, gl_int(first)?, gl_int(count)?);
            // SAFETY: context current; `rows` holds exactly width × count RGBA32UI texels (checked
            // above) and unpacking is reset to tight rows before the upload.
            unsafe {
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
                self.unpack_rows(0, 0, 0);
                self.ctx.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    gfirst,
                    gwidth,
                    gcount,
                    glow::RGBA_INTEGER,
                    glow::UNSIGNED_INT,
                    glow::PixelUnpackData::Slice(Some(rows)),
                );
                self.ctx.bind_texture(glow::TEXTURE_2D, None);
            }
            Ok(())
        }

        /// Binds `texture` on texture unit `unit` (0-based).
        pub(crate) fn bind_texture_unit(&self, unit: u32, texture: glow::NativeTexture) {
            // SAFETY: context current; the painter uses units 0 and 1 (GL 3.3 / GLES 3.0 have ≥ 16).
            unsafe {
                self.ctx.active_texture(glow::TEXTURE0 + unit);
                self.ctx.bind_texture(glow::TEXTURE_2D, Some(texture));
            }
        }

        /// `glEnable(capability)`.
        pub(crate) fn enable(&self, capability: u32) {
            // SAFETY: context current; an enum the context lacks is a GL error, not memory access.
            unsafe { self.ctx.enable(capability) }
        }

        /// `glDisable(capability)`.
        pub(crate) fn disable(&self, capability: u32) {
            // SAFETY: as `enable`.
            unsafe { self.ctx.disable(capability) }
        }

        /// Blending on, premultiplied "over": src + dst × (1 − src alpha).
        pub(crate) fn blend_premultiplied(&self) {
            // SAFETY: context current.
            unsafe {
                self.ctx.enable(glow::BLEND);
                self.ctx.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            }
        }

        /// Viewport covering `size` device px from the origin.
        pub(crate) fn viewport(&self, size: (u32, u32)) {
            let width = i32::try_from(size.0).expect("targets are capped at GL_MAX_TEXTURE_SIZE");
            let height = i32::try_from(size.1).expect("targets are capped at GL_MAX_TEXTURE_SIZE");
            // SAFETY: context current.
            unsafe { self.ctx.viewport(0, 0, width, height) }
        }

        /// Scissor test on with an empty rectangle: draws issued until it is disabled rasterise
        /// no fragment, yet the driver still readies every program they bind.
        pub(crate) fn scissor_nothing(&self) {
            // SAFETY: context current; a zero-sized scissor box is valid.
            unsafe {
                self.ctx.enable(glow::SCISSOR_TEST);
                self.ctx.scissor(0, 0, 0, 0);
            }
        }

        /// Clears the bound framebuffer's colour to `rgba` (premultiplied; linear for sRGB targets).
        pub(crate) fn clear(&self, rgba: [f32; 4]) {
            // SAFETY: context current.
            unsafe {
                self.ctx.clear_color(rgba[0], rgba[1], rgba[2], rgba[3]);
                self.ctx.clear(glow::COLOR_BUFFER_BIT);
            }
        }

        /// `instances` unit quads (4-vertex strips, corners from gl_VertexID).
        pub(crate) fn draw_quads(&self, instances: u32) {
            let count =
                i32::try_from(instances).expect("instance counts are capped by the buffer size");
            // SAFETY: context current; the caller bound inputs covering `instances` instances.
            unsafe {
                self.ctx
                    .draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, count)
            }
        }

        /// One quad whose corners and placement come from uniforms.
        pub(crate) fn draw_quad(&self) {
            // SAFETY: context current; no vertex input is read.
            unsafe { self.ctx.draw_arrays(glow::TRIANGLE_STRIP, 0, 4) }
        }

        /// One triangle covering the viewport.
        pub(crate) fn draw_fullscreen_triangle(&self) {
            // SAFETY: context current; no vertex input is read.
            unsafe { self.ctx.draw_arrays(glow::TRIANGLES, 0, 3) }
        }

        /// A fence after every command so far, flushed so another context can wait on it;
        /// returns the raw `GLsync`.
        pub(crate) fn fence(&self) -> Result<usize, GlError> {
            // SAFETY: context current.
            let fence = unsafe { self.ctx.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) }
                .map_err(GlError::Other)?;
            // SAFETY: context current.
            unsafe { self.ctx.flush() };
            Ok(fence.0 as usize)
        }

        /// Blocks until every submitted command finished (shader worker hand-back, test readback).
        pub(crate) fn finish(&self) {
            // SAFETY: context current.
            unsafe { self.ctx.finish() }
        }

        /// Reads `size` RGBA8 pixels of the bound read framebuffer, rows in memory order.
        #[cfg(feature = "test-egl")]
        pub(crate) fn read_rgba(&self, size: (u32, u32)) -> Result<Vec<u8>, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            let mut pixels = vec![0u8; size.0 as usize * size.1 as usize * 4];
            // SAFETY: context current; `pixels` holds exactly width × height RGBA8 texels with
            // pack alignment 1 and no pack row length or skips (never changed by this crate).
            unsafe {
                self.ctx.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                self.ctx.read_pixels(
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels[..])),
                );
            }
            Ok(pixels)
        }

        /// Reads `size` RGBA float texels of the bound read framebuffer (a float target), rows in
        /// memory order.
        #[cfg(all(test, feature = "test-egl"))]
        pub(crate) fn read_rgba_f32(&self, size: (u32, u32)) -> Result<Vec<f32>, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            let mut bytes = vec![0u8; size.0 as usize * size.1 as usize * 16];
            // SAFETY: context current; `bytes` holds exactly width × height RGBA FLOAT texels
            // with pack alignment 1 and no pack row length or skips.
            unsafe {
                self.ctx.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                self.ctx.read_pixels(
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::FLOAT,
                    glow::PixelPackData::Slice(Some(&mut bytes[..])),
                );
            }
            Ok(bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| f32::from_ne_bytes(*word))
                .collect())
        }

        /// Reads `size` texels of the bound read framebuffer's `RGBA32UI` colour buffer: 16
        /// native-endian bytes per texel, rows in memory order.
        #[cfg(feature = "test-egl")]
        pub(crate) fn read_rgba32ui(&self, size: (u32, u32)) -> Result<Vec<u8>, GlError> {
            let (width, height) = (gl_int(size.0)?, gl_int(size.1)?);
            let mut texels = vec![0u8; size.0 as usize * size.1 as usize * 16];
            // SAFETY: context current; `texels` holds exactly width × height RGBA32UI texels with
            // pack alignment 1 and no pack row length or skips (never changed by this crate).
            unsafe {
                self.ctx.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                self.ctx.read_pixels(
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA_INTEGER,
                    glow::UNSIGNED_INT,
                    glow::PixelPackData::Slice(Some(&mut texels[..])),
                );
            }
            Ok(texels)
        }

        /// A new query object for `GL_TIME_ELAPSED`; only when `GlCaps::timer_query`.
        pub(crate) fn query_new(&self) -> Result<glow::NativeQuery, GlError> {
            // SAFETY: context current; callers check `timer_query` first.
            let created = unsafe { self.ctx.create_query() };
            created.map_err(GlError::Other)
        }

        /// Starts timing the commands that follow.
        pub(crate) fn query_begin_elapsed(&self, query: glow::NativeQuery) {
            // SAFETY: context current; `query` is not active (one frame in flight at a time).
            unsafe { self.ctx.begin_query(glow::TIME_ELAPSED, query) }
        }

        /// Stops the active `GL_TIME_ELAPSED` query.
        pub(crate) fn query_end_elapsed(&self) {
            // SAFETY: context current; called only after `query_begin_elapsed`.
            unsafe { self.ctx.end_query(glow::TIME_ELAPSED) }
        }

        /// Elapsed ns when the result is ready; never waits.
        pub(crate) fn query_result(&self, query: glow::NativeQuery) -> Option<u64> {
            // SAFETY: context current; `query` has been ended.
            unsafe {
                if self
                    .ctx
                    .get_query_parameter_u32(query, glow::QUERY_RESULT_AVAILABLE)
                    == 0
                {
                    None
                } else {
                    Some(self.ctx.get_query_parameter_u64(query, glow::QUERY_RESULT))
                }
            }
        }

        /// Whether a disjoint event voided timings (GLES with EXT_disjoint_timer_query only).
        pub(crate) fn gpu_disjoint(&self) -> bool {
            self.integer(GPU_DISJOINT_EXT) != 0
        }

        /// Whether `texture` names a live texture object of the current context.
        #[cfg(feature = "test-egl")]
        pub(crate) fn is_texture(&self, texture: glow::NativeTexture) -> bool {
            // SAFETY: context current; glIsTexture only queries.
            unsafe { self.ctx.is_texture(texture) }
        }

        /// Whether `program` names a live program object of the current context.
        #[cfg(feature = "test-egl")]
        pub(crate) fn is_program(&self, program: glow::NativeProgram) -> bool {
            // SAFETY: context current; glIsProgram only queries.
            unsafe { self.ctx.is_program(program) }
        }
    }

    /// `value` as a GLint, refusing what GL cannot take.
    fn gl_int(value: u32) -> Result<i32, GlError> {
        i32::try_from(value).map_err(|_| GlError::Other(format!("{value} exceeds GLint")))
    }

    /// Bytes per texel of the upload formats this crate uses.
    fn bytes_per_pixel(format: u32) -> Result<usize, GlError> {
        match format {
            glow::RED => Ok(1),
            glow::RGBA => Ok(4),
            other => Err(GlError::Other(format!(
                "unsupported pixel format {other:#x}"
            ))),
        }
    }

    /// Byte view of instances for `glBufferData`.
    fn instance_bytes<T: Instance>(items: &[T]) -> &[u8] {
        // SAFETY: `Instance` is sealed to the `repr(C)` types of gl/instances.rs whose padding is
        // spelled out as `_pad` fields, so every byte is initialised; u8 has alignment 1 and the
        // length is the slice's size in bytes.
        unsafe {
            std::slice::from_raw_parts(items.as_ptr().cast::<u8>(), std::mem::size_of_val(items))
        }
    }
}

// == fontconfig font list ==

#[cfg(any(test, not(feature = "bundled-nerd-symbols")))]
pub(crate) use fc_list::fc_current_family_file;
pub(crate) use fc_list::{
    ascii_advances, fc_list_faces, fc_loaded_file, fc_weight_from_css, font_family_names, FcFace,
};

/// Fontconfig's font list and font match for the font catalogue, and the HarfBuzz advances
/// of its monospace check. Every fontconfig object is released before returning; callers get
/// plain data.
mod fc_list {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::marker::PhantomData;
    use std::ptr::null_mut;

    use glib::translate::ToGlibPtr;

    use super::fc_private::{
        FcConfigDestroy, FcFontList, FcFontSet, FcFontSetDestroy, FcObjectSetAdd,
        FcObjectSetCreate, FcObjectSetDestroy, FcPatternAddString, FcPatternCreate,
        FcPatternDestroy, FcPatternGetString, FC_RESULT_MATCH,
    };

    /// One fontconfig pattern of the font list, as plain data.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct FcFace {
        /// Every `family` value in fontconfig's order; the first is Pango's family name.
        pub(crate) names: Vec<String>,
        /// The first `style` value (localised by fontconfig like the names).
        pub(crate) style: String,
        /// Fontconfig's weight scale; None for a variable font's master pattern (a range).
        pub(crate) weight: Option<f64>,
        /// `weight` on the CSS/OpenType scale, rounded.
        pub(crate) css_weight: Option<u16>,
        pub(crate) italic: bool,
        /// Fontconfig width (100 normal, 75 condensed…); None when absent or a range.
        pub(crate) width: Option<i32>,
        /// Fontconfig `spacing` (90 dual, 100 mono, 110 charcell); None when proportional.
        pub(crate) spacing: Option<i32>,
        /// The variable font's master pattern.
        pub(crate) variable: bool,
        pub(crate) named_instance: bool,
        /// `fontformat`, e.g. "TrueType" or "CFF".
        pub(crate) format: String,
        pub(crate) file: String,
        pub(crate) index: i32,
        /// The probe characters and the characters of `names` the face's charset has, sorted.
        pub(crate) covered: Vec<char>,
    }

    /// `FcMatchPattern`: the substitutions applied to a query.
    const FC_MATCH_PATTERN: c_int = 0;
    /// `FC_SLANT_ROMAN`.
    const FC_SLANT_ROMAN: c_int = 0;
    /// `FC_WEIGHT_REGULAR`.
    #[cfg(any(test, not(feature = "bundled-nerd-symbols")))]
    const FC_WEIGHT_REGULAR: f64 = 80.0;
    /// The objects the font list returns per pattern.
    const OBJECTS: [&CStr; 12] = [
        c"family",
        c"style",
        c"weight",
        c"slant",
        c"width",
        c"spacing",
        c"variable",
        c"namedinstance",
        c"fontformat",
        c"file",
        c"index",
        c"charset",
    ];

    #[link(name = "fontconfig")]
    extern "C" {
        /// `config` with one more reference; NULL takes the current config, loading it on
        /// first use.
        fn FcConfigReference(config: *mut c_void) -> *mut c_void;
        fn FcPatternAddDouble(pattern: *mut c_void, object: *const c_char, d: f64) -> c_int;
        fn FcPatternAddInteger(pattern: *mut c_void, object: *const c_char, i: c_int) -> c_int;
        fn FcPatternGetDouble(
            pattern: *mut c_void,
            object: *const c_char,
            n: c_int,
            d: *mut f64,
        ) -> c_int;
        fn FcPatternGetInteger(
            pattern: *mut c_void,
            object: *const c_char,
            n: c_int,
            i: *mut c_int,
        ) -> c_int;
        fn FcPatternGetBool(
            pattern: *mut c_void,
            object: *const c_char,
            n: c_int,
            b: *mut c_int,
        ) -> c_int;
        fn FcPatternGetCharSet(
            pattern: *mut c_void,
            object: *const c_char,
            n: c_int,
            c: *mut *mut c_void,
        ) -> c_int;
        fn FcCharSetHasChar(charset: *const c_void, ucs4: u32) -> c_int;
        fn FcConfigSubstitute(config: *mut c_void, pattern: *mut c_void, kind: c_int) -> c_int;
        fn FcDefaultSubstitute(pattern: *mut c_void);
        /// The best match for `pattern`, owned by the caller; NULL when nothing matches.
        fn FcFontMatch(
            config: *mut c_void,
            pattern: *mut c_void,
            result: *mut c_int,
        ) -> *mut c_void;
        /// Pure arithmetic over fontconfig's weight table.
        fn FcWeightFromOpenTypeDouble(weight: f64) -> f64;
        /// Pure arithmetic over fontconfig's weight table; -1 for an invalid weight.
        fn FcWeightToOpenTypeDouble(weight: f64) -> f64;
    }

    #[link(name = "pangoft2-1.0")]
    extern "C" {
        /// The config a PangoFcFontMap was given (owned by the map); NULL when it uses the
        /// current one.
        fn pango_fc_font_map_get_config(fcfontmap: *mut c_void) -> *mut c_void;
        /// The pattern a PangoFcFont was loaded from, owned by the font.
        fn pango_fc_font_get_pattern(font: *mut c_void) -> *mut c_void;
    }

    #[link(name = "harfbuzz")]
    extern "C" {
        /// The cmap glyph of `unicode`; false when there is none.
        fn hb_font_get_nominal_glyph(font: *mut c_void, unicode: u32, glyph: *mut u32) -> c_int;
        /// Horizontal advance in the font's scale.
        fn hb_font_get_glyph_h_advance(font: *mut c_void, glyph: u32) -> i32;
    }

    /// Every fontconfig family name of the face `font` was loaded from, in fontconfig's order;
    /// empty when `font` is not a fontconfig font or a name is not UTF-8.
    pub(crate) fn font_family_names(font: &pango::Font) -> Vec<String> {
        use glib::prelude::*;
        let Some(fc_font) = glib::Type::from_name("PangoFcFont") else {
            return Vec::new();
        };
        if !font.type_().is_a(fc_font) {
            return Vec::new();
        }
        let raw: *mut pango::ffi::PangoFont = font.to_glib_none().0;
        // SAFETY: `font` is a PangoFcFont (checked above) and alive for the call; the pattern
        // is owned by the font (transfer none) and only read while `font` is borrowed.
        let pattern = unsafe { pango_fc_font_get_pattern(raw.cast()) };
        if pattern.is_null() {
            return Vec::new();
        }
        let pattern = Pattern {
            raw: pattern,
            _owner: PhantomData,
        };
        pattern.utf8_strings(c"family").unwrap_or_default()
    }

    /// A fontconfig object released with `release` on drop.
    struct Owned {
        raw: *mut c_void,
        release: unsafe extern "C" fn(*mut c_void),
    }

    impl Owned {
        /// None for NULL: an allocation failed or nothing matched.
        fn new(raw: *mut c_void, release: unsafe extern "C" fn(*mut c_void)) -> Option<Self> {
            (!raw.is_null()).then_some(Self { raw, release })
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: `raw` is non-null and owned here (one allocation or one reference);
            // `release` is the destroy function of its type and nothing uses `raw` afterwards.
            unsafe { (self.release)(self.raw) }
        }
    }

    /// `FcFontSetDestroy` with the signature [`Owned`] stores.
    unsafe extern "C" fn destroy_font_set(set: *mut c_void) {
        // SAFETY: `Owned` passes only the `FcFontSet` it owns, once; the cast restores its type.
        unsafe { FcFontSetDestroy(set.cast()) }
    }

    /// A pattern owned by a font set or an `Owned` that outlives `'a`.
    #[derive(Clone, Copy)]
    struct Pattern<'a> {
        raw: *mut c_void,
        _owner: PhantomData<&'a Owned>,
    }

    impl<'a> Pattern<'a> {
        /// The pattern `owner` holds.
        fn of(owner: &'a Owned) -> Self {
            Self::in_set(owner, owner.raw)
        }

        /// Pattern `raw` of the font set `set` owns.
        fn in_set(_set: &'a Owned, raw: *mut c_void) -> Self {
            Self {
                raw,
                _owner: PhantomData,
            }
        }

        /// Value `n` of `object`, borrowed from the pattern.
        fn c_string(self, object: &CStr, n: c_int) -> Option<&'a CStr> {
            let mut out: *mut u8 = null_mut();
            // SAFETY: `raw` is a live pattern for 'a; fontconfig stores a pointer to a string
            // the pattern owns.
            let found = unsafe { FcPatternGetString(self.raw, object.as_ptr(), n, &mut out) }
                == FC_RESULT_MATCH;
            // SAFETY: non-null, NUL-terminated and owned by the pattern, which outlives 'a.
            (found && !out.is_null()).then(|| unsafe { CStr::from_ptr(out.cast::<c_char>()) })
        }

        /// Value `n` of `object`; invalid UTF-8 becomes U+FFFD.
        fn string(self, object: &CStr, n: c_int) -> Option<String> {
            self.c_string(object, n)
                .map(|value| value.to_string_lossy().into_owned())
        }

        /// Every value of `object`, in order; None when one is not UTF-8.
        fn utf8_strings(self, object: &CStr) -> Option<Vec<String>> {
            (0..c_int::MAX)
                .map_while(|n| self.c_string(object, n))
                .map(|value| value.to_str().ok().map(str::to_owned))
                .collect()
        }

        fn double(self, object: &CStr) -> Option<f64> {
            let mut out = 0.0;
            // SAFETY: `raw` is a live pattern; `out` is writable.
            (unsafe { FcPatternGetDouble(self.raw, object.as_ptr(), 0, &mut out) }
                == FC_RESULT_MATCH)
                .then_some(out)
        }

        fn integer(self, object: &CStr) -> Option<i32> {
            let mut out: c_int = 0;
            // SAFETY: `raw` is a live pattern; `out` is writable.
            (unsafe { FcPatternGetInteger(self.raw, object.as_ptr(), 0, &mut out) }
                == FC_RESULT_MATCH)
                .then_some(out)
        }

        /// False when absent.
        fn boolean(self, object: &CStr) -> bool {
            let mut out: c_int = 0;
            // SAFETY: `raw` is a live pattern; `out` is writable.
            let found = unsafe { FcPatternGetBool(self.raw, object.as_ptr(), 0, &mut out) }
                == FC_RESULT_MATCH;
            found && out != 0
        }

        /// The chars of `wanted` the pattern's charset has, sorted and deduplicated.
        fn covered(self, wanted: impl IntoIterator<Item = char>) -> Vec<char> {
            let mut charset: *mut c_void = null_mut();
            // SAFETY: `raw` is a live pattern; the charset stays owned by it.
            let found =
                unsafe { FcPatternGetCharSet(self.raw, c"charset".as_ptr(), 0, &mut charset) }
                    == FC_RESULT_MATCH;
            if !found || charset.is_null() {
                return Vec::new();
            }
            let mut chars: Vec<char> = wanted
                .into_iter()
                // SAFETY: `charset` lives as long as the pattern; the call only reads it.
                .filter(|&c| unsafe { FcCharSetHasChar(charset, u32::from(c)) } != 0)
                .collect();
            chars.sort_unstable();
            chars.dedup();
            chars
        }
    }

    /// The config `map` lists from, with a reference held: the map's own, else the current
    /// one. None when fontconfig has no configuration.
    fn map_config(map: &pango::FontMap) -> Option<Owned> {
        use glib::prelude::ObjectExt;
        let own = match glib::Type::from_name("PangoFcFontMap") {
            Some(fc_map) if map.type_().is_a(fc_map) => {
                let raw = ToGlibPtr::<*mut pango::ffi::PangoFontMap>::to_glib_none(map).0;
                // SAFETY: `raw` is a live PangoFcFontMap (type checked) borrowed for the call;
                // the config is owned by the map (transfer none).
                unsafe { pango_fc_font_map_get_config(raw.cast()) }
            }
            _ => null_mut(),
        };
        // SAFETY: `own` is NULL or a config `map` keeps alive during this call; the reference
        // taken here keeps it alive past a reload until `Owned` drops it.
        Owned::new(unsafe { FcConfigReference(own) }, FcConfigDestroy)
    }

    /// Every pattern of the config `map` lists from, in fontconfig's order. Each face's
    /// charset is asked about `probes` and the characters of its own names.
    pub(crate) fn fc_list_faces(map: &pango::FontMap, probes: &[char]) -> Vec<FcFace> {
        let Some(config) = map_config(map) else {
            return Vec::new();
        };
        // SAFETY: no preconditions; NULL on allocation failure.
        let Some(query) = Owned::new(unsafe { FcPatternCreate() }, FcPatternDestroy) else {
            return Vec::new();
        };
        // SAFETY: no preconditions; NULL on allocation failure.
        let Some(objects) = Owned::new(unsafe { FcObjectSetCreate() }, FcObjectSetDestroy) else {
            return Vec::new();
        };
        for object in OBJECTS {
            // SAFETY: `objects` is live; fontconfig copies the static name.
            unsafe { FcObjectSetAdd(objects.raw, object.as_ptr()) };
        }
        // SAFETY: all three are live; the empty query matches every font and the caller owns
        // the returned set.
        let listed = unsafe { FcFontList(config.raw, query.raw, objects.raw) };
        let Some(set) = Owned::new(listed.cast(), destroy_font_set) else {
            return Vec::new();
        };
        // SAFETY: `set` is a live FcFontSet owned here: `fonts` holds `nfont` pattern pointers.
        let fonts: &[*mut c_void] = unsafe {
            let header = &*set.raw.cast::<FcFontSet>();
            match usize::try_from(header.nfont) {
                Ok(count) if count > 0 && !header.fonts.is_null() => {
                    std::slice::from_raw_parts(header.fonts, count)
                }
                _ => &[],
            }
        };
        fonts
            .iter()
            .filter_map(|&raw| face(Pattern::in_set(&set, raw), probes))
            .collect()
    }

    /// One listed pattern as data; None when a family name is not UTF-8 (a lossy name would
    /// match nothing when stored).
    fn face(pattern: Pattern<'_>, probes: &[char]) -> Option<FcFace> {
        let names = pattern.utf8_strings(c"family")?;
        let weight = pattern.double(c"weight");
        let wanted: Vec<char> = probes
            .iter()
            .copied()
            .chain(names.iter().flat_map(|name| name.chars()))
            .collect();
        Some(FcFace {
            covered: pattern.covered(wanted),
            style: pattern.string(c"style", 0).unwrap_or_default(),
            css_weight: weight.map(fc_weight_to_css),
            weight,
            italic: pattern
                .integer(c"slant")
                .is_some_and(|slant| slant != FC_SLANT_ROMAN),
            width: pattern.integer(c"width"),
            spacing: pattern.integer(c"spacing"),
            variable: pattern.boolean(c"variable"),
            named_instance: pattern.boolean(c"namedinstance"),
            format: pattern.string(c"fontformat", 0).unwrap_or_default(),
            file: pattern.string(c"file", 0).unwrap_or_default(),
            index: pattern.integer(c"index").unwrap_or(0),
            names,
        })
    }

    /// The (file, index) fontconfig loads for `family` at upright fontconfig `weight` under
    /// `map`'s config; None when nothing matches or `family` holds a NUL.
    pub(crate) fn fc_loaded_file(
        map: &pango::FontMap,
        family: &str,
        weight: f64,
    ) -> Option<(String, i32)> {
        let config = map_config(map)?;
        let matched = font_match(&config, family, weight)?;
        let pattern = Pattern::of(&matched);
        Some((
            pattern.string(c"file", 0)?,
            pattern.integer(c"index").unwrap_or(0),
        ))
    }

    /// The file the current configuration loads for `family`'s regular face, as every other
    /// application would get it; None when that match is another family (none installed), or
    /// `family` holds a NUL.
    #[cfg(any(test, not(feature = "bundled-nerd-symbols")))]
    pub(crate) fn fc_current_family_file(family: &str) -> Option<std::path::PathBuf> {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: NULL takes the current config; the reference taken is released by `Owned`.
        let config = Owned::new(unsafe { FcConfigReference(null_mut()) }, FcConfigDestroy)?;
        let matched = font_match(&config, family, FC_WEIGHT_REGULAR)?;
        let pattern = Pattern::of(&matched);
        let names = pattern.utf8_strings(c"family")?;
        if !names
            .iter()
            .any(|name| crate::font::symbols::same_family(name, family))
        {
            return None;
        }
        let file = pattern.c_string(c"file", 0)?;
        Some(std::path::PathBuf::from(OsStr::from_bytes(file.to_bytes())))
    }

    /// Fontconfig's best match under `config` for `family` upright at fontconfig `weight`,
    /// after the configuration's and the default substitutions; None when nothing matches or
    /// `family` holds a NUL.
    fn font_match(config: &Owned, family: &str, weight: f64) -> Option<Owned> {
        let family = CString::new(family).ok()?;
        // SAFETY: no preconditions; NULL on allocation failure.
        let query = Owned::new(unsafe { FcPatternCreate() }, FcPatternDestroy)?;
        // SAFETY: `query` and `config` are live; fontconfig copies the string and values.
        unsafe {
            FcPatternAddString(query.raw, c"family".as_ptr(), family.as_ptr().cast());
            FcPatternAddDouble(query.raw, c"weight".as_ptr(), weight);
            FcPatternAddInteger(query.raw, c"slant".as_ptr(), FC_SLANT_ROMAN);
            FcConfigSubstitute(config.raw, query.raw, FC_MATCH_PATTERN);
            FcDefaultSubstitute(query.raw);
        }
        let mut result: c_int = 0;
        // SAFETY: both live; the match is the caller's (NULL when none).
        let found = unsafe { FcFontMatch(config.raw, query.raw, &mut result) };
        Owned::new(found, FcPatternDestroy)
    }

    /// Fontconfig's weight for a CSS/OpenType weight.
    pub(crate) fn fc_weight_from_css(css: u16) -> f64 {
        // SAFETY: pure arithmetic, no fontconfig state.
        unsafe { FcWeightFromOpenTypeDouble(f64::from(css)) }
    }

    /// The CSS weight of a fontconfig weight, rounded into 1–1000.
    fn fc_weight_to_css(weight: f64) -> u16 {
        // SAFETY: pure arithmetic, no fontconfig state.
        let css = unsafe { FcWeightToOpenTypeDouble(weight) };
        css.round().clamp(1.0, 1000.0) as u16
    }

    /// The advances of U+0020–007E in `font`'s HarfBuzz font, in order; None when one of
    /// them has no glyph (or only .notdef) or the font has no HarfBuzz font.
    pub(crate) fn ascii_advances(font: &pango::Font) -> Option<Vec<i32>> {
        let raw: *mut pango_sys::PangoFont = font.to_glib_none().0;
        // A PangoFcFont holds its map through a weak pointer (`pango_fc_font_set_property`,
        // pango/pangofc-font.c), cleared when the map is finalised, and
        // `pango_fc_font_create_hb_font` passes it to `pango_fc_font_map_get_hb_face` without
        // the NULL check the file's other readers make (checked in Pango 1.58.2). A font that
        // outlived its map would crash there, so it gets no advances instead.
        // SAFETY: `raw` is a live PangoFont for the borrow; the fontmap is only compared with
        // NULL.
        if unsafe { pango_sys::pango_font_get_font_map(raw) }.is_null() {
            return None;
        }
        // SAFETY: `raw` is live with a live fontmap; the hb_font is owned by the font (transfer
        // none) or NULL.
        let hb_font = unsafe { pango_sys::pango_font_get_hb_font(raw) }.cast_mut();
        if hb_font.is_null() {
            return None;
        }
        (0x20u32..=0x7E)
            .map(|unicode| {
                let mut glyph = 0u32;
                // SAFETY: `hb_font` is owned by `font`, alive for this call; `glyph` is writable.
                let found = unsafe { hb_font_get_nominal_glyph(hb_font, unicode, &mut glyph) } != 0;
                // SAFETY: as above; `glyph` is a glyph of this font.
                (found && glyph != 0)
                    .then(|| unsafe { hb_font_get_glyph_h_advance(hb_font, glyph) })
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A pattern holding `families` as raw `family` values.
        fn pattern(families: &[&[u8]]) -> Owned {
            // SAFETY: no preconditions; NULL on allocation failure.
            let pattern = Owned::new(unsafe { FcPatternCreate() }, FcPatternDestroy)
                .expect("fontconfig allocates a pattern");
            for family in families {
                let family = CString::new(*family).expect("no NUL in the test names");
                // SAFETY: the pattern is live; fontconfig copies the string.
                unsafe {
                    FcPatternAddString(pattern.raw, c"family".as_ptr(), family.as_ptr().cast())
                };
            }
            pattern
        }

        /// Adversary: a family name that is not UTF-8 drops the face instead of listing a
        /// name full of U+FFFD that fontconfig would never match.
        #[test]
        fn a_face_whose_family_names_are_not_utf8_is_skipped() {
            let good = pattern(&[b"Good", b"Good Alias"]);
            let names = face(Pattern::of(&good), &[]).map(|face| face.names);
            assert_eq!(
                names,
                Some(vec!["Good".to_owned(), "Good Alias".to_owned()])
            );
            let bad = pattern(&[b"Good", b"Bad\xff"]);
            assert_eq!(face(Pattern::of(&bad), &[]), None);
        }
    }
}

// == egl share ==

pub(crate) use egl_share::{share_current, WorkerContext};

/// The shader worker's context: a raw EGL context in the app context's share group, made on
/// the main thread and current only on the worker. The display and the app context belong to
/// GDK (or the test harness): they are only read here, never made current elsewhere nor
/// terminated.
mod egl_share {
    use std::ffi::c_void;

    use khronos_egl as egl;

    use super::epoxy_gl::RawGl;
    use crate::gl::{GlApi, GlCaps};
    use crate::types::GlError;

    /// libEGL with the EGL 1.4 entry points.
    type Egl = egl::DynamicInstance<egl::EGL1_4>;

    /// A context sharing the app's, current nowhere until `run`. One never run (its thread
    /// could not start) is leaked until the display goes.
    pub(crate) struct WorkerContext {
        egl: Egl,
        display: egl::Display,
        context: egl::Context,
        /// The client API it was made for, bound again on the worker thread.
        api: egl::Enum,
    }

    // SAFETY: EGL display and context handles name process-wide objects any thread may pass
    // to EGL; this context is current on no thread until `run` makes it current on the one
    // that owns it.
    unsafe impl Send for WorkerContext {}

    /// A context sharing the one current on this thread, made here so a failure is known at
    /// once: the API bound here (the app context's, else EGL refuses the share), the app
    /// context's config, `caps`' version and, for desktop GL, the app context's profile. No
    /// robustness, no-error or priority attribute: GDK never sets them and Mesa refuses a
    /// mismatch with the share context. Err without a current EGL context (GLX) or without
    /// `EGL_KHR_get_all_proc_addresses`, as the worker resolves core GL through it.
    pub(crate) fn share_current(caps: &GlCaps, raw: &RawGl) -> Result<WorkerContext, GlError> {
        // SAFETY: loads libEGL.so.1 and resolves the EGL 1.4 entry points; nothing else runs.
        let egl = unsafe { Egl::load_required() }
            .map_err(|e| GlError::Load(format!("libEGL.so.1: {e}")))?;
        let (Some(display), Some(share)) = (egl.get_current_display(), egl.get_current_context())
        else {
            return Err(GlError::Other("no current EGL context".to_owned()));
        };
        let listed = |display, name: &str| {
            let list = egl.query_string(display, egl::EXTENSIONS);
            list.is_ok_and(|list| list.to_string_lossy().split(' ').any(|n| n == name))
        };
        if !listed(Some(display), "EGL_KHR_get_all_proc_addresses")
            && !listed(None, "EGL_KHR_client_get_all_proc_addresses")
        {
            return Err(GlError::Other("no EGL get_all_proc_addresses".to_owned()));
        }
        let config = match egl.query_context(display, share, egl::CONFIG_ID) {
            Err(e) => return Err(GlError::Other(format!("eglQueryContext: {e}"))),
            // SAFETY: EGL_NO_CONFIG_KHR is the null config; a context reports config id 0 only
            // when it was made with it (EGL_KHR_no_config_context).
            Ok(0) => unsafe { egl::Config::from_ptr(std::ptr::null_mut()) },
            Ok(id) => egl
                .choose_first_config(display, &[egl::CONFIG_ID, id, egl::NONE])
                .map_err(|e| GlError::Other(format!("eglChooseConfig: {e}")))?
                .ok_or_else(|| GlError::Other(format!("no EGL config {id}")))?,
        };
        let (major, minor) = caps.version;
        let mut attributes = vec![
            egl::CONTEXT_MAJOR_VERSION,
            major as egl::Int,
            egl::CONTEXT_MINOR_VERSION,
            minor as egl::Int,
        ];
        if caps.api == GlApi::Gl33Core {
            let profile = raw.integer(glow::CONTEXT_PROFILE_MASK);
            attributes.extend([egl::CONTEXT_OPENGL_PROFILE_MASK, profile]);
        }
        attributes.push(egl::NONE);
        let context = egl
            .create_context(display, config, Some(share), &attributes)
            .map_err(|e| GlError::Other(format!("eglCreateContext(shared): {e}")))?;
        let api = egl.query_api();
        Ok(WorkerContext {
            egl,
            display,
            context,
            api,
        })
    }

    impl WorkerContext {
        /// On the worker thread: makes the context current without a surface (GDK requires
        /// `EGL_KHR_surfaceless_context`), runs `work` with an `eglGetProcAddress` lookup, then
        /// unbinds and destroys the context and frees the thread's EGL state. Never
        /// `eglTerminate`: the display is its owner's.
        pub(crate) fn run<R>(
            self,
            work: impl FnOnce(&mut dyn FnMut(&str) -> *const c_void) -> R,
        ) -> Result<R, GlError> {
            let current = self.egl.bind_api(self.api).and_then(|()| {
                self.egl
                    .make_current(self.display, None, None, Some(self.context))
            });
            let done = current.map(|()| {
                work(&mut |name| {
                    self.egl
                        .get_proc_address(name)
                        .map_or(std::ptr::null(), |entry| entry as *const c_void)
                })
            });
            let _ = self.egl.make_current(self.display, None, None, None);
            let _ = self.egl.destroy_context(self.display, self.context);
            let _ = self.egl.release_thread();
            done.map_err(|e| GlError::Other(format!("eglMakeCurrent(shared): {e}")))
        }
    }
}

// == egl harness ==

/// Surfaceless EGL (Mesa) for the `testing` harness: one display per process, one context per
/// harness, current on the creating thread. The display is never terminated: other harnesses of
/// the process share it.
#[cfg(feature = "test-egl")]
pub(crate) mod egl_harness {
    use std::marker::PhantomData;

    use khronos_egl as egl;

    use crate::gl::GlApi;
    use crate::types::GlError;

    /// `EGL_PLATFORM_SURFACELESS_MESA` (EGL_MESA_platform_surfaceless).
    const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;

    /// A GL 3.3 core or GLES 3.0 context with no surface, current on the thread that made it.
    pub(crate) struct SurfacelessContext {
        egl: egl::DynamicInstance<egl::EGL1_5>,
        display: egl::Display,
        context: egl::Context,
        _not_send: PhantomData<*const ()>,
    }

    impl SurfacelessContext {
        /// Creates the context for `api` on the surfaceless platform and makes it current.
        pub(crate) fn new(api: GlApi) -> Result<Self, GlError> {
            // SAFETY: loads libEGL.so.1 and resolves the EGL 1.5 entry points; nothing else runs.
            let egl = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }
                .map_err(|e| GlError::Load(format!("libEGL.so.1: {e}")))?;
            // SAFETY: the surfaceless platform takes no native display and an empty attribute list.
            let display = unsafe {
                egl.get_platform_display(
                    PLATFORM_SURFACELESS_MESA,
                    egl::DEFAULT_DISPLAY,
                    &[egl::ATTRIB_NONE],
                )
            }
            .map_err(|e| GlError::Other(format!("eglGetPlatformDisplay(surfaceless): {e}")))?;
            egl.initialize(display)
                .map_err(|e| GlError::Other(format!("eglInitialize: {e}")))?;
            let (bind, renderable, attribs): (egl::Enum, egl::Int, &[egl::Int]) = match api {
                GlApi::Gl33Core => (
                    egl::OPENGL_API,
                    egl::OPENGL_BIT,
                    &[
                        egl::CONTEXT_MAJOR_VERSION,
                        3,
                        egl::CONTEXT_MINOR_VERSION,
                        3,
                        egl::CONTEXT_OPENGL_PROFILE_MASK,
                        egl::CONTEXT_OPENGL_CORE_PROFILE_BIT,
                        egl::NONE,
                    ],
                ),
                GlApi::Gles30 => (
                    egl::OPENGL_ES_API,
                    egl::OPENGL_ES3_BIT,
                    &[
                        egl::CONTEXT_MAJOR_VERSION,
                        3,
                        egl::CONTEXT_MINOR_VERSION,
                        0,
                        egl::NONE,
                    ],
                ),
            };
            egl.bind_api(bind)
                .map_err(|e| GlError::Other(format!("eglBindAPI: {e}")))?;
            let config = egl
                .choose_first_config(
                    display,
                    &[
                        egl::RED_SIZE,
                        8,
                        egl::GREEN_SIZE,
                        8,
                        egl::BLUE_SIZE,
                        8,
                        egl::ALPHA_SIZE,
                        8,
                        egl::RENDERABLE_TYPE,
                        renderable,
                        egl::SURFACE_TYPE,
                        0,
                        egl::NONE,
                    ],
                )
                .map_err(|e| GlError::Other(format!("eglChooseConfig: {e}")))?
                .ok_or_else(|| {
                    GlError::Other("no RGBA8 EGL config on the surfaceless platform".to_owned())
                })?;
            let context = egl
                .create_context(display, config, None, attribs)
                .map_err(|e| GlError::Other(format!("eglCreateContext({api:?}): {e}")))?;
            if let Err(e) = egl.make_current(display, None, None, Some(context)) {
                let _ = egl.destroy_context(display, context);
                return Err(GlError::Other(format!("eglMakeCurrent: {e}")));
            }
            Ok(Self {
                egl,
                display,
                context,
                _not_send: PhantomData,
            })
        }
    }

    /// Releases whatever context is current on this thread (eglMakeCurrent with none), not only
    /// this one, then destroys this context: dropping an older context while a newer one is
    /// current leaves the thread with no current context.
    impl Drop for SurfacelessContext {
        fn drop(&mut self) {
            if let Err(e) = self.egl.make_current(self.display, None, None, None) {
                log::warn!("eglMakeCurrent(none): {e}");
            }
            if let Err(e) = self.egl.destroy_context(self.display, self.context) {
                log::warn!("eglDestroyContext: {e}");
            }
        }
    }
}

#[cfg(test)]
mod copy_symbol_tests {
    #[test]
    fn buffer_copies_are_a_required_entry_point() {
        assert!(super::epoxy_gl::REQUIRED_SYMBOLS.contains(&"glCopyBufferSubData"));
    }
}
