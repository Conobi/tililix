//! The first-run Ready page's "Make Tililix my default terminal" checkbox. Ticking writes
//! nothing; the setup acts on it when Start is pressed.

use adw::prelude::*;
use libadwaita as adw;
use tililix_i18n::{gettext, gettext_f};

use super::{env::find_app_info, status as read_status, Env, Status};

/// Widget name of the checkbox, so a test can find it without its translated label.
pub(crate) const CHECK_NAME: &str = "default-terminal-check";

/// The checkbox's subtitle when the offer applies (supported, Tililix not default): who is the
/// default now, then, on a new line, that Ctrl+Alt+T will open Tililix too when it will.
/// `resolve` turns a terminal id into its display name.
fn offer_for_with(status: &Status, resolve: impl Fn(&str) -> Option<String>) -> Option<String> {
    if !status.supported() || status.is_default() {
        return None;
    }
    let current = match status.other_name_with(resolve) {
        Some(name) => gettext_f(
            // Translators: [label] First-run setup › Last step › Default terminal checkbox, dim second line. Starts with the name of the terminal that is the default at this moment, before any change. {name}: that terminal's name, never translated, e.g. `Ptyxis`. Max 50 chars.
            "{name} is currently the default terminal",
            &[("name", &name)],
        ),
        // Translators: [label] First-run setup › Last step › Default terminal checkbox, dim second line. Says the default terminal at this moment, before any change, is another program, whose name could not be found. Max 50 chars.
        None => gettext("Another terminal is currently the default"),
    };
    Some(if status.shortcut_follows {
        // Translators: [label] First-run setup › Last step › Default terminal checkbox, dim third line. Says the Ctrl+Alt+T keyboard shortcut will start Tililix too once Start is pressed with the box ticked. `Ctrl+Alt+T` is the key combination and is not translated. Max 50 chars.
        format!("{current}\n{}", gettext("Ctrl+Alt+T will open Tililix too"))
    } else {
        current
    })
}

/// [`offer_for_with`], resolving ids through the installed applications.
pub(crate) fn offer_for(status: &Status) -> Option<String> {
    offer_for_with(status, |id| {
        find_app_info(id).map(|info| gio::prelude::AppInfoExt::display_name(&info).to_string())
    })
}

/// CSS class of the offer's boxed list, styled by the first-run stylesheet.
pub(crate) const LIST_CLASS: &str = "first-run-inset";
/// Added to the list while the desktop style is dark, so it can be darker than the dialog.
pub(crate) const DARK_CLASS: &str = "first-run-inset-dark";

/// The offer: a boxed list holding one `AdwActionRow` whose prefix is the checkbox, so the
/// whole row toggles it. Hidden and never pre-ticked until [`reveal`] says it applies.
#[derive(Clone)]
pub(crate) struct Offer {
    /// Shown and hidden with the check, so a hidden offer leaves no empty frame.
    pub(crate) list: gtk4::ListBox,
    /// Title: the question; subtitle: who is the default now, set by [`reveal`].
    pub(crate) row: adw::ActionRow,
    /// The check itself; its accessible label is the row's title.
    pub(crate) check: gtk4::CheckButton,
}

impl Offer {
    /// A hidden, unticked offer. The list follows `AdwStyleManager:dark` for as long as it
    /// lives, since GTK 4.16 has no CSS query for the style.
    pub(crate) fn new() -> Self {
        // Translators: [check-label] First-run setup › Last step. Ticked, Start Using Tililix also makes Tililix the system's default terminal. Max 40 chars.
        let title = gettext("Make Tililix my default terminal");
        let check = gtk4::CheckButton::builder()
            .valign(gtk4::Align::Center)
            .active(false)
            .visible(false)
            .build();
        check.set_widget_name(CHECK_NAME);
        check.update_property(&[gtk4::accessible::Property::Label(&title)]);
        let row = adw::ActionRow::builder()
            .title(&title)
            .title_lines(1)
            .subtitle_lines(1)
            .use_markup(false)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list", LIST_CLASS])
            .build();
        list.append(&row);
        check
            .bind_property("visible", &list, "visible")
            .sync_create()
            .build();
        follow_dark_style(&list);
        Self { list, row, check }
    }
}

