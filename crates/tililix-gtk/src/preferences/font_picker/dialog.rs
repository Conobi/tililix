//! The picker: a search entry and the Monospace switch over the font list, the preview, the
//! Weight and Bold weight drop-downs, Cancel and Select, in a dialog. Embedded in a page of
//! its own, the same search entry, list, preview and Weight row go without the dialog or the
//! buttons, and every pick is handed on at once.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_i18n::{gettext, pgettext};
use tililix_render::font::weight::{style_word_weight, FaceWeights};

use super::super::FontChoice;
use super::filter::FilterState;
use super::preview::FontPreview;
use super::rows::{self, PickerRow, RowKey};
use super::weights::{opening_weights, weights_for, Opening, WeightRow};
use super::{CatalogSource, Listing};
use crate::font_request::FontRequest;
use crate::subscribers::Subscription;

/// Runs once, on Select, with what the picker stores.
type Done = Box<dyn FnOnce(FontChoice)>;

/// Where the picker lives, and the colours its preview draws in.
#[derive(Clone, Copy)]
enum Mode<'a> {
    /// Its own dialog, with Cancel and Select.
    Dialog(&'a tililix_core::ColorScheme),
    /// A page of its own: the preview at most `preview_height` logical px, no buttons.
    Embedded {
        scheme: &'a tililix_core::ColorScheme,
        preview_height: i32,
    },
}

/// Who gets the picker's choice.
enum Answer {
    /// The dialog's Select, once.
    OnSelect(RefCell<Option<Done>>),
    /// An embedded picker: every pick (row, weight, Return), at once.
    Live(Box<dyn Fn(FontChoice)>),
}

/// The selected row and the weights Select would store with it.
struct Shown {
    key: RowKey,
    weights: (u16, u16),
}

/// The preview's tallest height, logical px: a large font scrolls inside it, so the list and
/// the weight rows keep their room in the dialog.
const PREVIEW_MAX_HEIGHT: i32 = 260;

/// The dialog's content size, logical px, when the window has room (a dialog is never
/// larger than its parent).
const DIALOG_WIDTH: i32 = 560;
const DIALOG_HEIGHT: i32 = 680;

/// The list's smallest height, logical px: a few rows stay visible however tall the
/// preview grows.
const LIST_MIN_HEIGHT: i32 = 160;

/// One open picker. In a dialog, the dialog holds the only strong reference, in its `closed`
/// handler; the picker holds the dialog weakly, so the picker goes on `closed` or, when the
/// host window is destroyed with the dialog open (no `closed` then), with the dialog itself.
/// Embedded, the caller holds it ([`super::FontBrowser`]) and `dialog` stays empty. Every
/// signal handler holds the picker weakly.
pub(super) struct Picker {
    dialog: glib::WeakRef<adw::Dialog>,
    search: gtk4::SearchEntry,
    /// Up and Down on the search entry, after the entry (an input method may use them).
    search_keys: gtk4::EventControllerKey,
    monospace: gtk4::ToggleButton,
    store: gio::ListStore,
    filter: gtk4::CustomFilter,
    filter_state: Rc<RefCell<FilterState>>,
    filtered: gtk4::FilterListModel,
    selection: gtk4::SingleSelection,
    list: gtk4::ListView,
    weight: WeightRow,
    bold_weight: WeightRow,
    /// The preview: always in a dialog; embedded, when the page asked for one.
    preview: Option<FontPreview>,
    /// The size the preview draws at instead of the opening profile's, once the page's own
    /// Size control changed it ([`Self::set_preview_size`]).
    size: Cell<Option<f64>>,
    /// The preview's parent, height-capped at `PREVIEW_MAX_HEIGHT`.
    preview_scroller: Option<gtk4::ScrolledWindow>,
    /// Cancel and Select, in a dialog only.
    buttons: Option<(gtk4::Button, gtk4::Button)>,
    profile: tililix_core::Profile,
    source: CatalogSource,
    opening: Opening,
    shown: RefCell<Shown>,
    /// Set while rows are filled or rebuilt: those selection moves are not the user's.
    quiet: Cell<bool>,
    answer: Answer,
    /// The choice a live answer last got (first, the opening one, which is not sent): a
    /// catalogue refresh that keeps it sends nothing.
    told: RefCell<Option<FontChoice>>,
    /// The catalogue subscription; dropping the picker stops it.
    subscription: RefCell<Option<Subscription>>,
}

impl Picker {
    /// Builds the picker for the draft `profile`, previewed in `scheme`, and presents it over
    /// `parent`. `done` runs once, on Select; Cancel and Escape close without it. The dialog
    /// owns the picker: the returned reference is weak, so no caller can keep it past its
    /// dialog.
    pub(super) fn open(
        parent: &gtk4::Widget,
        profile: &tililix_core::Profile,
        scheme: &tililix_core::ColorScheme,
        source: CatalogSource,
        done: Box<dyn FnOnce(FontChoice)>,
    ) -> Weak<Self> {
        let (rows, opening) = Self::opening(profile, source);
        let mut dialog = None;
        let picker = Rc::new_cyclic(|weak| {
            let (picker, built) = Self::build(
                weak,
                profile,
                Mode::Dialog(scheme),
                source,
                opening,
                Answer::OnSelect(RefCell::new(Some(done))),
            );
            dialog = Some(built.downcast::<adw::Dialog>().expect("a dialog picker"));
            picker
        });
        let dialog = dialog.expect("build returns the dialog");
        picker.fill(rows);
        // The dialog keeps the picker alive while it is shown; closing releases it, and with
        // it the preview's font system, once the dialog is off screen (`closed` comes while
        // it is still mapped). Without a `closed` (the window went first), the handlers and
        // their reference go when the dialog is finalised.
        let keep = Rc::new(RefCell::new(Some(Rc::clone(&picker))));
        dialog.connect_closed(move |dialog| {
            if !dialog.is_mapped() {
                keep.borrow_mut().take();
                return;
            }
            let keep = Rc::clone(&keep);
            dialog.connect_unmap(move |_| {
                keep.borrow_mut().take();
            });
        });
        dialog.present(Some(parent));
        picker.scroll_to_selected();
        Rc::downgrade(&picker)
    }

