//! The app's font catalogue, shared by the profile editor's Font row and the font picker:
//! built lazily on the main thread from GTK's default font map, dropped when Fontconfig
//! changes and updated once the background monospace check has answered.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use glib::thread_guard::ThreadGuard;
use tililix_render::font::catalog::{self, FontCatalog, MonospaceResults};

use crate::application::on_fontconfig_change;
use crate::subscribers::{self, Subscribers, Subscription};

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Run each time the catalogue changes.
    static CHANGES: Subscribers = const { Subscribers::new() };
    /// Catalogues built, for the tests that count rebuilds.
    #[cfg(test)]
    static BUILDS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The main thread's catalogue and what keeps it current.
#[derive(Default)]
struct State {
    catalog: Option<Rc<FontCatalog>>,
    /// Full-check results and the `gtk-fontconfig-timestamp` they were measured under.
    results: Option<(u32, MonospaceResults)>,
    /// The timestamp of the check in flight, so a rebuild does not start a second one.
    checking: Option<u32>,
    /// Taken on the first build: from then on every reload drops the catalogue.
    fontconfig: Option<Subscription>,
}

/// The current catalogue, built (and its monospace check started) when there is none. Main
/// thread only. A Fontconfig change replaces it; the check's answer updates it in place, or
/// a copy of it while an `Rc` of it is still held elsewhere. [`subscribe`] says when, so keep
/// the `Rc` only for the current use.
pub(crate) fn catalog() -> Rc<FontCatalog> {
    if let Some(current) = STATE.with_borrow(|state| state.catalog.clone()) {
        return current;
    }
    let stamp = fontconfig_stamp();
    #[cfg(test)]
    BUILDS.set(BUILDS.get() + 1);
    let mut built = FontCatalog::build(&pangocairo::FontMap::default());
    let cached = STATE.with_borrow(|state| match &state.results {
        Some((at, results)) if *at == stamp => {
            built.apply_monospace(results);
            true
        }
        _ => false,
    });
    let built = Rc::new(built);
    let start = STATE.with_borrow_mut(|state| {
        state
            .fontconfig
            .get_or_insert_with(|| on_fontconfig_change(fontconfig_changed));
        state.catalog = Some(built.clone());
        !cached && state.checking != Some(stamp)
    });
    if start {
        start_check(stamp, &built);
    }
    built
}

/// Main thread: `f` runs each time the catalogue changes; [`catalog`] then returns the
/// current one.
pub(crate) fn subscribe(f: impl Fn() + 'static) -> Subscription {
    subscribers::subscribe(&CHANGES, f)
}

/// Runs the subscribers (see [`subscribers::notify`]).
fn notify() {
    subscribers::notify(&CHANGES);
}

/// The Fontconfig refresh hook: the next [`catalog`] call rebuilds from the new
/// configuration and checks again.
fn fontconfig_changed() {
    STATE.with_borrow_mut(|state| {
        state.catalog = None;
        state.results = None;
        state.checking = None;
    });
    notify();
}

/// GTK's `gtk-fontconfig-timestamp`; 0 before GTK is initialised or without a display.
fn fontconfig_stamp() -> u32 {
    if !gtk4::is_initialized_main_thread() {
        return 0;
    }
    gtk4::Settings::default().map_or(0, |settings| settings.gtk_fontconfig_timestamp())
}

/// Starts the full monospace check of `built`'s candidates; without a thread the quick
/// check stands.
fn start_check(stamp: u32, built: &Rc<FontCatalog>) {
    let checked = ThreadGuard::new(Rc::downgrade(built));
    let spawned = catalog::spawn_monospace_check(built.monospace_candidates(), move |results| {
        glib::MainContext::default().invoke(move || deliver(checked, stamp, results));
    });
    match spawned {
        Ok(_) => STATE.with_borrow_mut(|state| state.checking = Some(stamp)),
        Err(error) => {
            log::warn!(
                "font list: no background monospace check ({error}); the quick check stands"
            );
        }
    }
}

