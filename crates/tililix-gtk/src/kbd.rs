//! Keycap rendering of a key combination, shared by menus, tooltips and the
//! shortcuts dialog.
//!
//! GTK's own accelerator label puts Shift first and spells it out
//! (`gtk_accelerator_get_label`, "Maj+Ctrl+T" in French), so the combo is
//! laid out here instead: Ctrl, Alt, Shift, Super, then the key, one keycap
//! each, with Shift drawn as an arrow. The other names are still GTK's
//! translated ones.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use tililix_core::{DisplayPart, KeyCombo, KeyModifiers};

/// Keycap styling, loaded app-wide at [`KBD_CSS_PRIORITY`].
///
/// The caps wear the colour libadwaita gives a menu accelerator, on
/// purpose, so they follow libadwaita when it changes: the row's
/// foreground at `--dim-opacity` (libadwaita's `popover.menu accelerator`
/// rule, restated here so no app rule can stop it reaching the caps). It
/// sits on the `accelerator` node itself, where libadwaita's rule would
/// apply, so it replaces that rule and the colour is dimmed once. The
/// caps' text, Shift icon and border (a `currentColor` mix) inherit it, so
/// they follow the theme and high-contrast mode. Tooltips and the shortcuts
/// dialog get the same dimmed caps as the menus.
pub(crate) const KBD_CSS: &str = "\
accelerator.kbd { \
    color: color-mix(in srgb, currentColor var(--dim-opacity, 55%), transparent); \
} \
accelerator.kbd .keycap { \
    color: inherit; \
    min-width: 8px; \
    min-height: 14px; \
    padding: 0 3px; \
    border-radius: 3px; \
    border: 1px solid color-mix(in srgb, currentColor 22%, transparent); \
    font-size: 0.75em; \
} \
accelerator.kbd image.keycap { -gtk-icon-size: 9px; padding: 0 2px; }";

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
    /// A row of keycaps for one combo, in [`KeyCombo::display_parts`] order.
    pub struct Kbd(ObjectSubclass<imp::Kbd>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
            gtk4::Orientable;
}

impl Kbd {
    /// The keycaps of `combo`, built once: a rebind needs a new `Kbd`.
    pub(crate) fn new(combo: &KeyCombo) -> Self {
        let kbd: Self = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Horizontal)
            .property("spacing", 2)
            .build();
        kbd.add_css_class("kbd");
        kbd.set_valign(gtk4::Align::Center);
        for part in combo.display_parts() {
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