    /// The search entry, the list (scrolling inside `list_height` logical px) and the preview
    /// (in `scheme`'s colours, at most `preview_height` logical px) for the draft `profile`,
    /// outside any dialog; the caller places the Weight row ([`Self::weight_row`]). Each pick
    /// goes to `changed` at once; the draft's own font, selected on opening, is not sent. The
    /// caller keeps the picker.
    pub(super) fn embed(
        profile: &tililix_core::Profile,
        scheme: &tililix_core::ColorScheme,
        source: CatalogSource,
        (list_height, preview_height): (i32, i32),
        changed: Box<dyn Fn(FontChoice)>,
    ) -> (Rc<Self>, gtk4::Box) {
        let (rows, opening) = Self::opening(profile, source);
        let mut content = None;
        let picker = Rc::new_cyclic(|weak| {
            let (picker, built) = Self::build(
                weak,
                profile,
                Mode::Embedded {
                    scheme,
                    preview_height,
                },
                source,
                opening,
                Answer::Live(changed),
            );
            content = Some(built.downcast::<gtk4::Box>().expect("an embedded picker"));
            picker
        });
        let content = content.expect("build returns the content");
        if let Some(scroller) = picker.list.parent().and_downcast::<gtk4::ScrolledWindow>() {
            scroller.set_vexpand(false);
            scroller.set_min_content_height(list_height);
            scroller.set_max_content_height(list_height);
        }
        picker.fill(rows);
        picker.scroll_to_selected();
        (picker, content)
    }

    /// The rows for `profile`'s family and what the picker opens on: the row it resolves to
    /// and the weights to show with it.
    fn opening(
        profile: &tililix_core::Profile,
        source: CatalogSource,
    ) -> (Vec<PickerRow>, Opening) {
        let Listing { entries, current } = (source.listing)(&profile.font_family);
        let (rows, key) = rows::build_rows(&entries, current, &profile.font_family);
        let weights = rows.iter().find(|row| row.key() == key).map_or_else(
            || {
                let w = FaceWeights::resolve(
                    &profile.font_family,
                    profile.font_weight,
                    profile.font_bold_weight,
                );
                (w.normal, w.bold)
            },
            |row| {
                opening_weights(
                    row,
                    &profile.font_family,
                    profile.font_weight,
                    profile.font_bold_weight,
                )
            },
        );
        (rows, Opening { key, weights })
    }

    /// Lists `rows`, selects the opening row and subscribes to catalogue changes. A live
    /// answer is not sent the opening choice.
    fn fill(self: &Rc<Self>, rows: Vec<PickerRow>) {
        self.quiet.set(true);
        let objects: Vec<glib::BoxedAnyObject> =
            rows.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.extend_from_slice(&objects);
        self.select_key(&self.opening.key);
        self.quiet.set(false);
        *self.told.borrow_mut() = self.choice();
        self.on_selection();
        let weak = Rc::downgrade(self);
        let subscription = (self.source.subscribe)(Box::new(move || {
            if let Some(picker) = weak.upgrade() {
                picker.refresh();
            }
        }));
        *self.subscription.borrow_mut() = Some(subscription);
    }

