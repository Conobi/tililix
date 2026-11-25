//! Rendering of a key combination as plain text ("Ctrl · ⇧ · T"), shared by
//! menus, tooltips, first-run and the shortcuts dialog.
//!
//! GTK's own accelerator label puts Shift first and spells it out
//! (`gtk_accelerator_get_label`, "Maj+Ctrl+T" in French), so the combo is
//! laid out here instead: Ctrl, Alt, Shift, Super, then the key, one
//! `keycap` node each with a `·` between them, Shift drawn as an arrow. The other names are still GTK's
//! translated ones.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use tililix_core::{DisplayPart, KeyCombo, KeyModifiers};

/// Keycap styling, loaded app-wide at [`KBD_CSS_PRIORITY`].
///
/// The keys are small plain text, no border, separated by a `·`. They
/// wear the colour libadwaita gives a menu accelerator, on
/// purpose, so they follow libadwaita when it changes: the row's
/// foreground at `--dim-opacity` (libadwaita's `popover.menu accelerator`
/// rule, restated here so no app rule can stop it reaching the caps). It
/// sits on the `accelerator` node itself, where libadwaita's rule would
/// apply, so it replaces that rule and the colour is dimmed once. The
/// keys' text, the separators and the Shift icon inherit it, so they follow
/// the theme and high-contrast mode. Tooltips get the same small dimmed
/// caps as the menus; the shortcuts dialog keeps the dimming but shows the
/// keys at the row's text size, since there they are the content.
pub(crate) const KBD_CSS: &str = "\
accelerator.kbd { \
    color: color-mix(in srgb, currentColor var(--dim-opacity, 55%), transparent); \
    font-size: 0.8em; \
} \
accelerator.kbd label, accelerator.kbd .keycap { color: inherit; } \
accelerator.kbd image.keycap { -gtk-icon-size: 10px; } \
.shortcuts accelerator.kbd { font-size: 1em; } \
.shortcuts accelerator.kbd image.keycap { -gtk-icon-size: 13px; }";

/// Priority of [`KBD_CSS`]: above every stylesheet the app writes (window
/// and tab at `USER + 1`, per-widget styles at `USER + 2`). GTK weighs a
/// provider's priority before any selector, so a window rule such as
/// `.tililix-w-1 popover > contents label { color: … }` would otherwise
/// paint the caps' labels the full foreground.
pub(crate) const KBD_CSS_PRIORITY: u32 = gtk4::STYLE_PROVIDER_PRIORITY_USER + 3;

/// Installs [`KBD_CSS`] on `display`, once per process: the application at
/// startup, display tests before they build menus.
pub(crate) fn install_css(display: &gdk4::Display) {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.replace(true) {
        return;
    }
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(KBD_CSS);
    gtk4::style_context_add_provider_for_display(display, &provider, KBD_CSS_PRIORITY);
}

/// The icon drawn for Shift.
const SHIFT_ICON: &str = "tililix-shift-symbolic";

/// GTK's translated label for one modifier: its accelerator label with a
/// key, less the key's own label and the `+` between them.
pub(crate) fn modifier_label(modifier: KeyModifiers) -> String {
    let mods = [
        (KeyModifiers::CTRL, gdk4::ModifierType::CONTROL_MASK),
        (KeyModifiers::ALT, gdk4::ModifierType::ALT_MASK),
        (KeyModifiers::SHIFT, gdk4::ModifierType::SHIFT_MASK),
        (KeyModifiers::SUPER, gdk4::ModifierType::SUPER_MASK),
    ]
    .into_iter()
    .filter(|(flag, _)| modifier.contains(*flag))
    .fold(gdk4::ModifierType::empty(), |acc, (_, gdk)| acc | gdk);
    let key = gdk4::Key::a;
    let full = gtk4::accelerator_get_label(key, mods);
    let bare = gtk4::accelerator_get_label(key, gdk4::ModifierType::empty());
    let label = full.strip_suffix(bare.as_str()).unwrap_or(full.as_str());
    label.strip_suffix('+').unwrap_or(label).to_string()
}

/// GTK's label for `key` with `mods` ("Alt+Up"; "Alt+Haut" in French), for
/// key names written inside prose, so they match the keycaps' language.
pub(crate) fn accel_label(key: gdk4::Key, mods: gdk4::ModifierType) -> String {
    gtk4::accelerator_get_label(key, mods).into()
}

/// GTK's label for `key` with no modifiers, letters uppercase (`"T"`,
/// `"Page Down"`); its GTK name when GTK cannot parse it.
fn key_label(key: tililix_core::Key) -> String {
    let name = crate::keybinds::to_gtk_accelerator(&KeyCombo {
        key,
        mods: KeyModifiers::NONE,
    });
    match gtk4::accelerator_parse(name.as_str()) {
        Some((key, _)) => gtk4::accelerator_get_label(key, gdk4::ModifierType::empty()).into(),
        None => name,
    }
}

/// The text a keycap shows; `None` for Shift, which is an icon.
pub(crate) fn part_label(part: DisplayPart) -> Option<String> {
    match part {
        DisplayPart::Modifier(KeyModifiers::SHIFT) => None,
        DisplayPart::Modifier(modifier) => Some(modifier_label(modifier)),
        DisplayPart::Key(key) => Some(key_label(key)),
    }
}

