//! Colours that differ per widget, as stylesheet rules keyed on a class of
//! their own.
//!
//! GTK providers are display-wide, so a colour written for one pane or toast
//! has to be scoped by a unique class. Every [`ScopedStyle`] owns one class
//! and the rules written for it; all of them share one provider, rebuilt when
//! a rule changes and when a style is dropped.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

#[derive(Default)]
struct Registry {
    provider: Option<gtk4::CssProvider>,
    rules: BTreeMap<u64, String>,
    next: u64,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::default();
}

/// Writes every rule into the shared provider, installing it on first use.
/// Without a display (unit tests) the rules are only kept.
fn reload(registry: &mut Registry) {
    if registry.provider.is_none() {
        let Some(display) = gdk4::Display::default() else {
            return;
        };
        let provider = gtk4::CssProvider::new();
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            // Above the window and tab stylesheets, which sit at USER + 1.
            gtk4::STYLE_PROVIDER_PRIORITY_USER + 2,
        );
        registry.provider = Some(provider);
    }
    let css: String = registry.rules.values().map(String::as_str).collect();
    if let Some(provider) = &registry.provider {
        provider.load_from_string(&css);
    }
}

/// One widget's own class and the rules written for it. Dropping it removes
/// the rules.
pub(crate) struct ScopedStyle {
    id: u64,
    class: String,
    /// The rules last written, so an unchanged write does not restyle.
    written: RefCell<String>,
    /// Whether anything is registered under `id`.
    registered: Cell<bool>,
}

impl ScopedStyle {
    /// A fresh class `<prefix>-<n>`, unique for the process.
    pub(crate) fn new(prefix: &str) -> Self {
        let id = REGISTRY.with(|r| {
            let mut r = r.borrow_mut();
            r.next += 1;
            r.next
        });
        Self {
            id,
            class: format!("{prefix}-{id}"),
            written: RefCell::default(),
            registered: Cell::new(false),
        }
    }

    pub(crate) fn class(&self) -> &str {
        &self.class
    }

    /// The rules last written.
    #[cfg(test)]
    pub(crate) fn css(&self) -> String {
        self.written.borrow().clone()
    }

    /// Replaces this style's rules with `css`, which must only select through
    /// [`Self::class`]. Empty removes them.
    pub(crate) fn set(&self, css: String) {
        if *self.written.borrow() == css {
            return;
        }
        REGISTRY.with(|r| {
            let mut r = r.borrow_mut();
            if css.is_empty() {
                r.rules.remove(&self.id);
            } else {
                r.rules.insert(self.id, css.clone());
            }
            reload(&mut r);
        });
        self.registered.set(!css.is_empty());
        *self.written.borrow_mut() = css;
    }
}

impl Drop for ScopedStyle {
    fn drop(&mut self) {
        if !self.registered.get() {
            return;
        }
        // A thread-local being torn down at exit has nothing left to restyle.
        let _ = REGISTRY.try_with(|r| {
            if let Ok(mut r) = r.try_borrow_mut() {
                r.rules.remove(&self.id);
                reload(&mut r);
            }
        });
    }
}

/// `rgb(r,g,b)` for a CSS value.
pub(crate) fn rgb((r, g, b): (u8, u8, u8)) -> String {
    format!("rgb({r},{g},{b})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_are_unique_and_dropping_forgets_the_rules() {
        let a = ScopedStyle::new("x");
        let b = ScopedStyle::new("x");
        assert_ne!(a.class(), b.class());
        a.set(format!(".{} {{ color: red; }}", a.class()));
        let count = || REGISTRY.with(|r| r.borrow().rules.len());
        let before = count();
        drop(a);
        assert_eq!(count(), before - 1);
        b.set(String::new());
        drop(b);
        assert_eq!(count(), before - 1);
    }

    #[test]
    fn rgb_formats_a_css_colour() {
        assert_eq!(rgb((1, 2, 255)), "rgb(1,2,255)");
    }
}