    /// The picker and its root: in [`Mode::Dialog`] the dialog, which the caller must keep
    /// until it is presented (the picker holds it weakly); embedded, the content box. Every
    /// signal handler holds `weak`.
    fn build(
        weak: &Weak<Self>,
        profile: &tililix_core::Profile,
        mode: Mode<'_>,
        source: CatalogSource,
        opening: Opening,
        answer: Answer,
    ) -> (Self, gtk4::Widget) {
        // Translators: [placeholder] Font dialog and First-run setup › Font step › Search field. Shown in the empty field; also read by screen readers as its name. Max 30 chars.
        let search_label = gettext("Search fonts");
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(search_label.as_str())
            .search_delay(0)
            .hexpand(true)
            .build();
        search.update_property(&[gtk4::accessible::Property::Label(&search_label)]);
        let monospace = gtk4::ToggleButton::builder()
            // Translators: [button] Font dialog and First-run setup › Font step. A toggle that lists only fonts whose letters all have the same width. Max 15 chars.
            .label(gettext("Monospace"))
            .active(true)
            .build();
        let filters = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        filters.append(&search);
        filters.append(&monospace);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let filter_state = Rc::new(RefCell::new(FilterState::new(opening.key.clone())));
        let filter = {
            let state = Rc::clone(&filter_state);
            gtk4::CustomFilter::new(move |object| {
                rows::with_row(object, |row| state.borrow().accepts(row)).unwrap_or(false)
            })
        };
        let filtered = gtk4::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selection = gtk4::SingleSelection::new(Some(filtered.clone()));
        let list = gtk4::ListView::new(Some(selection.clone()), Some(rows::factory()));
        list.add_css_class("navigation-sidebar");
        // Translators: [a11y-name] Font dialog and First-run setup › Font step › Font list. Read by screen readers. Max 20 chars.
        list.update_property(&[gtk4::accessible::Property::Label(&gettext("Fonts"))]);
        let scroller = gtk4::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_height(LIST_MIN_HEIGHT)
            .vexpand(true)
            .build();
        let list_frame = gtk4::Frame::new(None);
        list_frame.set_child(Some(&scroller));

        let weight = {
            let weak = weak.clone();
            // Translators: [row-title] Font dialog and First-run setup › Font step. Picks how thick the font's normal text is. Max 25 chars.
            WeightRow::new(&gettext("Weight"), move |w| {
                if let Some(picker) = weak.upgrade() {
                    picker.on_weight(false, w);
                }
            })
        };
        let bold_weight = {
            let weak = weak.clone();
            // Translators: [row-title] Font dialog. Picks how thick the font's bold text is. Max 25 chars.
            WeightRow::new(&gettext("Bold weight"), move |w| {
                if let Some(picker) = weak.upgrade() {
                    picker.on_weight(true, w);
                }
            })
        };
        let weights = gtk4::ListBox::new();
        weights.add_css_class("boxed-list");
        weights.set_selection_mode(gtk4::SelectionMode::None);

        let spacing = match mode {
            Mode::Dialog(_) => 12,
            // A page of its own has less height to spare.
            Mode::Embedded { .. } => 8,
        };
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, spacing);
        content.append(&filters);
        content.append(&list_frame);
        let (root, dialog, preview, preview_scroller, buttons) = match mode {
            Mode::Embedded {
                scheme,
                preview_height,
            } => {
                let preview = FontPreview::new(scheme);
                let preview_scroller = gtk4::ScrolledWindow::builder()
                    .child(preview.widget())
                    .hscrollbar_policy(gtk4::PolicyType::Never)
                    .vscrollbar_policy(gtk4::PolicyType::External)
                    .min_content_height(preview_height)
                    .max_content_height(preview_height)
                    .build();
                let preview_frame = gtk4::Frame::new(None);
                preview_frame.set_overflow(gtk4::Overflow::Hidden);
                preview_frame.set_child(Some(&preview_scroller));
                content.append(&preview_frame);
                (
                    content.clone().upcast::<gtk4::Widget>(),
                    None,
                    Some(preview),
                    Some(preview_scroller),
                    None,
                )
            }
            Mode::Dialog(scheme) => {
                let dialog = adw::Dialog::builder()
                    // Translators: [window-title] Font dialog. Picks a profile's font, opened from Preferences › Profile › Font. Max 30 chars.
                    .title(pgettext("font-dialog", "Font"))
                    .content_width(DIALOG_WIDTH)
                    .content_height(DIALOG_HEIGHT)
                    .build();
                // Translators: [dialog-response] Font dialog › Header bar. Closes the dialog and keeps the font. Max 20 chars.
                let cancel = gtk4::Button::with_label(&gettext("Cancel"));
                // Translators: [button] Font dialog › Header bar. Uses the selected font for the profile. Max 20 chars.
                let select = gtk4::Button::with_label(&gettext("Select"));
                select.add_css_class("suggested-action");
                let header = adw::HeaderBar::new();
                header.set_show_start_title_buttons(false);
                header.set_show_end_title_buttons(false);
                header.pack_start(&cancel);
                header.pack_end(&select);

                let preview = FontPreview::new(scheme);
                let preview_scroller = gtk4::ScrolledWindow::builder()
                    .child(preview.widget())
                    .hscrollbar_policy(gtk4::PolicyType::Never)
                    .propagate_natural_height(true)
                    .max_content_height(PREVIEW_MAX_HEIGHT)
                    .build();
                let preview_frame = gtk4::Frame::new(None);
                preview_frame.set_overflow(gtk4::Overflow::Hidden);
                preview_frame.set_child(Some(&preview_scroller));
                weights.append(weight.row());
                weights.append(bold_weight.row());

                content.set_margin_top(6);
                content.set_margin_bottom(12);
                content.set_margin_start(12);
                content.set_margin_end(12);
                content.append(&preview_frame);
                content.append(&weights);
                let toolbar = adw::ToolbarView::new();
                toolbar.add_top_bar(&header);
                toolbar.set_content(Some(&content));
                dialog.set_child(Some(&toolbar));
                dialog.set_default_widget(Some(&select));
                dialog.set_focus(Some(&search));
                search.set_key_capture_widget(Some(&dialog));
                (
                    dialog.clone().upcast(),
                    Some(dialog),
                    Some(preview),
                    Some(preview_scroller),
                    Some((cancel, select)),
                )
            }
        };
        let search_keys = gtk4::EventControllerKey::new();
        search_keys.set_propagation_phase(gtk4::PropagationPhase::Bubble);
        search.add_controller(search_keys.clone());