/// The combo in the WAI-ARIA `aria-keyshortcuts` form ("Control+Shift+T"),
/// for screen readers, which never see the keycaps.
pub(crate) fn aria_shortcut(combo: &KeyCombo) -> String {
    combo
        .display_parts()
        .into_iter()
        .map(|part| match part {
            DisplayPart::Modifier(KeyModifiers::CTRL) => "Control".to_string(),
            DisplayPart::Modifier(KeyModifiers::ALT) => "Alt".to_string(),
            DisplayPart::Modifier(KeyModifiers::SHIFT) => "Shift".to_string(),
            DisplayPart::Modifier(_) => "Meta".to_string(),
            DisplayPart::Key(key) => key_label(key),
        })
        .collect::<Vec<_>>()
        .join("+")
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Kbd;

    #[glib::object_subclass]
    impl ObjectSubclass for Kbd {
        const NAME: &'static str = "TililixKbd";
        type Type = super::Kbd;
        type ParentType = gtk4::Box;

        fn class_init(klass: &mut Self::Class) {
            // The node GtkModelButton gives its accelerator, so a menu's
            // dimming and spacing apply to the caps as they do natively.
            klass.set_css_name("accelerator");
            klass.set_accessible_role(gtk4::AccessibleRole::Presentation);
        }
    }

    impl ObjectImpl for Kbd {}
    impl WidgetImpl for Kbd {}
    impl BoxImpl for Kbd {}
}

glib::wrapper! {
    /// One combo's keys, in [`KeyCombo::display_parts`] order, each a
    /// `keycap` child with a `kbd-separator` child between two of them.
    pub struct Kbd(ObjectSubclass<imp::Kbd>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
            gtk4::Orientable;
}

impl Kbd {
    /// The keys of `combo`, built once: a rebind needs a new `Kbd`.
    pub(crate) fn new(combo: &KeyCombo) -> Self {
        Self::build(combo, "\u{b7}", 4)
    }

    /// [`Kbd::new`] for narrow places: the `·` between keys sits in thin spaces (U+2009)
    /// instead of the box's 4 px gaps.
    pub(crate) fn tight(combo: &KeyCombo) -> Self {
        Self::build(combo, "\u{2009}\u{b7}\u{2009}", 0)
    }

    /// The keys of `combo` with `separator` between them, `spacing` px apart.
    fn build(combo: &KeyCombo, separator: &str, spacing: i32) -> Self {
        let kbd: Self = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Horizontal)
            .property("spacing", spacing)
            .build();
        kbd.add_css_class("kbd");
        kbd.set_valign(gtk4::Align::Center);
        for (index, part) in combo.display_parts().into_iter().enumerate() {
            if index > 0 {
                // Presentation: a screen reader hears the keys, not the dots.
                let separator = gtk4::Label::builder()
                    .label(separator)
                    .css_classes(["kbd-separator"])
                    .accessible_role(gtk4::AccessibleRole::Presentation)
                    .build();
                kbd.append(&separator);
            }
            let cap: gtk4::Widget = match part_label(part) {
                Some(text) => gtk4::Label::new(Some(&text)).upcast(),
                None => {
                    // Named, so a screen reader in the shortcuts dialog
                    // still hears the modifier the arrow stands for.
                    let shift = gtk4::Image::from_icon_name(SHIFT_ICON);
                    // GTK's own localised modifier name, not a msgid.
                    let name = modifier_label(KeyModifiers::SHIFT);
                    shift.update_property(&[gtk4::accessible::Property::Label(&name)]);
                    shift.upcast()
                }
            };
            cap.add_css_class("keycap");
            kbd.append(&cap);
        }
        kbd
    }

    /// Draws `text` in place of the combo's key, for one row standing for a
    /// family of keys ("1–9", the arrows).
    pub(crate) fn set_key_text(&self, text: &str) {
        if let Some(key) = self.last_child().and_downcast::<gtk4::Label>() {
            key.set_label(text);
        }
    }
}

/// The tooltip of a button that names an action: `label` plus the keycaps of
/// the action's current shortcut, or just `label` while it is unbound.
pub(crate) struct ShortcutTooltip {
    label: String,
    action: &'static str,
    cache: std::cell::RefCell<Option<(KeyCombo, gtk4::Widget)>>,
}

impl ShortcutTooltip {
    /// A tooltip for `label` (already translated) that shows `action`'s
    /// shortcut.
    pub(crate) fn new(label: String, action: &'static str) -> Self {
        Self {
            label,
            action,
            cache: Default::default(),
        }
    }

    /// The custom content to show, `None` for the plain label. The combo is
    /// read from the live table on every call, so a keybinding reload shows
    /// at the next hover; the widget is rebuilt only when the combo changed.
    pub(crate) fn content(&self) -> Option<gtk4::Widget> {
        let combo = crate::keybinds::display_combo(self.action)?;
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().is_none_or(|(cached, _)| *cached != combo) {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            row.append(&gtk4::Label::new(Some(&self.label)));
            row.append(&Kbd::new(&combo));
            *cache = Some((combo, row.upcast()));
        }
        cache.as_ref().map(|(_, widget)| widget.clone())
    }

    /// Shows this tooltip on `widget`, through `query-tooltip`.
    pub(crate) fn install(self, widget: &impl IsA<gtk4::Widget>) {
        widget.set_has_tooltip(true);
        widget.connect_query_tooltip(move |_, _, _, _, tooltip| {
            match self.content() {
                Some(content) => tooltip.set_custom(Some(&content)),
                None => tooltip.set_text(Some(&self.label)),
            }
            true
        });
    }
}