/// Main thread: keeps `results` for `stamp`, applies them to the catalogue they were
/// measured for and tells the subscribers. The catalogue is updated in place when the state
/// holds its only reference; otherwise the state's copy is, and holders keep the old one. Results of an older configuration are discarded. `invoke`
/// runs its closure on the worker itself when no thread owns the main context at that
/// moment; the guard notices and queues the delivery as an idle, which only the main loop
/// dispatches.
fn deliver(checked: ThreadGuard<Weak<FontCatalog>>, stamp: u32, results: MonospaceResults) {
    if !checked.is_owner() {
        glib::idle_add_once(move || deliver(checked, stamp, results));
        return;
    }
    let changed = STATE.with_borrow_mut(|state| {
        if state.checking == Some(stamp) {
            state.checking = None;
        }
        if fontconfig_stamp() != stamp {
            return false;
        }
        let current = match (&state.catalog, checked.get_ref().upgrade()) {
            (Some(current), Some(checked)) => Rc::ptr_eq(current, &checked),
            _ => false,
        };
        // Its weak reference would make `Rc::make_mut` copy a catalogue nothing else holds.
        drop(checked);
        if current {
            if let Some(catalog) = state.catalog.as_mut() {
                Rc::make_mut(catalog).apply_monospace(&results);
            }
        }
        state.results = Some((stamp, results));
        current
    });
    if changed {
        notify();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use super::*;
    use crate::presenter::test_support::pump_until;

    /// Whether a background check is in flight: none means no delivery is still to come.
    fn checking() -> bool {
        STATE.with_borrow(|state| state.checking.is_some())
    }

    /// The entries' names and monospace flags.
    fn listed(catalog: &FontCatalog) -> Vec<(String, bool)> {
        catalog
            .entries()
            .iter()
            .map(|e| (e.name.clone(), e.monospace))
            .collect()
    }

    /// Subscribes a counter of catalogue changes.
    fn count_changes() -> (Rc<Cell<u32>>, Subscription) {
        let changes = Rc::new(Cell::new(0));
        let subscription = {
            let changes = changes.clone();
            subscribe(move || changes.set(changes.get() + 1))
        };
        (changes, subscription)
    }

    /// The catalogue is built once and the background check's answer is applied to it in
    /// place: no second build, one notification.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_catalog_takes_the_full_check_in_place"]
    fn font_catalog_takes_the_full_check_in_place() {
        crate::test_display::init_test_display_with_test_fonts();
        let (changes, _subscription) = count_changes();
        let before = {
            let first = catalog();
            assert!(Rc::ptr_eq(&first, &catalog()), "built once");
            assert!(first.lookup("Fira Mono").is_some());
            listed(&first)
        };
        assert_eq!(BUILDS.get(), 1);
        assert!(
            pump_until(Duration::from_secs(10), || changes.get() > 0 && !checking()),
            "the full check never answered"
        );
        assert_eq!(changes.get(), 1, "one answer, one notification");
        let updated = listed(&catalog());
        assert_eq!(BUILDS.get(), 1, "the answer was applied without a rebuild");
        let mut rebuilt = FontCatalog::build(&pangocairo::FontMap::default());
        STATE.with_borrow(|state| {
            let (_, results) = state.results.as_ref().expect("the answer is kept");
            rebuilt.apply_monospace(results);
        });
        assert_eq!(updated, listed(&rebuilt), "as a rebuild with the answer");
        let names =
            |list: &[(String, bool)]| list.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        assert_eq!(names(&updated), names(&before));
    }

    /// A catalogue still held when the answer arrives is copied instead: the holder keeps
    /// the old one, the next read gets the updated copy without a rebuild.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_catalog_copies_a_held_catalogue"]
    fn font_catalog_copies_a_held_catalogue() {
        crate::test_display::init_test_display_with_test_fonts();
        let (changes, _subscription) = count_changes();
        let held = catalog();
        assert!(
            pump_until(Duration::from_secs(10), || changes.get() > 0 && !checking()),
            "the full check never answered"
        );
        let second = catalog();
        assert!(!Rc::ptr_eq(&held, &second), "the holder keeps its own");
        assert_eq!(BUILDS.get(), 1, "copied, not rebuilt");
        assert_eq!(changes.get(), 1);
        let names = |c: &FontCatalog| {
            c.entries()
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&held), names(&second));
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_catalog_is_dropped_on_a_fontconfig_change"]
    fn font_catalog_is_dropped_on_a_fontconfig_change() {
        crate::test_display::init_test_display_with_test_fonts();
        let first = catalog();
        let replaced = Rc::new(Cell::new(0));
        let _subscription = {
            let replaced = replaced.clone();
            subscribe(move || replaced.set(replaced.get() + 1))
        };
        fontconfig_changed();
        assert_eq!(replaced.get(), 1);
        assert!(!Rc::ptr_eq(&first, &catalog()));
    }
}
