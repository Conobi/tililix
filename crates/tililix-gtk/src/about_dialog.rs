//! The About dialog: name and version, links, and the third-party licences.

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use tililix_core::version::{self, REPOSITORY_URL, TRANSLATE_URL};
use tililix_i18n::{gettext, ngettext_f};

/// Opens the dialog over the active window.
pub(crate) fn present(app: &crate::application::Application) {
    let dialog = build();
    dialog.present(app.active_window().as_ref());
    // Nothing focused at first: the version button would show a focus ring.
    dialog.set_focus(None::<&gtk4::Widget>);
}

/// What a bug report should start from; nothing private.
fn debug_info() -> String {
    let display =
        gdk4::Display::default().map_or_else(String::new, |d| d.type_().name().to_owned());
    let renderer =
        crate::gl_context::app_gl().map_or_else(String::new, |gl| gl.gl().caps().renderer.clone());
    let (gtk, adw) = (
        (
            gtk4::major_version(),
            gtk4::minor_version(),
            gtk4::micro_version(),
        ),
        (
            adw::major_version(),
            adw::minor_version(),
            adw::micro_version(),
        ),
    );
    format!(
        // i18n-ignore: pasted into an English bug report
        "Tililix: {}\nGTK: {}.{}.{}\nlibadwaita: {}.{}.{}\nDisplay: {display}\nGL renderer: {renderer}",
        version::display(), gtk.0, gtk.1, gtk.2, adw.0, adw.1, adw.2
    )
}

/// The dialog: hero and links on the first page, licences on the second.
fn build() -> adw::Dialog {
    let pill = gtk4::Box::builder().spacing(6).build();
    pill.append(&gtk4::Label::new(Some(&version::display())));
    pill.append(&gtk4::Image::from_icon_name(
        "tililix-external-link-symbolic",
    ));
    let version_pill = gtk4::Button::builder()
        .css_classes(["pill", "tililix-about-version"])
        .halign(gtk4::Align::Center)
        .child(&pill)
        .build();
    version_pill.connect_clicked(|b| crate::link_open::open(b, &version::link()));

    let hero = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .build();
    hero.append(
        &gtk4::Image::builder()
            .icon_name(tililix_core::APP_ID)
            .pixel_size(96)
            .margin_top(24)
            .build(),
    );
    // i18n-ignore: product name
    let product = "Tililix";
    hero.append(
        &gtk4::Label::builder()
            .label(product)
            .css_classes(["title-1"])
            .build(),
    );
    // Translators: [about] About dialog › hero. One-line description of the application. "Tiling" means the window is split into panes: use the word your language has for splitting a window into panes, not one for a mosaic or for tiles. The launcher tooltip and the About dialog's description use the same word.
    let tagline = gettext("A tiling terminal emulator for Linux");
    hero.append(&gtk4::Label::new(Some(&tagline)));
    version_pill.set_margin_top(6);
    hero.append(&version_pill);

    let issue = format!(
        "{REPOSITORY_URL}/issues/new?template=bug_report.yml&debug-info={}",
        gtk4::glib::Uri::escape_string(&debug_info(), None, true)
    );
    let view = adw::NavigationView::new();
    // Translators: [about] About dialog › row. Opens the source code repository. Max 20 chars.
    let source = gettext("Source Code");
    // Translators: [about] About dialog › row. Opens the bug report form. Max 20 chars.
    let report = gettext("Report an Issue");
    // Translators: [about] About dialog › row. Opens the page where translators coordinate. Max 20 chars.
    let translate = gettext("Help Translate");
    // Translators: [about] About dialog › row and page title. Third-party licences. Max 20 chars.
    let licenses_title = gettext("Licenses");
    let licenses = row(&licenses_title, "license", "tililix-go-next-symbolic");
    let nav = view.downgrade();
    licenses.connect_activated(move |_| {
        if let Some(nav) = nav.upgrade() {
            nav.push(&licenses_page(&nav, &licenses_title));
        }
    });
    let link = |title: &str, icon: &str, url: &str| {
        let row = row(title, icon, "tililix-external-link-symbolic");
        let url = url.to_owned();
        row.connect_activated(move |r| crate::link_open::open(r, &url));
        row
    };
    // Things to do on the left, information on the right.
    let columns = gtk4::Box::builder()
        .homogeneous(true)
        .spacing(12)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    for rows in [
        [
            link(&report, "bug", &issue),
            link(&translate, "language", TRANSLATE_URL),
        ],
        [link(&source, "brand-github", REPOSITORY_URL), licenses],
    ] {
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .valign(gtk4::Align::Start)
            .css_classes(["boxed-list"])
            .build();
        for row in &rows {
            list.append(row);
        }
        columns.append(&list);
    }

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    body.append(&hero);
    body.append(&columns);
    // Translators: [about] About dialog › first page. Title of the page, shown in the header bar. Max 20 chars.
    let title = gettext("About");
    view.add(&page(&title, &body));

    install_css();
    let dialog = adw::Dialog::builder()
        .content_width(420)
        .child(&view)
        .build();
    // The dialog CSS gives its headers the body's colour by this class.
    dialog.add_css_class("about");
    dialog
}

