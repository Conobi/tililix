//! The Weight and Bold weight drop-downs: which weights they offer, which one is selected,
//! and the weights a selection change picks.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_render::font::catalog::{generic_weights, CatalogEntry, WeightItem, WeightLabel};
use tililix_render::font::weight::FaceWeights;

use super::rows::{PickerRow, RowKey};

/// `base` (ascending) with `value` selected: its index, or a numeric item inserted in order
/// when no face has that weight (a stored 550, a synthesised bold 700).
pub(super) fn weight_items(mut base: Vec<WeightItem>, value: u16) -> (Vec<WeightItem>, u32) {
    let index = match base.iter().position(|item| item.weight == value) {
        Some(index) => index,
        None => {
            let index = base.partition_point(|item| item.weight < value);
            base.insert(
                index,
                WeightItem {
                    weight: value,
                    label: WeightLabel::Text(value.to_string()),
                    family: None,
                },
            );
            index
        }
    };
    (base, u32::try_from(index).unwrap_or(u32::MAX))
}

/// The label the Weight drop-downs give `weight` on `entry`'s row (None: a row without an
/// entry, offering every hundred): the face's style name, else Tililix's name for the weight
/// in the session language, else the number. Show it as plain text.
pub(in crate::preferences) fn weight_label(entry: Option<&CatalogEntry>, weight: u16) -> String {
    let base = entry.map_or_else(generic_weights, |entry| entry.weights.clone());
    let (items, selected) = weight_items(base, weight);
    usize::try_from(selected)
        .ok()
        .and_then(|i| items.into_iter().nth(i))
        .map_or_else(|| weight.to_string(), |item| item.label.text())
}

/// The weights the picker opens with for the stored `family` on its `row`: those the profile
/// resolves to, except that a stored folded legacy split ("Legacy Book", a weight item's own
/// family) without an explicit normal weight opens on that item's weight, so Select keeps its
/// face.
pub(super) fn opening_weights(
    row: &PickerRow,
    family: &str,
    font_weight: Option<u16>,
    font_bold_weight: Option<u16>,
) -> (u16, u16) {
    let resolved = FaceWeights::resolve(family, font_weight, font_bold_weight);
    let split = font_weight.is_none().then(|| {
        row.weights().into_iter().find(|item| {
            item.family
                .as_deref()
                .is_some_and(|split| split.eq_ignore_ascii_case(family))
        })
    });
    (
        split.flatten().map_or(resolved.normal, |item| item.weight),
        resolved.bold,
    )
}

/// The row the stored font resolves to and its stored (or resolved) weights.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Opening {
    pub(super) key: RowKey,
    pub(super) weights: (u16, u16),
}

/// Weights once the selection lands on `next`, coming from row `shown` with `current`:
/// unchanged on the same row, the stored weights back on the opening row, else `next`'s
/// defaults. Only a move to another row picks defaults, so opening the picker or coming
/// back to the stored font never loses a weight no face has.
pub(super) fn weights_for(
    opening: &Opening,
    shown: &RowKey,
    current: (u16, u16),
    next: &PickerRow,
) -> (u16, u16) {
    let key = next.key();
    if key == *shown {
        current
    } else if key == opening.key {
        opening.weights
    } else {
        next.default_weights()
    }
}

/// An `AdwComboRow` over weight items that reports the weight the user picks; fills made by
/// the picker report nothing.
pub(super) struct WeightRow {
    row: adw::ComboRow,
    items: Rc<RefCell<Vec<WeightItem>>>,
    filling: Rc<Cell<bool>>,
}

impl WeightRow {
    /// A row titled `title`; `changed` gets each weight the user picks.
    pub(super) fn new(title: &str, changed: impl Fn(u16) + 'static) -> Self {
        let row = adw::ComboRow::builder()
            .title(title)
            .use_markup(false)
            .build();
        let items: Rc<RefCell<Vec<WeightItem>>> = Rc::default();
        let filling = Rc::new(Cell::new(false));
        {
            let (items, filling) = (Rc::clone(&items), Rc::clone(&filling));
            row.connect_selected_notify(move |row| {
                if filling.get() {
                    return;
                }
                let weight = usize::try_from(row.selected())
                    .ok()
                    .and_then(|i| items.borrow().get(i).map(|item| item.weight));
                if let Some(weight) = weight {
                    changed(weight);
                }
            });
        }
        Self {
            row,
            items,
            filling,
        }
    }

    /// The widget to pack.
    pub(super) fn row(&self) -> &adw::ComboRow {
        &self.row
    }