        let picker = Self {
            dialog: dialog.as_ref().map(|d| d.downgrade()).unwrap_or_default(),
            search,
            search_keys,
            monospace,
            store,
            filter,
            filter_state,
            filtered,
            selection,
            list,
            weight,
            bold_weight,
            preview,
            size: Cell::new(None),
            preview_scroller,
            buttons,
            profile: profile.clone(),
            source,
            shown: RefCell::new(Shown {
                key: opening.key.clone(),
                weights: opening.weights,
            }),
            opening,
            quiet: Cell::new(false),
            answer,
            told: RefCell::new(None),
            subscription: RefCell::new(None),
        };
        picker.connect(weak);
        (picker, root)
    }

    /// Wires buttons, selection, search entry (Return selects, Escape cancels, Up/Down move
    /// the selection), the Monospace switch and list activation to the picker through `weak`.
    fn connect(&self, weak: &Weak<Self>) {
        let on = |f: fn(&Self)| {
            let weak = weak.clone();
            move || {
                if let Some(picker) = weak.upgrade() {
                    f(&picker);
                }
            }
        };
        if let Some((cancel_button, select_button)) = &self.buttons {
            let cancel = on(Self::cancel);
            cancel_button.connect_clicked(move |_| cancel());
            let select = on(Self::select);
            select_button.connect_clicked(move |_| select());
        }
        let moved = on(Self::on_selection);
        self.selection
            .connect_selected_item_notify(move |_| moved());
        let typed = on(Self::on_filter_input);
        self.search.connect_search_changed(move |_| typed());
        let monospace = on(Self::on_filter_input);
        self.monospace.connect_toggled(move |_| monospace());
        let activate = on(Self::select);
        self.search.connect_activate(move |_| activate());
        let stop = on(Self::cancel);
        self.search.connect_stop_search(move |_| stop());
        let activate_row = on(Self::select);
        self.list.connect_activate(move |_, _| activate_row());
        let keys = weak.clone();
        self.search_keys.connect_key_pressed(move |_, key, _, _| {
            let down = match key {
                gdk4::Key::Down | gdk4::Key::KP_Down => true,
                gdk4::Key::Up | gdk4::Key::KP_Up => false,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(picker) = keys.upgrade() {
                picker.step(down);
            }
            glib::Propagation::Stop
        });
    }

    /// The selection moved: weights per `weights_for` (defaults only on a move to another
    /// row), drop-downs refilled for the row, Select enabled, preview asked for, a live answer
    /// told. Nothing selected (an empty list): Select off.
    fn on_selection(&self) {
        if self.quiet.get() {
            return;
        }
        let selected = self.selected_row();
        if let Some((_, select)) = &self.buttons {
            select.set_sensitive(selected.is_some());
        }
        let Some(row) = selected else {
            return;
        };
        let weights = {
            let mut shown = self.shown.borrow_mut();
            let weights = weights_for(&self.opening, &shown.key, shown.weights, &row);
            *shown = Shown {
                key: row.key(),
                weights,
            };
            weights
        };
        let base = row.weights();
        self.weight.fill(base.clone(), weights.0);
        self.bold_weight.fill(base, weights.1);
        self.request_preview(&row);
        self.tell();
    }

    /// The user picked a weight in one of the drop-downs.
    fn on_weight(&self, bold: bool, weight: u16) {
        {
            let mut shown = self.shown.borrow_mut();
            if bold {
                shown.weights.1 = weight;
            } else {
                shown.weights.0 = weight;
            }
        }
        if let Some(row) = self.selected_row() {
            self.request_preview(&row);
        }
        self.tell();
    }

    /// The search text or the Monospace switch changed: the filter reads them again. A selected row the
    /// filter now hides gives the selection to a neighbour (a move like any other).
    fn on_filter_input(&self) {
        {
            let mut state = self.filter_state.borrow_mut();
            state.query = self.search.text().to_string();
            state.monospace = self.monospace.is_active();
        }
        self.filter.changed(gtk4::FilterChange::Different);
    }

    /// Asks the preview for `row` at the shown weights and the draft profile's size, feature
    /// switches and ligatures.
    fn request_preview(&self, row: &PickerRow) {
        let Some(preview) = &self.preview else {
            return;
        };
        let (weight, bold_weight) = self.shown.borrow().weights;
        let mut profile = self.profile.clone();
        if let Some(points) = self.size.get() {
            profile.font_size = points;
        }
        preview.set_request(FontRequest {
            family: row.family(),
            weight: Some(weight),
            bold_weight: Some(bold_weight),
            ..FontRequest::from_profile(&profile)
        });
    }

    /// The page's Size control changed: the preview draws at `points` from now on.
    pub(super) fn set_preview_size(&self, points: f64) {
        self.size.set(Some(points));
        if let Some(row) = self.selected_row() {
            self.request_preview(&row);
        }
    }

    /// The selected row, if a row is selected.
    fn selected_row(&self) -> Option<PickerRow> {
        self.selection
            .selected_item()
            .as_ref()
            .and_then(rows::row_of)
    }

    /// Selects the listed row with `key`; nothing when the filter hides it or it is gone.
    fn select_key(&self, key: &RowKey) {
        let found = (0..self.filtered.n_items()).find(|&i| {
            self.filtered
                .item(i)
                .as_ref()
                .and_then(|object| rows::with_row(object, PickerRow::key))
                .as_ref()
                == Some(key)
        });
        if let Some(position) = found {
            self.selection.set_selected(position);
        }
    }

    /// Brings the selected row into view.
    fn scroll_to_selected(&self) {
        let position = self.selection.selected();
        if position != gtk4::INVALID_LIST_POSITION {
            self.list
                .scroll_to(position, gtk4::ListScrollFlags::NONE, None);
        }
    }

    /// Up or Down from the search entry: moves the selection one listed row and keeps it in
    /// view; the focus stays in the entry.
    fn step(&self, down: bool) {
        if let Some(position) = stepped(self.selection.selected(), self.filtered.n_items(), down) {
            self.selection.set_selected(position);
            self.list
                .scroll_to(position, gtk4::ListScrollFlags::NONE, None);
        }
    }

    /// What the selected row stores: its family (the one reaching the normal weight's face)
    /// and both weights. A default weight (400, bold 700) is left unset, as the config writes
    /// defaults, unless the family's style word would change it. `None` with no selection.
    fn choice(&self) -> Option<FontChoice> {
        let row = self.selected_row()?;
        let (weight, bold_weight) = self.shown.borrow().weights;
        let family = row.select_family(weight);
        let explicit = style_word_weight(&family).is_some();
        Some(FontChoice {
            weight: (explicit || weight != tililix_core::DEFAULT_FONT_WEIGHT).then_some(weight),
            bold_weight: (explicit || bold_weight != tililix_core::DEFAULT_BOLD_WEIGHT)
                .then_some(bold_weight),
            family,
        })
    }

    /// The Weight drop-down; an embedded picker's caller places it.
    pub(super) fn weight_row(&self) -> &adw::ComboRow {
        self.weight.row()
    }

    /// A live answer gets [`Self::choice`] when it differs from the last one it got.
    fn tell(&self) {
        let Answer::Live(changed) = &self.answer else {
            return;
        };
        let Some(choice) = self.choice() else {
            return;
        };
        if self.told.borrow().as_ref() == Some(&choice) {
            return;
        }
        *self.told.borrow_mut() = Some(choice.clone());
        changed(choice);
    }

    /// Select (or Return, or a row's activation): a dialog hands [`Self::choice`] to `done`
    /// (once), then closes; an embedded picker tells its live answer.
    fn select(&self) {
        let Answer::OnSelect(done) = &self.answer else {
            self.tell();
            return;
        };
        let Some(choice) = self.choice() else {
            return;
        };
        let done = done.borrow_mut().take();
        if let Some(done) = done {
            done(choice);
        }
        self.close();
    }

    /// Closes without touching the draft.
    fn cancel(&self) {
        self.close();
    }

    /// Closes the dialog, if it is still there.
    fn close(&self) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.close();
        }
    }

    /// New catalogue data (background monospace results, fonts installed or removed). The
    /// same rows in the same order: only the rows whose data changed are replaced and the
    /// list refiltered, so the scroll position stays, and the drop-downs are refilled from
    /// the new data with the shown weights. Otherwise the rows are rebuilt. Either way the
    /// selected row is found again by its key.
    fn refresh(&self) {
        let family = &self.profile.font_family;
        let Listing { entries, current } = (self.source.listing)(family);
        let (rows, key) = rows::build_rows(&entries, current, family);
        self.filter_state.borrow_mut().keep = key;
        let n = self.store.n_items();
        let same = usize::try_from(n).is_ok_and(|n| n == rows.len())
            && rows.iter().zip(0..n).all(|(row, i)| {
                self.store
                    .item(i)
                    .as_ref()
                    .and_then(|object| rows::with_row(object, PickerRow::key))
                    == Some(row.key())
            });
        let selected = self.shown.borrow().key.clone();
        if same {
            // A changed row gets a new item: the list rebinds only items it has not seen.
            self.quiet.set(true);
            for (row, i) in rows.into_iter().zip(0..n) {
                let changed = self
                    .store
                    .item(i)
                    .as_ref()
                    .and_then(|object| rows::with_row(object, |old| *old != row))
                    .unwrap_or(true);
                if changed {
                    self.store.splice(i, 1, &[glib::BoxedAnyObject::new(row)]);
                }
            }
            self.filter.changed(gtk4::FilterChange::Different);
            self.select_key(&selected);
            self.quiet.set(false);
            self.on_selection();
            return;
        }
        self.quiet.set(true);
        let objects: Vec<glib::BoxedAnyObject> =
            rows.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, n, &objects);
        self.select_key(&selected);
        self.quiet.set(false);
        self.on_selection();
    }
}