/// The version button's translucent accent background.
const CSS: &str = "\
button.tililix-about-version { color: var(--accent-color); \
background: color-mix(in srgb, var(--accent-bg-color) 20%, transparent); } \
button.tililix-about-version:hover { \
background: color-mix(in srgb, var(--accent-bg-color) 30%, transparent); }";

/// Loads [`CSS`] on the default display, once per process.
fn install_css() {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.replace(true) {
        return;
    }
    if let Some(display) = gdk4::Display::default() {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// A navigation page of `title` with a flat header over scrollable `content`;
/// the dialog takes the content's height, up to what the window allows.
fn page(title: &str, content: &impl IsA<gtk4::Widget>) -> adw::NavigationPage {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .child(content)
            .build(),
    ));
    adw::NavigationPage::new(&toolbar, title)
}

/// An activatable row with a leading Tabler `icon` and a trailing `suffix`
/// icon telling where it leads (a website or a page of the dialog).
fn row(title: &str, icon: &str, suffix: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .activatable(true)
        .build();
    row.add_prefix(&gtk4::Image::from_icon_name(&format!(
        "tililix-{icon}-symbolic"
    )));
    row.add_suffix(&gtk4::Image::from_icon_name(suffix));
    row
}

/// A row that pushes the page `target` builds onto `nav` when activated.
fn push_row(
    nav: &adw::NavigationView,
    title: &str,
    subtitle: &str,
    target: impl Fn(&adw::NavigationView) -> adw::NavigationPage + 'static,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .use_markup(false)
        .activatable(true)
        .build();
    row.add_suffix(&gtk4::Image::from_icon_name("tililix-go-next-symbolic"));
    let nav = nav.downgrade();
    row.connect_activated(move |_| {
        if let Some(nav) = nav.upgrade() {
            nav.push(&target(&nav));
        }
    });
    row
}

/// A navigation page of `title` holding `groups` in a preferences page.
fn groups_page(title: &str, groups: &[adw::PreferencesGroup]) -> adw::NavigationPage {
    let prefs = adw::PreferencesPage::new();
    for group in groups {
        prefs.add(group);
    }
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&prefs));
    adw::NavigationPage::new(&toolbar, title)
}

/// A preferences group headed `title` over `description` (either may be empty).
fn group(title: &str, description: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder()
        .title(gtk4::glib::markup_escape_text(title))
        .description(gtk4::glib::markup_escape_text(description))
        .build()
}

/// One notices section, opened by a form-feed line in the notices file.
struct Section {
    title: String,
    licence: String,
    /// Crates of a crate group, empty for a named component.
    crates: Vec<&'static str>,
    text: &'static str,
}

/// The sections of the notices file; the header before the first is dropped.
fn sections() -> Vec<Section> {
    tililix_gtk::notices::THIRD_PARTY_NOTICES
        .split('\x0c')
        .skip(1)
        .map(|text| parse_section(text.trim()))
        .collect()
}

