//! The font table, the face descriptions, and the bundled test fonts they resolve to.

mod font_common;

use pango::prelude::*;

/// Families Pango adds by itself as aliases over whatever fonts exist.
const GENERIC: [&str; 8] = [
    "sans",
    "serif",
    "monospace",
    "system-ui",
    "cursive",
    "fantasy",
    "emoji",
    "math",
];

/// Exactly the six bundled faces exist, and system family names fall back to them.
#[test]
fn only_the_bundled_faces_resolve() {
    font_common::init();
    let ctx = font_common::context(1.0);
    let fontmap = ctx.font_map().expect("the context has a fontmap");
    let mut families = Vec::new();
    let mut faces = 0;
    for family in fontmap.list_families() {
        let name = family.name().to_string();
        if GENERIC.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        faces += family
            .list_faces()
            .iter()
            .filter(|face| !face.is_synthesized())
            .count();
        families.push(name);
    }
    families.sort();
    assert_eq!(families, font_common::FAMILIES);
    assert_eq!(
        faces, 6,
        "Fira Code and Fira Mono Regular + Bold, Cascadia Code, emoji"
    );
    for request in [
        "DejaVu Sans 12",
        "Noto Sans 12",
        "Liberation Mono 12",
        "monospace 12",
    ] {
        let font = ctx
            .load_font(&pango::FontDescription::from_string(request))
            .expect("some font resolves");
        let family = font
            .describe()
            .family()
            .map(|f| f.to_string())
            .unwrap_or_default();
        assert!(
            font_common::FAMILIES.contains(&family.as_str()),
            "{request} resolved to the system family {family}"
        );
    }
}

mod table {
    use pango::prelude::*;
    use tililix_render::font::fonts::{FaceSet, FontTable};
    use tililix_render::types::{FontId, FontRenderOptions, FontSpec, FontStyle, HintStyle};

    use super::font_common;

    fn spec(family: &str, points: f64, scale: f64) -> FontSpec {
        FontSpec::new(family, points, 96.0, scale, FontRenderOptions::default())
    }

    fn load(ctx: &pango::Context, faces: &FaceSet, style: FontStyle) -> pango::Font {
        ctx.load_font(faces.description(style))
            .expect("a bundled face resolves")
    }

    #[test]
    fn one_font_from_two_fontmaps_is_one_id() {
        font_common::init();
        let faces = FaceSet::new(&spec("Fira Code", 12.0, 1.0));
        let (a, b) = (font_common::context(1.0), font_common::context(1.0));
        let px = faces.spec().size_px;
        let mut table = FontTable::new();
        let id_a = table.intern(
            &load(&a, &faces, FontStyle::Regular),
            px,
            1.0,
            faces.spec().options,
        );
        let id_b = table.intern(
            &load(&b, &faces, FontStyle::Regular),
            px,
            1.0,
            faces.spec().options,
        );
        assert_eq!(id_a, id_b);
        assert_eq!(table.len(), 1);
    }

    /// Bold, synthetic italic, another scale, another size and another hint style are six
    /// distinct fonts.
    #[test]
    fn face_size_and_scale_each_make_a_new_id() {
        font_common::init();
        let ctx = font_common::context(1.0);
        let small = FaceSet::new(&spec("Fira Code", 12.0, 1.0));
        let large = FaceSet::new(&spec("Fira Code", 15.0, 1.0));
        let px = small.spec().size_px;
        let opts = small.spec().options;
        let slight = FontRenderOptions {
            hint_style: HintStyle::Slight,
        };
        assert_ne!(opts, slight);
        let mut table = FontTable::new();
        let ids = [
            table.intern(&load(&ctx, &small, FontStyle::Regular), px, 1.0, opts),
            table.intern(&load(&ctx, &small, FontStyle::Bold), px, 1.0, opts),
            table.intern(&load(&ctx, &small, FontStyle::Italic), px, 1.0, opts),
            table.intern(&load(&ctx, &small, FontStyle::Regular), px, 2.0, opts),
            table.intern(
                &load(&ctx, &large, FontStyle::Regular),
                large.spec().size_px,
                1.0,
                opts,
            ),
            table.intern(&load(&ctx, &small, FontStyle::Regular), px, 1.0, slight),
        ];
        let mut unique = ids.to_vec();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 6, "{ids:?}");
        assert!(!ids.contains(&FontId::SPRITE));
        assert_eq!(table.len(), 6);
    }

    /// Cascadia Code ships Regular only: its bold is synthetic, and still its own font.
    #[test]
    fn a_synthetic_bold_is_its_own_font() {
        font_common::init();
        let ctx = font_common::context(1.0);
        let faces = FaceSet::new(&spec("Cascadia Code", 12.0, 1.0));
        let regular = load(&ctx, &faces, FontStyle::Regular);
        let bold = load(&ctx, &faces, FontStyle::Bold);
        assert_eq!(bold.describe().family().as_deref(), Some("Cascadia Code"));
        let px = faces.spec().size_px;
        let mut table = FontTable::new();
        let opts = faces.spec().options;
        assert_ne!(
            table.intern(&regular, px, 1.0, opts),
            table.intern(&bold, px, 1.0, opts)
        );
    }

    #[test]
    fn font_returns_what_was_interned() {
        font_common::init();
        let ctx = font_common::context(1.0);
        let faces = FaceSet::new(&spec("Fira Mono", 12.0, 1.0));
        let mut table = FontTable::new();
        assert!(table.is_empty());
        let id = table.intern(
            &load(&ctx, &faces, FontStyle::Regular),
            faces.spec().size_px,
            1.0,
            faces.spec().options,
        );
        let font = table.font(id).expect("interned");
        assert_eq!(font.describe().family().as_deref(), Some("Fira Mono"));
        assert!(table.font(FontId::SPRITE).is_none());
        assert!(table.font(FontId(1)).is_none());
        assert!(!table.is_empty());
    }

    #[test]
    fn face_set_holds_absolute_device_px_descriptions() {
        let s = spec("Fira Code", 12.0, 1.5);
        let faces = FaceSet::new(&s);
        assert_eq!(faces.spec(), &s);
        for (style, weight, slant) in [
            (
                FontStyle::Regular,
                pango::Weight::Normal,
                pango::Style::Normal,
            ),
            (FontStyle::Bold, pango::Weight::Bold, pango::Style::Normal),
            (
                FontStyle::Italic,
                pango::Weight::Normal,
                pango::Style::Italic,
            ),
            (
                FontStyle::BoldItalic,
                pango::Weight::Bold,
                pango::Style::Italic,
            ),
        ] {
            let d = faces.description(style);
            assert_eq!(d.family().as_deref(), Some("Fira Code"), "{style:?}");
            assert_eq!((d.weight(), d.style()), (weight, slant), "{style:?}");
            assert!(d.is_size_absolute(), "{style:?}");
            assert_eq!(d.size(), 24 * pango::SCALE, "{style:?}");
        }
    }
}