impl Drop for Picker {
    /// Takes the preview out of the dialog. The closed dialog is still referenced while its
    /// window lives (not by the picker), and so would be the preview's surface: its presenter
    /// deletes the private font system's atlases only once the surface goes.
    /// `font_picker_lives_as_long_as_its_dialog_and_frees_the_preview` fails without this.
    fn drop(&mut self) {
        if let Some(scroller) = &self.preview_scroller {
            scroller.set_child(gtk4::Widget::NONE);
        }
    }
}

/// The row Up (`down` false) or Down moves to among `n_items` listed rows, stopping at both
/// ends; the first row when nothing is selected; None on an empty list.
fn stepped(selected: u32, n_items: u32, down: bool) -> Option<u32> {
    if n_items == 0 {
        return None;
    }
    if selected >= n_items {
        return Some(0);
    }
    Some(if down {
        (selected + 1).min(n_items - 1)
    } else {
        selected.saturating_sub(1)
    })
}

#[cfg(test)]
impl Picker {
    pub(super) fn dialog(&self) -> adw::Dialog {
        self.dialog.upgrade().expect("the dialog is open")
    }

    /// Titles of the listed rows, in order.
    pub(super) fn listed(&self) -> Vec<String> {
        (0..self.filtered.n_items())
            .filter_map(|i| self.filtered.item(i))
            .filter_map(|object| rows::with_row(&object, PickerRow::title))
            .collect()
    }

    pub(super) fn selected_title(&self) -> Option<String> {
        self.selected_row().map(|row| row.title())
    }

    /// Selects the listed row titled `title`, as a click does.
    pub(super) fn select_title(&self, title: &str) {
        let position = self
            .listed()
            .iter()
            .position(|t| t == title)
            .unwrap_or_else(|| panic!("{title} is not listed"));
        self.selection
            .set_selected(u32::try_from(position).expect("a list position"));
    }

    pub(super) fn bold_weight_row(&self) -> &adw::ComboRow {
        self.bold_weight.row()
    }

    pub(super) fn preview(&self) -> &FontPreview {
        self.preview.as_ref().expect("a dialog picker")
    }

    pub(super) fn search(&self) -> &gtk4::SearchEntry {
        &self.search
    }

    pub(super) fn select_button(&self) -> &gtk4::Button {
        &self.buttons.as_ref().expect("a dialog picker").1
    }

    pub(super) fn cancel_button(&self) -> &gtk4::Button {
        &self.buttons.as_ref().expect("a dialog picker").0
    }

    pub(super) fn vadjustment(&self) -> gtk4::Adjustment {
        self.list
            .vadjustment()
            .expect("the scrolled window gives the list one")
    }

    pub(super) fn set_monospace(&self, on: bool) {
        self.monospace.set_active(on);
    }

    /// The list's allocated height.
    pub(super) fn list_height(&self) -> i32 {
        self.list.height()
    }

    /// Sends `key` to the search entry's key controller; whether the picker took it.
    pub(super) fn press(&self, key: gdk4::Key) -> bool {
        use glib::translate::IntoGlib;
        self.search_keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key.into_glib(), &0u32, &gdk4::ModifierType::empty()],
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;
    use crate::preferences::font_picker::testing::{
        labels, profile, scheme, selected_label, window,
    };
    use crate::presenter::test_support::pump_until;

    /// Opens a picker over `window` and waits until its preview drew. The returned `Rc` keeps
    /// the picker past its dialog, which no production caller can do.
    fn open(
        window: &adw::Window,
        profile: &tililix_core::Profile,
        source: CatalogSource,
        done: Done,
    ) -> Rc<Picker> {
        let picker = Picker::open(window.upcast_ref(), profile, &scheme(), source, done)
            .upgrade()
            .expect("the dialog holds the picker");
        assert!(
            pump_until(Duration::from_secs(5), || picker
                .preview()
                .counters()
                .renders
                > 0),
            "the preview never drew"
        );
        picker
    }

    /// Pumps until `picker` lists `want`; returns what it lists then.
    fn listed_soon(picker: &Picker, want: &[&str]) -> Vec<String> {
        pump_until(Duration::from_secs(2), || picker.listed() == want);
        picker.listed()
    }

    /// Pumps until `widget`'s window has laid out and drawn two more frames.
    fn settle(widget: &impl IsA<gtk4::Widget>) {
        let clock = widget.frame_clock().expect("a realised widget");
        let start = clock.frame_counter();
        let done = pump_until(Duration::from_secs(5), || {
            clock.request_phase(gdk4::FrameClockPhase::LAYOUT);
            clock.frame_counter() >= start + 2
        });
        assert!(done, "no frame was drawn");
    }

