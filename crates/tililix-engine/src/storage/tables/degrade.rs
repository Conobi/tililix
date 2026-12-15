//! What a full style table hands back instead of a new id.

use crate::storage::style::{Color, LinkId, Style, StyleId};

/// The id of the nearest style that already exists, found without creating one.
///
/// Cumulative steps, each one lookup: drop the link; also drop the underline colour; also quantise
/// true colours; then three fixed rungs (no background, no foreground, neither). Ends at the
/// default style, which always exists.
pub(crate) fn degraded(style: Style, exists: impl Fn(&Style) -> Option<StyleId>) -> StyleId {
    let find = |candidate: &Style| {
        if *candidate == Style::default() {
            Some(StyleId::DEFAULT)
        } else {
            exists(candidate)
        }
    };
    let mut candidate = style;
    candidate.link = LinkId::NONE;
    if let Some(id) = find(&candidate) {
        return id;
    }
    candidate.underline_color = Color::Default;
    if let Some(id) = find(&candidate) {
        return id;
    }
    candidate.fg = candidate.fg.quantised();
    candidate.bg = candidate.bg.quantised();
    if let Some(id) = find(&candidate) {
        return id;
    }
    let rungs = [
        Style {
            bg: Color::Default,
            ..candidate
        },
        Style {
            fg: Color::Default,
            ..candidate
        },
        Style {
            fg: Color::Default,
            bg: Color::Default,
            ..candidate
        },
    ];
    for rung in &rungs {
        if let Some(id) = find(rung) {
            return id;
        }
    }
    StyleId::DEFAULT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::style::Attrs;

    fn only(known: Style, id: u16) -> impl Fn(&Style) -> Option<StyleId> {
        move |s| (*s == known).then_some(StyleId::from_raw(id))
    }

    #[test]
    fn the_link_goes_first() {
        let linked = Style {
            link: LinkId::from_raw(3),
            fg: Color::Palette(1),
            ..Style::default()
        };
        let known = Style {
            fg: Color::Palette(1),
            ..Style::default()
        };
        assert_eq!(degraded(linked, only(known, 5)), StyleId::from_raw(5));
    }

    #[test]
    fn then_the_underline_colour() {
        let wanted = Style {
            underline_color: Color::Palette(2),
            link: LinkId::from_raw(3),
            ..Style::default()
        };
        let known = Style::default();
        assert_eq!(
            degraded(wanted, only(known, 5)),
            StyleId::DEFAULT,
            "the default style needs no lookup"
        );
        let wanted = Style {
            underline_color: Color::Palette(2),
            fg: Color::Palette(1),
            ..Style::default()
        };
        let known = Style {
            fg: Color::Palette(1),
            ..Style::default()
        };
        assert_eq!(degraded(wanted, only(known, 6)), StyleId::from_raw(6));
    }

    #[test]
    fn then_quantising_then_the_colour_rungs() {
        let wanted = Style {
            fg: Color::Rgb(255, 255, 255),
            ..Style::default()
        };
        let known = Style {
            fg: Color::Palette(231),
            ..Style::default()
        };
        assert_eq!(degraded(wanted, only(known, 7)), StyleId::from_raw(7));

        let bold = Attrs::default().with_bold(true);
        let wanted = Style {
            fg: Color::Palette(3),
            bg: Color::Palette(4),
            attrs: bold,
            ..Style::default()
        };
        let known = Style {
            bg: Color::Palette(4),
            attrs: bold,
            ..Style::default()
        };
        assert_eq!(
            degraded(wanted, only(known, 8)),
            StyleId::from_raw(8),
            "no-foreground rung keeps the background"
        );
    }

    #[test]
    fn nothing_known_ends_at_the_default_style() {
        let wanted = Style {
            fg: Color::Palette(3),
            ..Style::default()
        };
        assert_eq!(degraded(wanted, |_| None), StyleId::DEFAULT);
    }
}