/// A crate group opens with `Licence: …` then `Used by:` and one indented
/// `name version - url` line per crate, and is titled by its crate names
/// (many groups share a licence). A named component opens with its name and
/// states its licence on a `Licence: ` line, or (Tililix) on its first line
/// of text.
fn parse_section(text: &'static str) -> Section {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    // i18n-ignore: marker written by scripts/notices.py
    let marker = "Licence: ";
    let licence = text
        .lines()
        .find_map(|l| l.strip_prefix(marker))
        .or_else(|| lines.map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or_default()
        .to_owned();
    if !first.starts_with(marker) {
        return Section {
            title: first.to_owned(),
            licence,
            crates: Vec::new(),
            text,
        };
    }
    let crates: Vec<_> = text
        .lines()
        // i18n-ignore: marker written by scripts/notices.py
        .skip_while(|l| !l.starts_with("Used by:"))
        .skip(1)
        .map_while(|l| l.strip_prefix("  "))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    Section {
        title: crates.join(", "),
        licence,
        crates,
        text,
    }
}

/// A row titled by `section` that opens its full licence text.
fn section_row(
    nav: &adw::NavigationView,
    title: &str,
    subtitle: &str,
    section: &Section,
) -> adw::ActionRow {
    let (page_title, text) = (section.title.clone(), section.text);
    push_row(nav, title, subtitle, move |_| text_page(&page_title, text))
}

/// A page showing `text` whole, selectable, in a monospace font.
fn text_page(title: &str, text: &str) -> adw::NavigationPage {
    let label = gtk4::Label::builder()
        .label(text)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .xalign(0.0)
        .valign(gtk4::Align::Start)
        .css_classes(["monospace"])
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    page(title, &label)
}

/// Thanks, Tililix's own licence, the components it is built with, then a row
/// opening the Rust crates grouped by licence.
fn licenses_page(nav: &adw::NavigationView, title: &str) -> adw::NavigationPage {
    let thanks = group(
        // Translators: [about] Licenses page › group title. Projects Tililix thanks. Max 30 chars.
        &gettext("Thanks"),
        // Translators: [about] Licenses page › Thanks group description. One warm sentence of gratitude to the projects listed below.
        &gettext("Tililix wouldn’t exist without these amazing projects."),
    );
    for (name, why, url) in [
        (
            // i18n-ignore: product name
            "Tilix",
            // Translators: [about] Licenses page › Thanks row subtitle. Tilix is the terminal Tililix succeeds and takes its layout and shortcuts from.
            gettext("The terminal that inspired Tililix"),
            "https://gnunn1.github.io/tilix-web/",
        ),
        (
            // i18n-ignore: product name
            "Ghostty",
            // Translators: [about] Licenses page › Thanks row subtitle. Ghostty is the reference terminal Tililix's engine is checked against.
            gettext("A reference for Tililix's terminal behaviour"),
            "https://ghostty.org",
        ),
    ] {
        let row = adw::ActionRow::builder()
            .title(name)
            .subtitle(why)
            .use_markup(false)
            .activatable(true)
            .build();
        row.add_suffix(&gtk4::Image::from_icon_name(
            "tililix-external-link-symbolic",
        ));
        row.connect_activated(move |r| crate::link_open::open(r, url));
        thanks.add(&row);
    }

    let (crates, components): (Vec<_>, Vec<_>) =
        sections().into_iter().partition(|s| !s.crates.is_empty());
    let mut components = components.into_iter();
    let own = group(
        // i18n-ignore: product name
        "Tililix",
        // Translators: [about] Licenses page › Tililix group description. Introduces Tililix's own licence, shown below.
        &gettext("Tililix is free software, released under this licence."),
    );
    if let Some(tililix) = components.next() {
        own.add(&section_row(nav, &tililix.licence, "", &tililix));
    }
    let bundled = group(
        // Translators: [about] Licenses page › group title. The libraries, fonts and artwork Tililix is made from, listed below with their licences. Max 40 chars.
        &gettext("Built With"),
        // Translators: [about] Licenses page › Built With group description. Describes the rows below.
        &gettext("Libraries, fonts and artwork shipped inside Tililix."),
    );
    for s in components {
        bundled.add(&section_row(nav, &s.title, &s.licence, &s));
    }

    let rust = group(
        "",
        // Translators: [about] Licenses page › description above the Rust Crates row. Describes what the row opens.
        &gettext("The open source Rust libraries Tililix is built with."),
    );
    let count =
        u32::try_from(crates.iter().map(|s| s.crates.len()).sum::<usize>()).unwrap_or(u32::MAX);
    // Translators: [about] Licenses page › row. Opens the licences of the Rust libraries Tililix uses. Max 30 chars.
    let rust_title = gettext("Rust Crates");
    let subtitle = ngettext_f(
        // Translators: [about] Licenses page › Rust Crates row subtitle. Counts the Rust libraries listed on the next page. {n}: how many Rust libraries, e.g. `170`.
        "{n} crate",
        "{n} crates",
        count,
        &[("n", &count)],
    );
    rust.add(&push_row(nav, &rust_title.clone(), &subtitle, move |nav| {
        crates_page(nav, &rust_title, &crates)
    }));
    groups_page(title, &[thanks, own, bundled, rust])
}

/// The crate groups under one heading per licence, licences sorted by name.
fn crates_page(nav: &adw::NavigationView, title: &str, crates: &[Section]) -> adw::NavigationPage {
    let mut by_licence = std::collections::BTreeMap::<&str, Vec<&Section>>::new();
    for s in crates {
        by_licence.entry(&s.licence).or_default().push(s);
    }
    let groups: Vec<_> = by_licence
        .into_iter()
        .map(|(licence, sections)| {
            let g = group(licence, "");
            for s in sections {
                g.add(&section_row(nav, &s.title, "", s));
            }
            g
        })
        .collect();
    groups_page(title, &groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `root` and every widget below it that is a `T`.
    fn count<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> usize {
        let mut n = usize::from(root.is::<T>());
        let mut child = root.first_child();
        while let Some(c) = child {
            n += count::<T>(&c);
            child = c.next_sibling();
        }
        n
    }

    #[test]
    fn notices_open_with_tililix_under_its_licence() {
        let all = sections();
        assert_eq!(
            (all[0].title.as_str(), all[0].licence.as_str()),
            ("Tililix", "MIT License")
        );
        assert!(all
            .iter()
            .all(|s| !s.title.is_empty() && !s.licence.is_empty()));
    }

    #[test]
    fn a_crate_group_is_titled_by_its_crates() {
        let s = parse_section("Licence: MIT License (MIT)\nUsed by:\n  euclid 0.22.14 - https://x\n  glib 0.21.0 - https://y\n\nCopyright");
        assert_eq!(
            (s.title.as_str(), s.licence.as_str()),
            ("euclid, glib", "MIT License (MIT)")
        );
        assert_eq!(s.crates, ["euclid", "glib"]);
    }

    #[test]
    #[ignore = "needs a display: run scripts/gtk-test.sh about"]
    fn about_dialog_presents_four_rows_and_a_licenses_page() {
        crate::test_display::init_test_display();
        let dialog = build();
        let parent = gtk4::Window::new();
        parent.present();
        dialog.present(Some(&parent));
        let content = dialog.child().expect("the navigation view");
        assert_eq!(count::<adw::ActionRow>(&content), 4);
        // The dialog sizes to the first page instead of collapsing to its header.
        let (_, natural, _, _) = content.measure(gtk4::Orientation::Vertical, 420);
        assert!(natural > 300, "natural height {natural}");
        let nav = adw::NavigationView::new();
        let licenses = licenses_page(&nav, "Licenses");
        assert!(count::<adw::PreferencesGroup>(licenses.upcast_ref()) == 4);
        let (_, natural, _, _) = licenses.measure(gtk4::Orientation::Vertical, 420);
        assert!(natural > 300, "licences page natural height {natural}");
    }
}