    /// Selects the listed row titled `title` and pumps until the preview applied the new
    /// request and drew it, as between two key presses.
    fn browse_to(picker: &Picker, title: &str) {
        let (applies, renders) = (
            picker.preview().applies(),
            picker.preview().counters().renders,
        );
        picker.select_title(title);
        assert!(
            pump_until(Duration::from_secs(5), || picker.preview().applies()
                > applies
                && picker.preview().counters().renders > renders),
            "the preview did not draw {title}"
        );
    }

    /// Where `recorder` stores the choice.
    type Chosen = Rc<RefCell<Option<FontChoice>>>;

    /// A `done` that records its choice.
    fn recorder() -> (Chosen, Done) {
        let chosen = Rc::new(RefCell::new(None));
        let sink = Rc::clone(&chosen);
        (
            chosen,
            Box::new(move |choice| *sink.borrow_mut() = Some(choice)),
        )
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_lists_the_catalogue"]
    fn font_picker_lists_the_catalogue_and_selects_the_stored_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let mut stored = profile("Fira Code");
        stored.font_weight = Some(550);
        let (chosen, done) = recorder();
        let picker = open(&window, &stored, CatalogSource::live(), done);
        assert_eq!(window.visible_dialog(), Some(picker.dialog()));
        assert_eq!(picker.dialog().title(), "Font");
        assert_eq!(
            picker.listed(),
            [
                "System monospace font",
                "Cascadia Code",
                "Fira Code",
                "Fira Mono"
            ],
            "monospace fonts by collation, the emoji font left out"
        );
        assert_eq!(picker.selected_title().as_deref(), Some("Fira Code"));
        assert_eq!(labels(picker.weight_row()), ["Regular", "550", "Bold"]);
        assert_eq!(selected_label(picker.weight_row()).as_deref(), Some("550"));
        assert_eq!(
            selected_label(picker.bold_weight_row()).as_deref(),
            Some("Bold")
        );
        assert!(picker.select_button().is_sensitive());

        picker.select_button().emit_clicked();
        assert_eq!(
            *chosen.borrow(),
            Some(FontChoice {
                family: "Fira Code".into(),
                weight: Some(550),
                bold_weight: None,
            }),
            "a weight no face has survives opening and Select; the default bold is not written"
        );
        assert!(
            pump_until(Duration::from_secs(2), || window.visible_dialog().is_none()),
            "Select closes"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_shows_an_uninstalled"]
    fn font_picker_shows_an_uninstalled_family_as_its_own_row() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (chosen, done) = recorder();
        let picker = open(&window, &profile("Gone Sans"), CatalogSource::live(), done);
        assert_eq!(picker.listed()[1], "Gone Sans (not installed)");
        assert_eq!(
            picker.selected_title().as_deref(),
            Some("Gone Sans (not installed)")
        );
        assert_eq!(
            labels(picker.weight_row()).len(),
            10,
            "100 to 1000 by hundreds"
        );
        assert_eq!(
            selected_label(picker.weight_row()).as_deref(),
            Some("Regular")
        );
        picker.select_button().emit_clicked();
        assert_eq!(
            *chosen.borrow(),
            Some(FontChoice {
                family: "Gone Sans".into(),
                weight: None,
                bold_weight: None,
            }),
            "kept as written; default weights are not written"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_cancel_writes_nothing"]
    fn font_picker_cancel_writes_nothing() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (chosen, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);
        picker.select_title("Fira Mono");
        picker.cancel_button().emit_clicked();
        assert!(pump_until(Duration::from_secs(2), || window
            .visible_dialog()
            .is_none()));
        assert_eq!(*chosen.borrow(), None);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_filters"]
    fn font_picker_filters_and_keeps_the_stored_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (_, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);

        picker.set_monospace(false);
        assert!(
            pump_until(Duration::from_secs(2), || picker
                .listed()
                .contains(&"Noto Color Emoji".to_string())),
            "{:?}",
            picker.listed()
        );

        picker.search().set_text("MONO");
        let want = ["System monospace font", "Fira Code", "Fira Mono"];
        assert_eq!(
            listed_soon(&picker, &want),
            want,
            "matches ignore case; the stored font stays"
        );

        picker.search().set_text("zzz");
        assert_eq!(
            listed_soon(&picker, &["Fira Code"]),
            ["Fira Code"],
            "only the stored font matches nothing and stays"
        );
        assert_eq!(picker.selected_title().as_deref(), Some("Fira Code"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_weights_follow"]
    fn font_picker_weights_follow_the_selected_entry() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let mut stored = profile("Fira Code");
        stored.font_weight = Some(550);
        let (chosen, done) = recorder();
        let picker = open(&window, &stored, CatalogSource::live(), done);

        picker.select_title("Cascadia Code");
        assert_eq!(labels(picker.weight_row()), ["Regular"]);
        assert_eq!(
            selected_label(picker.weight_row()).as_deref(),
            Some("Regular")
        );
        assert_eq!(
            labels(picker.bold_weight_row()),
            ["Regular", "700"],
            "no heavier face: a synthesised 700 as a number"
        );
        assert_eq!(
            selected_label(picker.bold_weight_row()).as_deref(),
            Some("700")
        );

        picker.select_title("Fira Code");
        assert_eq!(
            selected_label(picker.weight_row()).as_deref(),
            Some("550"),
            "back on the stored font: its stored weights"
        );

        picker.select_title("Fira Mono");
        picker.weight_row().set_selected(1);
        assert_eq!(selected_label(picker.weight_row()).as_deref(), Some("Bold"));
        picker.select_button().emit_clicked();
        assert_eq!(
            *chosen.borrow(),
            Some(FontChoice {
                family: "Fira Mono".into(),
                weight: Some(700),
                bold_weight: None,
            })
        );
    }

    #[test]
    fn stepped_stays_within_the_list() {
        assert_eq!(stepped(2, 4, true), Some(3));
        assert_eq!(stepped(3, 4, true), Some(3), "stops at the end");
        assert_eq!(stepped(0, 4, false), Some(0), "stops at the start");
        assert_eq!(stepped(2, 4, false), Some(1));
        assert_eq!(
            stepped(u32::MAX, 4, true),
            Some(0),
            "nothing selected: the first row"
        );
        assert_eq!(stepped(0, 0, true), None);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_keys"]
    fn font_picker_keys_move_the_selection_and_return_selects() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (chosen, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);
        assert!(picker.press(gdk4::Key::Down));
        assert_eq!(picker.selected_title().as_deref(), Some("Fira Mono"));
        assert!(picker.press(gdk4::Key::Up));
        assert!(picker.press(gdk4::Key::Up));
        assert_eq!(picker.selected_title().as_deref(), Some("Cascadia Code"));
        assert!(
            !picker.press(gdk4::Key::Return),
            "Return is the entry's activate"
        );
        picker.search().emit_activate();
        assert_eq!(
            chosen.borrow().as_ref().map(|c| c.family.as_str()),
            Some("Cascadia Code")
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_escape_writes_nothing"]
    fn font_picker_escape_writes_nothing() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (chosen, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);
        picker.select_title("Fira Mono");
        picker.search().emit_by_name::<()>("stop-search", &[]);
        assert!(pump_until(Duration::from_secs(2), || window
            .visible_dialog()
            .is_none()));
        assert_eq!(*chosen.borrow(), None);
    }

    use crate::preferences::font_picker::testing::{test_entry, FakeCatalog};

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_keeps_selection_and_scroll"]
    fn font_picker_keeps_selection_and_scroll_when_results_arrive() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let fake = FakeCatalog::new(
            (0..60)
                .map(|i| test_entry(&format!("Font {i:02}")))
                .collect(),
        );
        let (_, done) = recorder();
        let picker = open(&window, &profile("Font 40"), fake.source(), done);
        let adjustment = picker.vadjustment();
        assert!(
            adjustment.upper() > adjustment.page_size(),
            "the list scrolls"
        );
        adjustment.set_value(adjustment.upper() / 3.0);
        settle(&picker.dialog());
        let value = adjustment.value();

        // Background monospace results: the last font is not monospace after all.
        fake.edit(|entries| entries[59].monospace = false);
        fake.notify();
        settle(&picker.dialog());
        assert!(
            !picker.listed().contains(&"Font 59".to_string()),
            "results applied"
        );
        assert_eq!(picker.selected_title().as_deref(), Some("Font 40"));
        assert!(
            (adjustment.value() - value).abs() < 0.5,
            "scrolled from {value} to {}",
            adjustment.value()
        );

        // New data for the selected row itself: replaced, still selected, no scroll.
        fake.edit(|entries| entries[40].variable = true);
        fake.notify();
        settle(&picker.dialog());
        assert_eq!(picker.selected_title().as_deref(), Some("Font 40"));
        assert!(
            (adjustment.value() - value).abs() < 0.5,
            "scrolled from {value} to {}",
            adjustment.value()
        );

        // A font installed while the picker is open: rows rebuilt, selection kept.
        fake.edit(|entries| entries.push(test_entry("Font 60")));
        fake.notify();
        assert!(picker.listed().contains(&"Font 60".to_string()));
        assert_eq!(picker.selected_title().as_deref(), Some("Font 40"));
    }

    use crate::preferences::font_picker::testing::descendants;
    use crate::presenter::test_support::released_atlases;

    /// The Select button under `dialog`.
    fn select_button_of(dialog: &adw::Dialog) -> gtk4::Button {
        descendants(dialog.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Select"))
            .expect("the Select button")
    }

    /// Only the dialog holds the picker: it outlives every outside reference, stays until the
    /// dialog is off screen, then goes with the preview's atlases although the closed dialog
    /// itself is still referenced.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_lives_as_long"]
    fn font_picker_lives_as_long_as_its_dialog_and_frees_the_preview() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let (chosen, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);
        let grid = picker.preview().grid_id().expect("the preview's grid");
        let dialog = picker.dialog();
        let alive = Rc::downgrade(&picker);
        let at_close = Rc::new(std::cell::Cell::new(None));
        let seen = Rc::clone(&at_close);
        let held = Weak::clone(&alive);
        dialog.connect_closed(move |d| seen.set(Some((d.is_mapped(), held.upgrade().is_some()))));
        drop(picker);
        let select = select_button_of(&dialog);
        drop(dialog);
        select.emit_clicked();
        drop(select);
        assert!(
            chosen.borrow().is_some(),
            "the picker died before its dialog"
        );
        let (mapped, alive_at_close) = at_close.get().expect("Select closes the dialog");
        assert!(
            alive_at_close || !mapped,
            "the preview left while the dialog was still on screen"
        );
        assert!(
            pump_until(Duration::from_secs(5), || alive.upgrade().is_none()),
            "closing kept the picker"
        );
        assert!(
            pump_until(Duration::from_secs(5), || released_atlases()
                .contains(&grid)),
            "closing kept the preview's atlases"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_browsing_bounds"]
    fn font_picker_browsing_bounds_the_preview_fonts() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let app = crate::gl_context::app_gl().expect("GL");
        let before = app.fonts().entry_count();
        let window = window();
        let (_, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), CatalogSource::live(), done);
        let titles = picker.listed();
        for i in 0..20 {
            browse_to(&picker, &titles[i % titles.len()]);
            let entries = picker.preview().font_entries().expect("an own font system");
            assert!(
                entries <= 2,
                "{entries} font entries after {} selections",
                i + 1
            );
        }
        assert_eq!(
            app.fonts().entry_count(),
            before,
            "the app's fonts were touched"
        );
        assert_eq!(picker.preview().counters().failures, 0);
    }

    /// Smoke test on the machine's own fonts (the owner's real font set): what it lists
    /// depends on the machine, so it only checks that browsing them draws without a failure.
    #[test]
    #[ignore = "smoke test on the machine's fonts, needs a display; run alone via scripts/gtk-test.sh font_picker_browses_the_installed_fonts"]
    fn font_picker_browses_the_installed_fonts() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let window = window();
        let (_, done) = recorder();
        let picker = open(&window, &profile("monospace"), CatalogSource::live(), done);
        assert_eq!(
            picker.selected_title().as_deref(),
            Some("System monospace font")
        );
        picker.set_monospace(false);
        let titles = picker.listed();
        assert!(titles.len() > 1, "{titles:?}");
        assert!(titles.iter().all(|t| !t.trim().is_empty()), "{titles:?}");
        for title in titles.iter().skip(1).take(30) {
            browse_to(&picker, title);
        }
        assert_eq!(picker.preview().counters().failures, 0);
        assert!(picker.preview().font_entries().is_some_and(|n| n <= 2));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_goes_with_its_window"]
    fn font_picker_goes_with_its_window() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let fake = FakeCatalog::new(vec![test_entry("Fira Code")]);
        let (_, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), fake.source(), done);
        let grid = picker.preview().grid_id().expect("the preview's grid");
        let weak = Rc::downgrade(&picker);
        drop(picker);
        assert_eq!(fake.live_subscriptions(), 1);
        // The host window goes with the dialog still open: libadwaita emits no `closed`.
        window.destroy();
        drop(window);
        assert!(
            pump_until(Duration::from_secs(5), || weak.upgrade().is_none()),
            "the picker outlived its window"
        );
        assert_eq!(fake.live_subscriptions(), 0, "the catalogue subscription");
        assert!(
            pump_until(Duration::from_secs(5), || released_atlases()
                .contains(&grid)),
            "the preview's atlases outlived the window"
        );
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_fits_a_large_font"]
    fn font_picker_fits_a_large_font() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let mut stored = profile("Fira Code");
        stored.font_size = tililix_core::MAX_FONT_SIZE;
        let (_, done) = recorder();
        let picker = open(&window, &stored, CatalogSource::live(), done);
        let dialog = picker.dialog();
        settle(&dialog);
        for row in [picker.weight_row(), picker.bold_weight_row()] {
            let bounds = row
                .compute_bounds(&dialog)
                .expect("the row is inside the dialog");
            assert!(bounds.height() > 0.0, "{} has no height", row.title());
            assert!(
                f64::from(bounds.y() + bounds.height()) <= f64::from(dialog.height()),
                "{} ends at {} below the dialog's {}",
                row.title(),
                bounds.y() + bounds.height(),
                dialog.height()
            );
        }
        let list = picker.list_height();
        assert!(list >= 100, "the list got {list} px");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_refresh_refills_the_weights"]
    fn font_picker_refresh_refills_the_weights() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let fake = FakeCatalog::new(vec![test_entry("Fira Code"), test_entry("Fira Mono")]);
        let mut stored = profile("Fira Code");
        stored.font_weight = Some(550);
        let (_, done) = recorder();
        let picker = open(&window, &stored, fake.source(), done);
        fake.edit(|entries| {
            entries[0].weights.insert(
                1,
                tililix_render::font::catalog::WeightItem {
                    weight: 500,
                    label: tililix_render::font::catalog::WeightLabel::Text("Medium".to_owned()),
                    family: None,
                },
            );
        });
        fake.notify();
        assert_eq!(
            labels(picker.weight_row()),
            ["Regular", "Medium", "550", "Bold"],
            "the new face is offered"
        );
        assert_eq!(selected_label(picker.weight_row()).as_deref(), Some("550"));
        assert_eq!(picker.selected_title().as_deref(), Some("Fira Code"));
    }

    /// The badge texts of the drawn row titled `title`; None when no drawn row has it.
    fn drawn_badges(picker: &Picker, title: &str) -> Option<Vec<String>> {
        let label = descendants(picker.dialog().upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Label>().ok())
            .find(|l| l.text() == title && l.next_sibling().is_some())?;
        let badges = label.next_sibling()?;
        Some(
            descendants(&badges)
                .into_iter()
                .filter_map(|w| w.downcast::<gtk4::Label>().ok())
                .map(|l| l.text().to_string())
                .collect(),
        )
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_refresh_redraws_the_drawn_rows"]
    fn font_picker_refresh_redraws_the_drawn_rows() {
        crate::test_display::init_test_display_with_test_fonts();
        libadwaita::init().expect("adw init");
        let window = window();
        let fake = FakeCatalog::new(vec![test_entry("Fira Code"), test_entry("Fira Mono")]);
        let (_, done) = recorder();
        let picker = open(&window, &profile("Fira Code"), fake.source(), done);
        settle(&picker.dialog());
        assert_eq!(drawn_badges(&picker, "Fira Mono"), Some(Vec::new()));
        fake.edit(|entries| entries[1].nerd = true);
        fake.notify();
        settle(&picker.dialog());
        assert_eq!(
            drawn_badges(&picker, "Fira Mono"),
            Some(vec!["Nerd".to_owned()]),
            "the drawn row shows the new data"
        );
        assert_eq!(picker.selected_title().as_deref(), Some("Fira Code"));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_keeps_a_folded_face"]
    fn font_picker_keeps_a_folded_face() {
        // The catalogue fixtures, with their legacy weight splits, instead of the test fonts.
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tililix-render/tests/fonts-catalog/fonts.conf");
        std::env::set_var("FONTCONFIG_FILE", &fixtures);
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let window = window();
        // The face a family and its profile weights load, as (family, weight) Pango reports.
        let face = |family: &str, weight: Option<u16>, bold: Option<u16>| {
            let w = FaceWeights::resolve(family, weight, bold);
            let mut desc = gtk4::pango::FontDescription::new();
            desc.set_family(family);
            desc.set_weight(gtk4::pango::Weight::__Unknown(i32::from(w.normal)));
            let font = window
                .pango_context()
                .load_font(&desc)
                .expect("fontconfig matches a font");
            let loaded = font.describe();
            (
                loaded.family().map(|f| f.to_string()).unwrap_or_default(),
                loaded.weight(),
            )
        };
        for stored in ["Tlx Legacy Book", "Tlx NFM SemiLight"] {
            let (chosen, done) = recorder();
            let picker = open(&window, &profile(stored), CatalogSource::live(), done);
            picker.select_button().emit_clicked();
            let choice = chosen.borrow_mut().take().expect("Select answers");
            assert_eq!(
                face(&choice.family, choice.weight, choice.bold_weight),
                face(stored, None, None),
                "{stored}: Select changed the face ({choice:?})"
            );
            assert!(pump_until(Duration::from_secs(2), || window
                .visible_dialog()
                .is_none()));
        }
    }
}