/// Keeps [`DARK_CLASS`] on `list` in step with the desktop style, until `list` is destroyed.
fn follow_dark_style(list: &gtk4::ListBox) {
    let style = adw::StyleManager::default();
    let sync = |list: &gtk4::ListBox, dark: bool| {
        if dark {
            list.add_css_class(DARK_CLASS);
        } else {
            list.remove_css_class(DARK_CLASS);
        }
    };
    sync(list, style.is_dark());
    let weak = list.downgrade();
    let handler = style.connect_dark_notify(move |style| {
        if let Some(list) = weak.upgrade() {
            sync(&list, style.is_dark());
        }
    });
    let handler = std::cell::RefCell::new(Some(handler));
    list.connect_destroy(move |_| {
        if let Some(handler) = handler.take() {
            adw::StyleManager::default().disconnect(handler);
        }
    });
}

/// Reads the system, then shows the offer with the current default named in `row`'s subtitle,
/// when Tililix can become the default and is not yet; otherwise leaves it hidden. `row` is
/// held weakly, so a dialog closed during the read is not kept alive.
pub(crate) async fn reveal(env: &Env, row: glib::WeakRef<adw::ActionRow>) {
    let read = read_status(env).await;
    let (Some(caption), Some(row)) = (offer_for(&read), row.upgrade()) else {
        return;
    };
    row.set_subtitle_lines(0);
    row.set_subtitle(&caption);
    if let Some(check) = row
        .activatable_widget()
        .and_then(|w| w.downcast::<gtk4::CheckButton>().ok())
    {
        check.update_property(&[gtk4::accessible::Property::Description(&caption)]);
        check.set_visible(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_terminal::{Backend, BackendStatus};

    fn status(backends: Vec<BackendStatus>) -> Status {
        Status {
            backends,
            has_state: false,
            shortcut_follows: false,
        }
    }

    fn xdg(is_tililix: bool) -> BackendStatus {
        BackendStatus {
            backend: Backend::Xdg,
            is_tililix,
            current_id: None,
        }
    }

    fn resolve(id: &str) -> Option<String> {
        (id == "org.gnome.Ptyxis.desktop").then(|| "Ptyxis".to_owned())
    }

    fn named(id: &str) -> BackendStatus {
        BackendStatus {
            current_id: Some(id.to_owned()),
            ..xdg(false)
        }
    }

    #[test]
    fn the_second_line_names_the_current_default() {
        assert_eq!(
            offer_for_with(&status(vec![named("org.gnome.Ptyxis.desktop")]), resolve).as_deref(),
            Some("Ptyxis is currently the default terminal")
        );
    }

    #[test]
    fn the_second_line_falls_back_when_the_name_is_unknown() {
        let other = "Another terminal is currently the default";
        assert_eq!(
            offer_for_with(&status(vec![xdg(false)]), resolve).as_deref(),
            Some(other)
        );
        assert_eq!(
            offer_for_with(&status(vec![named("gone.desktop")]), resolve).as_deref(),
            Some(other)
        );
    }

    #[test]
    fn the_shortcut_line_follows_the_flag() {
        let mut other = status(vec![named("org.gnome.Ptyxis.desktop")]);
        let plain = offer_for_with(&other, resolve).expect("an offer");
        assert!(
            !plain.contains('\n') && !plain.contains("Ctrl+Alt+T"),
            "{plain:?}"
        );
        other.shortcut_follows = true;
        assert_eq!(
            offer_for_with(&other, resolve).as_deref(),
            Some("Ptyxis is currently the default terminal\nCtrl+Alt+T will open Tililix too")
        );
        let unnamed = BackendStatus {
            current_id: None,
            ..xdg(false)
        };
        let mut unknown = status(vec![unnamed]);
        unknown.shortcut_follows = true;
        assert_eq!(
            offer_for_with(&unknown, resolve).as_deref(),
            Some("Another terminal is currently the default\nCtrl+Alt+T will open Tililix too")
        );
    }

    #[test]
    fn no_line_at_all_when_there_is_no_offer_even_if_the_shortcut_follows() {
        let mut ours = status(vec![xdg(true)]);
        ours.shortcut_follows = true;
        assert_eq!(offer_for_with(&ours, resolve), None);
        let mut none = status(Vec::new());
        none.shortcut_follows = true;
        assert_eq!(offer_for_with(&none, resolve), None);
    }

    #[test]
    fn no_offer_when_already_default_or_unsupported() {
        assert_eq!(offer_for_with(&status(vec![xdg(true)]), resolve), None);
        assert_eq!(offer_for_with(&status(Vec::new()), resolve), None);
    }

    #[test]
    fn a_hostile_name_loses_its_controls_in_the_second_line() {
        let hostile = |_: &str| Some("a\u{1b}[31mb\u{202E}c".to_owned());
        let line = offer_for_with(&status(vec![named("x.desktop")]), hostile).expect("an offer");
        assert!(!line.contains(['\u{1b}', '\u{202E}']), "{line:?}");
    }
}