    /// Offers `base` with `value` selected, added as a numeric item when no face has it.
    /// Tililix's weight names are translated here; style names are font text, cleaned by
    /// [`WeightLabel::text`].
    pub(super) fn fill(&self, base: Vec<WeightItem>, value: u16) {
        let (items, selected) = weight_items(base, value);
        let labels: Vec<String> = items.iter().map(|item| item.label.text()).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        *self.items.borrow_mut() = items;
        self.filling.set(true);
        self.row.set_model(Some(&gtk4::StringList::new(&labels)));
        self.row.set_selected(selected);
        self.filling.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::font_picker::testing::test_entry;

    fn item(weight: u16, label: &str) -> WeightItem {
        WeightItem {
            weight,
            label: WeightLabel::Text(label.to_owned()),
            family: None,
        }
    }

    #[test]
    fn a_stored_folded_split_opens_on_its_own_face() {
        let mut entry = test_entry("Legacy");
        entry.weights.insert(
            0,
            WeightItem {
                weight: 370,
                label: WeightLabel::Text("Book".into()),
                family: Some("Legacy Book".into()),
            },
        );
        let row = PickerRow::Entry(entry);
        assert_eq!(
            opening_weights(&row, "Legacy Book", None, None),
            (370, 700),
            "the face's weight, not the style word's 380"
        );
        assert_eq!(
            opening_weights(&row, "legacy book", Some(550), Some(600)),
            (550, 600),
            "explicit weights win"
        );
        assert_eq!(opening_weights(&row, "Legacy", None, None), (400, 700));
        assert_eq!(
            opening_weights(&row, "Legacy Medium", None, None),
            (500, 700),
            "not an item's family: the style word"
        );
    }

    #[test]
    fn a_weight_is_named_as_the_drop_downs_name_it() {
        let mut entry = test_entry("Fira Code");
        entry.weights.insert(0, item(350, "SemiLight"));
        assert_eq!(weight_label(Some(&entry), 350), "SemiLight");
        assert_eq!(
            weight_label(Some(&entry), 550),
            "550",
            "no face: the number"
        );
        assert_eq!(weight_label(None, 700), "Bold", "rows without an entry");
        assert_eq!(weight_label(None, 550), "550");
    }

    /// Font text loses its controls; Tililix's translated weight names keep the joiners and
    /// marks their script needs (the msgid stands in for the translation).
    #[test]
    fn style_names_are_cleaned_and_translated_names_kept() {
        let named = tililix_i18n::Msg {
            ctxt: "font-weight",
            id: "\u{646}\u{6CC}\u{645}\u{200C}\u{636}\u{62E}\u{6CC}\u{645}\u{200F}\u{61C}",
        };
        let mut entry = test_entry("Fira Code");
        entry
            .weights
            .insert(0, item(350, "Semi\u{202E}Light\u{1b}[31m\u{9b}"));
        entry.weights.insert(
            1,
            WeightItem {
                weight: 380,
                label: WeightLabel::Named(named),
                family: None,
            },
        );
        assert_eq!(weight_label(Some(&entry), 350), "SemiLight[31m");
        assert_eq!(weight_label(Some(&entry), 380), named.id);
    }

    #[test]
    fn a_face_weight_is_selected_in_place() {
        let (items, selected) = weight_items(vec![item(400, "Regular"), item(700, "Bold")], 700);
        assert_eq!(items, [item(400, "Regular"), item(700, "Bold")]);
        assert_eq!(selected, 1);
    }

    #[test]
    fn a_weight_no_face_has_is_added_as_a_number_in_order() {
        let base = vec![item(300, "Light"), item(400, "Regular"), item(700, "Bold")];
        assert_eq!(
            weight_items(base.clone(), 550),
            (
                vec![
                    item(300, "Light"),
                    item(400, "Regular"),
                    item(550, "550"),
                    item(700, "Bold")
                ],
                2
            )
        );
        assert_eq!(weight_items(base.clone(), 100).1, 0);
        assert_eq!(weight_items(base, 1000).1, 3);
        assert_eq!(weight_items(Vec::new(), 700), (vec![item(700, "700")], 0));
    }

    #[test]
    fn only_a_move_to_another_row_picks_default_weights() {
        let fira = PickerRow::Entry(test_entry("Fira Code"));
        let opening = Opening {
            key: fira.key(),
            weights: (550, 700),
        };
        let mut light = test_entry("Light Mono");
        light.weights = vec![item(300, "Light"), item(500, "Medium")];
        let light = PickerRow::Entry(light);

        assert_eq!(
            weights_for(&opening, &opening.key, (550, 700), &fira),
            (550, 700),
            "opening keeps the stored weights"
        );
        assert_eq!(
            weights_for(&opening, &opening.key, (700, 700), &fira),
            (700, 700),
            "the user's change stays while the row does"
        );
        assert_eq!(
            weights_for(&opening, &opening.key, (550, 700), &light),
            light.default_weights(),
            "another entry: its defaults"
        );
        assert_eq!(
            weights_for(&opening, &light.key(), (300, 500), &fira),
            (550, 700),
            "back on the stored font: its stored weights"
        );
        assert_eq!(
            weights_for(&opening, &fira.key(), (550, 700), &PickerRow::System),
            (400, 700)
        );
    }

    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::preferences::font_picker::testing::{labels, selected_label};

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_weight_row"]
    fn font_picker_weight_row_reports_only_user_choices() {
        crate::test_display::init_test_display();
        libadwaita::init().expect("adw init");
        let picked = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&picked);
        let row = WeightRow::new("Weight", move |w| log.borrow_mut().push(w));
        row.fill(vec![item(400, "Regular"), item(700, "Bold\u{202E}")], 550);
        assert_eq!(
            labels(row.row()),
            ["Regular", "550", "Bold"],
            "style names display-safe"
        );
        assert_eq!(selected_label(row.row()).as_deref(), Some("550"));
        assert!(picked.borrow().is_empty(), "a fill is not a choice");
        row.row().set_selected(2);
        assert_eq!(*picked.borrow(), [700]);
    }
}
