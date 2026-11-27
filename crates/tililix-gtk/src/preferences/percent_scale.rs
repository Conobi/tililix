//! The whole-percent slider shared by Preferences and the first-run setup, and the per-frame
//! hand-off of its live applies.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_i18n::gettext_f;

/// `value` clamped to `0..=1` and rounded to a whole percent (`0.371` becomes `0.37`).
pub(crate) fn whole_percent(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// A slider value as the whole percentage the user reads, in the session language's percent
/// typography; shared by every percent slider so they never disagree.
pub(crate) fn format_percent(value: f64) -> String {
    let percent = (value.clamp(0.0, 1.0) * 100.0).round() as u32;
    // Translators: [status] Pane header › Progress badge, zoom button and tab indicator tooltip; Preferences › opacity, tint and unfocused-text sliders. A percentage: the progress of a program, the font zoom level or the value of a slider. Use your language's percent typography (French: “40 %” with a no-break space). {percent}: a whole number, e.g. `40`.
    gettext_f("{percent}%", &[("percent", &percent)])
}

/// CSS class of every whole-percent slider.
pub(crate) const PERCENT_SCALE_CLASS: &str = "percent-scale";

/// Tabular numerals and a fixed floor width for the value label, so the slider does not
/// shift while its number changes; and a slim vertical-pill knob. With marks below the bar
/// libadwaita draws the knob as a wide 45-degree diamond, which hides the exact position:
/// the rule drops the rotation and the flat corner and centres the pill on the value.
/// Added to the app-wide chrome CSS.
pub(crate) const PERCENT_SCALE_CSS: &str = "\
    scale.percent-scale value { min-width: 3.5em; font-feature-settings: \"tnum\"; } \
    scale.percent-scale.horizontal > trough > slider { \
        transform: none; \
        min-width: 6px; \
        min-height: 20px; \
        margin: -8px -3px; \
        border-radius: 3px; \
    }";

/// Marks of a whole-percent slider: every 10 %, plus `default` when it is off that grid.
pub(crate) fn mark_values(default: f64) -> Vec<f64> {
    let mut marks: Vec<f64> = (0..=10).map(|i| f64::from(i) / 10.0).collect();
    if marks.iter().all(|m| (m - default).abs() > 1e-9) {
        marks.push(default);
        marks.sort_by(f64::total_cmp);
    }
    marks
}

/// A horizontal `0..=1` slider in whole percents (step 0.01, page 0.1) that shows its value
/// through [`format_percent`] to the right of the bar, with an unlabelled mark every 10 % and
/// at `default`. Marks are sticky stops while dragging; keys and clicks still reach every
/// percent. `width` is the least width in px; the slider takes any spare room.
/// It ignores the scroll wheel so a scrolling page never moves it. `value` is set as given,
/// without rounding: a stored 0.905 shows as 91% and stays 0.905 until the user moves it.
pub(crate) fn whole_percent_scale(value: f64, default: f64, width: i32) -> gtk4::Scale {
    let scale = gtk4::Scale::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .width_request(width)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .draw_value(true)
        .value_pos(gtk4::PositionType::Right)
        .build();
    scale.set_range(0.0, 1.0);
    scale.set_increments(0.01, 0.1);
    scale.set_round_digits(2);
    scale.set_format_value_func(|_, v| format_percent(v));
    for mark in mark_values(default) {
        scale.add_mark(mark, gtk4::PositionType::Bottom, None);
    }
    scale.add_css_class(PERCENT_SCALE_CLASS);
    scale.set_value(value);
    super::strip_scroll_controller(&scale);
    scale
}

/// Calls `on_change(scale, value)` when the user moves `scale` (pointer, trough click or
/// keys), with `value` in whole percents inside `0..=1`. Programmatic `set_value` never
/// reaches it, so filling or syncing a slider cannot write a config.
pub(crate) fn connect_user_change(
    scale: &gtk4::Scale,
    on_change: impl Fn(&gtk4::Scale, f64) + 'static,
) -> glib::SignalHandlerId {
    scale.connect_change_value(move |scale, _, value| {
        on_change(scale, whole_percent(value));
        glib::Propagation::Proceed
    })
}

/// Moves `scale` as the user would (pointer or keys do): emits `change-value`, which
/// `set_value` never does.
#[cfg(test)]
pub(crate) fn user_drag(scale: &gtk4::Scale, value: f64) {
    let _ = scale.emit_by_name::<bool>("change-value", &[&gtk4::ScrollType::Jump, &value]);
}

/// Hands the latest value of a dragged slider to `apply` once per frame instead of once per
/// pointer event, so a live apply (repaint of every pane) cannot outrun the frame clock.
///
/// The last pushed value always lands: a slider that is not mapped applies at once, and
/// unmapping flushes a value still waiting for its frame. Single-threaded (GTK main loop).
pub(crate) struct FrameCoalescer {
    pending: Cell<Option<f64>>,
    queued: Cell<bool>,
    apply: Box<dyn Fn(f64)>,
}

impl FrameCoalescer {
    /// A coalescer for `scale` that calls `apply` with the value to apply.
    pub(crate) fn attach(scale: &gtk4::Scale, apply: impl Fn(f64) + 'static) -> Rc<Self> {
        let this = Rc::new(Self {
            pending: Cell::new(None),
            queued: Cell::new(false),
            apply: Box::new(apply),
        });
        let on_unmap = Rc::clone(&this);
        scale.connect_unmap(move |_| on_unmap.flush());
        this
    }

    /// Records `value` as the latest and arranges for it to be applied at the next frame.
    pub(crate) fn push(self: &Rc<Self>, scale: &gtk4::Scale, value: f64) {
        self.pending.set(Some(value));
        if !scale.is_mapped() {
            self.flush();
            return;
        }
        if self.queued.replace(true) {
            return;
        }
        let this = Rc::clone(self);
        scale.add_tick_callback(move |_, _| {
            this.flush();
            glib::ControlFlow::Break
        });
    }

    /// Applies the waiting value now, if any. Clears the queued mark too, so a tick callback
    /// dropped with its widget never blocks a later push.
    pub(crate) fn flush(&self) {
        self.queued.set(false);
        if let Some(value) = self.pending.take() {
            (self.apply)(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_snaps_to_a_whole_percent_inside_the_range() {
        assert_eq!(whole_percent(0.371), 0.37);
        assert_eq!(whole_percent(0.375), 0.38);
        assert_eq!(whole_percent(-0.2), 0.0);
        assert_eq!(whole_percent(1.4), 1.0);
        assert_eq!(whole_percent(0.9), 0.9);
    }

    #[test]
    fn marks_sit_every_ten_percent_and_at_an_off_grid_default_once() {
        let grid: Vec<f64> = (0..=10).map(|i| f64::from(i) / 10.0).collect();
        assert_eq!(
            mark_values(0.9),
            grid,
            "an on-grid default adds no duplicate"
        );
        assert_eq!(mark_values(0.0), grid);
        assert_eq!(mark_values(1.0), grid);
        let off = mark_values(0.85);
        assert_eq!(off.len(), 12);
        assert_eq!(off.iter().filter(|m| **m == 0.85).count(), 1);
        assert!(off.windows(2).all(|w| w[0] < w[1]), "ascending: {off:?}");
    }

    #[test]
    fn a_value_shows_as_a_whole_percentage() {
        assert_eq!(format_percent(0.37), "37%");
        assert_eq!(format_percent(0.0), "0%");
        assert_eq!(format_percent(1.0), "100%");
    }

    use std::cell::RefCell;

    use crate::presenter::test_support::{pump_frames, pump_until};

    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// A coalescer on a fresh scale, recording every applied value.
    fn recorder() -> (gtk4::Scale, Rc<FrameCoalescer>, Rc<RefCell<Vec<f64>>>) {
        crate::test_display::init_test_display();
        let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 1.0, 0.01);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&seen);
        let coalescer = FrameCoalescer::attach(&scale, move |v| sink.borrow_mut().push(v));
        (scale, coalescer, seen)
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_burst_of_pushes_applies_once"]
    fn a_burst_of_pushes_applies_once_and_the_last_value_lands() {
        let (scale, coalescer, seen) = recorder();
        let window = gtk4::Window::new();
        window.set_child(Some(&scale));
        window.present();
        assert!(pump_until(WAIT, || scale.is_mapped()), "the window maps");
        for v in [0.1, 0.2, 0.3] {
            coalescer.push(&scale, v);
        }
        assert!(seen.borrow().is_empty(), "held until the next frame");
        assert!(pump_until(WAIT, || !seen.borrow().is_empty()));
        pump_frames(&window, 3);
        assert_eq!(*seen.borrow(), [0.3], "one apply, with the last value");
        window.destroy();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh an_unmapped_slider_applies_at_once"]
    fn an_unmapped_slider_applies_at_once() {
        let (scale, coalescer, seen) = recorder();
        coalescer.push(&scale, 0.4);
        assert_eq!(*seen.borrow(), [0.4]);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh closing_flushes_a_pending_value"]
    fn closing_flushes_a_pending_value() {
        let (scale, coalescer, seen) = recorder();
        let window = gtk4::Window::new();
        window.set_child(Some(&scale));
        window.present();
        assert!(pump_until(WAIT, || scale.is_mapped()));
        coalescer.push(&scale, 0.5);
        assert!(seen.borrow().is_empty());
        window.set_visible(false);
        assert_eq!(*seen.borrow(), [0.5], "the unmap hands the last value over");
        window.destroy();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh a_percent_scale_reaches"]
    fn a_percent_scale_reaches_37_percent_and_only_the_user_reports_it() {
        crate::test_display::init_test_display();
        let scale = whole_percent_scale(0.905, 0.9, 200);
        let adjustment = scale.adjustment();
        assert_eq!(
            (adjustment.step_increment(), adjustment.page_increment()),
            (0.01, 0.1)
        );
        assert_eq!(scale.round_digits(), 2);
        assert!(scale.draws_value());

        let heard = Rc::new(RefCell::new(Vec::<f64>::new()));
        let sink = Rc::clone(&heard);
        connect_user_change(&scale, move |_, v| sink.borrow_mut().push(v));

        scale.set_value(0.5);
        scale.set_value(0.905);
        assert!(heard.borrow().is_empty(), "set_value is not the user");
        assert_eq!(scale.value(), 0.905, "a stored 0.905 is not rounded away");

        user_drag(&scale, 0.371);
        assert_eq!(
            *heard.borrow(),
            [0.37],
            "the user's value, in whole percents"
        );
        assert_eq!(format_percent(scale.value()), "37%");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh the_keyboard_reaches_the_user_change"]
    fn the_keyboard_reaches_the_user_change_signal() {
        crate::test_display::init_test_display();
        let scale = whole_percent_scale(0.5, 0.9, 200);
        let heard = Rc::new(RefCell::new(Vec::<f64>::new()));
        let sink = Rc::clone(&heard);
        connect_user_change(&scale, move |_, v| sink.borrow_mut().push(v));

        // What the arrow keys, Page Up/Down and a trough click emit on a range.
        scale.emit_by_name::<()>("move-slider", &[&gtk4::ScrollType::StepForward]);
        scale.emit_by_name::<()>("move-slider", &[&gtk4::ScrollType::PageForward]);
        scale.emit_by_name::<()>("move-slider", &[&gtk4::ScrollType::StepBackward]);
        assert_eq!(heard.borrow().len(), 3, "{:?}", heard.borrow());
        assert_eq!(heard.borrow()[0], 0.51, "one arrow press is one percent");
        assert_eq!(
            heard.borrow()[1],
            0.6,
            "a page runs on to the next 10% stop"
        );
    }
}
