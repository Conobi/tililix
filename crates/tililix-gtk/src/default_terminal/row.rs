//! The "Default Terminal" action row. A [`RowMode`] picks where it is shown; today only the
//! Preferences mode exists, and the first-run Ready page mode is added by the first-run setup
//! (its match arm in [`row`] is the one place to replace).

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use libadwaita as adw;
use tililix_i18n::gettext;

use super::{make_default, restore, status as read_status, Env, Status};

/// Where a row is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowMode {
    /// The General page of Preferences: always shows the current state and the way back.
    Preferences,
    /// The setup's Ready page. Not built here yet: [`row`] returns an inert hidden row.
    #[allow(dead_code)]
    FirstRun,
}

/// What the row's button does when clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Use,
    RestorePrevious,
    RestoreDefault,
}

/// What the row shows for one [`Status`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Presentation {
    visible: bool,
    subtitle: String,
    action: Action,
}

/// The Preferences row: hidden when unsupported; the display name as subtitle; "Use Tililix"
/// until Tililix is the default, then the restore that matches whether a state file exists.
fn preferences_presentation(status: &Status) -> Presentation {
    Presentation {
        visible: status.supported(),
        subtitle: status.display_name(),
        action: match (status.is_default(), status.has_state) {
            (false, _) => Action::Use,
            (true, true) => Action::RestorePrevious,
            (true, false) => Action::RestoreDefault,
        },
    }
}

fn action_label(action: Action) -> String {
    match action {
        // Translators: [button-label] Preferences › General › Default Terminal. Makes Tililix the system's default terminal. Max 25 chars.
        Action::Use => gettext("Use Tililix"),
        // Translators: [button-label] Preferences › General › Default Terminal. Puts back the terminal that was the default before Tililix. Max 25 chars.
        Action::RestorePrevious => gettext("Restore Previous"),
        // Translators: [button-label] Preferences › General › Default Terminal. Removes Tililix as the default so the system's own default applies again. Max 25 chars.
        Action::RestoreDefault => gettext("Restore Default"),
    }
}

/// Drives one row. It holds the widgets weakly and the widgets' click handler holds it, so
/// there is no reference cycle and a row whose dialog closed mid-read is simply dropped.
struct Controller {
    env: Rc<Env>,
    toast: Rc<dyn Fn(adw::Toast)>,
    row: glib::WeakRef<adw::ActionRow>,
    button: glib::WeakRef<gtk4::Button>,
    action: Cell<Action>,
}

impl Controller {
    /// Reads the system's state and shows it. The row stays hidden until the first read ends.
    fn refresh(self: &Rc<Self>) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let current = read_status(&this.env).await;
            this.show(&current);
        });
    }

    fn show(&self, current: &Status) {
        let (Some(row), Some(button)) = (self.row.upgrade(), self.button.upgrade()) else {
            return;
        };
        let presentation = preferences_presentation(current);
        row.set_subtitle(&presentation.subtitle);
        button.set_label(&action_label(presentation.action));
        button.set_sensitive(true);
        row.set_visible(presentation.visible);
        self.action.set(presentation.action);
    }

    /// Runs the button's action outside any draft; the button is off while it runs, a failure
    /// becomes a toast, and the state is read again either way.
    fn click(self: &Rc<Self>) {
        let Some(button) = self.button.upgrade() else {
            return;
        };
        button.set_sensitive(false);
        let this = Rc::clone(self);
        let action = self.action.get();
        glib::spawn_future_local(async move {
            let outcome = match action {
                Action::Use => make_default(&this.env).await,
                Action::RestorePrevious | Action::RestoreDefault => restore(&this.env).await,
            };
            if let Err(error) = outcome {
                log::warn!("default terminal: {error:?}");
                (this.toast)(
                    adw::Toast::builder()
                        .title(error.message())
                        .use_markup(false)
                        .priority(adw::ToastPriority::High)
                        .build(),
                );
            }
            this.refresh();
        });
    }
}

/// The "Default Terminal" row for `mode`, hidden until the system's state is read and while
/// unsupported. Clicks are immediate actions; failures go to `toast`.
pub(crate) fn row(mode: RowMode, env: Rc<Env>, toast: Rc<dyn Fn(adw::Toast)>) -> adw::ActionRow {
    match mode {
        RowMode::Preferences => preferences_row(env, toast),
        RowMode::FirstRun => adw::ActionRow::builder().visible(false).build(),
    }
}

fn preferences_row(env: Rc<Env>, toast: Rc<dyn Fn(adw::Toast)>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        // Translators: [row-title] Preferences › General › Default Terminal. Names the terminal that other programs open. Max 30 chars.
        .title(gettext("Default Terminal"))
        .use_markup(false)
        .visible(false)
        .build();
    let button = gtk4::Button::builder()
        .label(action_label(Action::Use))
        .valign(gtk4::Align::Center)
        .build();
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));

    let controller = Rc::new(Controller {
        env,
        toast,
        row: row.downgrade(),
        button: button.downgrade(),
        action: Cell::new(Action::Use),
    });
    {
        let controller = Rc::clone(&controller);
        button.connect_clicked(move |_| controller.click());
    }
    controller.refresh();
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_terminal::{Backend, BackendStatus};

    fn status(is_tililix: bool, has_state: bool) -> Status {
        Status {
            backends: vec![BackendStatus {
                backend: Backend::Xdg,
                is_tililix,
                current_id: None,
            }],
            has_state,
        }
    }

    #[test]
    fn the_preferences_row_offers_use_or_the_right_restore() {
        let not_default = preferences_presentation(&status(false, false));
        assert_eq!(
            not_default,
            Presentation {
                visible: true,
                subtitle: "Another terminal".into(),
                action: Action::Use
            }
        );
        let ours_with_state = preferences_presentation(&status(true, true));
        assert_eq!(ours_with_state.action, Action::RestorePrevious);
        assert_eq!(ours_with_state.subtitle, "Tililix");
        let ours_chosen_elsewhere = preferences_presentation(&status(true, false));
        assert_eq!(ours_chosen_elsewhere.action, Action::RestoreDefault);
    }

    #[test]
    fn an_unsupported_desktop_hides_the_row() {
        let none = Status {
            backends: Vec::new(),
            has_state: false,
        };
        assert!(!preferences_presentation(&none).visible);
    }

    #[test]
    fn the_button_labels_are_the_documented_strings() {
        assert_eq!(action_label(Action::Use), "Use Tililix");
        assert_eq!(action_label(Action::RestorePrevious), "Restore Previous");
        assert_eq!(action_label(Action::RestoreDefault), "Restore Default");
    }
}
