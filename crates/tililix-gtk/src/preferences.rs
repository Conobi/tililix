//! Preferences dialog built on AdwPreferencesDialog.
//!
//! Presents a three-page dialog (Profiles, General, Keybindings) that
//! reads from and instant-applies changes to the live `Config`. The dialog
//! is created fresh each invocation — no persistent widget state.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

/// Derives dialog CSS colors from a color scheme's background and foreground.
///
/// GTK4 `@` named colors in user CSS providers don't dynamically follow
/// `StyleManager::set_color_scheme`, so we compute concrete values from the
/// default profile's color scheme — matching the terminal's own chrome.
fn build_dialog_css(scheme: &tililix_core::ColorScheme) -> String {
    let (br, bg, bb) = scheme.background.to_f64();
    let (fr, fg, fb) = scheme.foreground.to_f64();
    let dark = crate::renderer::is_dark_background(br, bg, bb);

    // Shift a color toward white (dark bg) or black (light bg) by `amount`.
    fn shift(c: f64, lighten: bool, amount: f64) -> f64 {
        if lighten {
            (c + amount).min(1.0)
        } else {
            (c - amount).max(0.0)
        }
    }

    let rgb = |r: f64, g: f64, b: f64| -> String {
        format!(
            "rgb({},{},{})",
            (r * 255.0) as u8,
            (g * 255.0) as u8,
            (b * 255.0) as u8,
        )
    };

    let rgba = |r: f64, g: f64, b: f64, a: f64| -> String {
        format!(
            "rgba({},{},{},{a:.2})",
            (r * 255.0) as u8,
            (g * 255.0) as u8,
            (b * 255.0) as u8,
        )
    };

    let base_bg = rgb(br, bg, bb);
    let base_fg = rgb(fr, fg, fb);
    let dialog_bg = rgb(
        shift(br, dark, 0.06),
        shift(bg, dark, 0.06),
        shift(bb, dark, 0.06),
    );
    let headerbar_bg = rgb(
        shift(br, dark, 0.03),
        shift(bg, dark, 0.03),
        shift(bb, dark, 0.03),
    );
    let view_bg = rgb(
        shift(br, !dark, 0.02),
        shift(bg, !dark, 0.02),
        shift(bb, !dark, 0.02),
    );
    let card_bg = if dark {
        rgba(1.0, 1.0, 1.0, 0.08)
    } else {
        rgba(1.0, 1.0, 1.0, 0.8)
    };
    let shade = if dark {
        rgba(0.0, 0.0, 0.0, 0.36)
    } else {
        rgba(0.0, 0.0, 0.0, 0.07)
    };

    format!(
        "dialog.preferences {{ \
             --window-bg-color: {base_bg}; \
             --window-fg-color: {base_fg}; \
             --view-bg-color: {view_bg}; \
             --view-fg-color: {base_fg}; \
             --headerbar-bg-color: {headerbar_bg}; \
             --headerbar-fg-color: {base_fg}; \
             --headerbar-backdrop-color: {base_bg}; \
             --headerbar-border-color: {base_fg}; \
             --headerbar-shade-color: {shade}; \
             --headerbar-darker-shade-color: {shade}; \
             --dialog-bg-color: {dialog_bg}; \
             --dialog-fg-color: {base_fg}; \
             --card-bg-color: {card_bg}; \
             --card-fg-color: {base_fg}; \
             --card-shade-color: {shade}; \
             --shade-color: {shade}; \
             --popover-bg-color: {dialog_bg}; \
             --popover-fg-color: {base_fg}; \
             color: {base_fg}; \
         }} \
         dialog.preferences sheet.background {{ \
             background-color: {dialog_bg}; \
         }} \
         dialog.preferences headerbar, \
         dialog.preferences headerbar:backdrop {{ \
             background: {headerbar_bg}; \
             color: {base_fg}; \
         }} \
         dialog.preferences headerbar button, \
         dialog.preferences headerbar .title {{ \
             color: {base_fg}; \
         }}",
    )
}

/// Resolves the default profile's color scheme.
fn resolve_default_scheme(config: &tililix_core::Config) -> tililix_core::ColorScheme {
    let scheme_name = config
        .profiles
        .get(&config.default_profile)
        .map(|p| p.color_scheme.as_str())
        .unwrap_or(tililix_core::DEFAULT_SCHEME);
    let (scheme, _) = tililix_core::resolve_color_scheme(scheme_name, &config.color_schemes);
    scheme.clone()
}

/// Presents the preferences dialog on the given window.
pub(crate) fn show_preferences(window: &crate::window::Window) {
    let app: crate::application::Application = window
        .application()
        .and_downcast::<crate::application::Application>()
        .expect("window always belongs to an Application");
    let config = app.config();

    let dialog = adw::PreferencesDialog::new();

    // Override the dialog's theme custom properties with colors derived
    // from the default profile's color scheme.
    let css = Rc::new(gtk4::CssProvider::new());
    let scheme = resolve_default_scheme(&config);
    css.load_from_string(&build_dialog_css(&scheme));
    let display = gtk4::prelude::WidgetExt::display(window.upcast_ref::<gtk4::Widget>());
    gtk4::style_context_add_provider_for_display(
        &display,
        css.as_ref(),
        gtk4::STYLE_PROVIDER_PRIORITY_USER + 2,
    );

    dialog.add(&build_profiles_page(&app, &config, &dialog, &css));
    dialog.add(&build_general_page(&app, &config));
    dialog.add(&build_keybindings_page());

    // Remove the dialog-specific provider when the dialog closes.
    let display_weak = display.downgrade();
    let css_close = Rc::clone(&css);
    dialog.connect_closed(move |_| {
        if let Some(display) = display_weak.upgrade() {
            gtk4::style_context_remove_provider_for_display(&display, css_close.as_ref());
        }
    });

    dialog.present(Some(window));
}

/// Applies a mutation to a named profile and persists the change.
fn update_profile_field(
    profile_name: &str,
    mutate: impl FnOnce(&mut tililix_core::Profile),
) -> bool {
    let Some(app) = gtk4::gio::Application::default()
        .and_then(|a| a.downcast::<crate::application::Application>().ok())
    else {
        return false;
    };
    let mut config = app.config();
    let Some(profile) = config.profiles.get_mut(profile_name) else {
        return false;
    };
    mutate(profile);
    app.apply_and_persist_config(config);
    true
}

/// Collects all available color scheme names (bundled + user-defined), sorted.
fn build_scheme_name_list(config: &tililix_core::Config) -> Vec<String> {
    let mut names: std::collections::HashSet<String> =
        config.color_schemes.keys().cloned().collect();
    for name in tililix_core::color_scheme::bundled_color_schemes().keys() {
        names.insert(name.to_string());
    }
    let mut sorted: Vec<String> = names.into_iter().collect();
    sorted.sort();
    sorted
}

/// Builds the Profiles page listing all configured profiles.
fn build_profiles_page(
    app: &crate::application::Application,
    config: &tililix_core::Config,
    dialog: &adw::PreferencesDialog,
    dialog_css: &Rc<gtk4::CssProvider>,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Profiles")
        .icon_name("system-users-symbolic")
        .build();

    let group = adw::PreferencesGroup::builder()
        .title("Profiles")
        .description("Manage terminal presets.")
        .build();

    let ordered = config.ordered_profile_names();

    // Track all star buttons so the click handler can update them in-place.
    let star_buttons: Rc<RefCell<Vec<(String, gtk4::Button)>>> = Rc::new(RefCell::new(Vec::new()));

    for name in &ordered {
        let Some(profile) = config.profiles.get(name) else {
            continue;
        };

        // Fix #1: build a meaningful subtitle instead of echoing the scheme name.
        let subtitle = {
            let font_info = format!("{} · {}pt", profile.font_family, profile.font_size as u32);
            if profile.color_scheme == *name {
                font_info
            } else {
                format!("{font_info} — {}", profile.color_scheme)
            }
        };

        let row = adw::ActionRow::builder()
            .title(name.as_str())
            .subtitle(&subtitle)
            .activatable(true)
            .build();

        // Fix #3: star toggle button on every row (not just the default).
        let star_icon = if *name == config.default_profile {
            "starred-symbolic"
        } else {
            "non-starred-symbolic"
        };
        let star_btn = gtk4::Button::from_icon_name(star_icon);
        star_btn.add_css_class("flat");
        star_btn.set_valign(gtk4::Align::Center);
        star_btn.set_tooltip_text(Some(if *name == config.default_profile {
            "Default profile"
        } else {
            "Set as default"
        }));
        {
            let profile_name_star = name.clone();
            let dialog_weak_star = dialog.downgrade();
            let app_ref = app.clone();
            let stars = Rc::clone(&star_buttons);
            let css_ref = Rc::clone(dialog_css);
            star_btn.connect_clicked(move |_btn| {
                let mut cfg = app_ref.config();
                if cfg.set_default_profile(&profile_name_star).is_ok() {
                    app_ref.apply_and_persist_config(cfg.clone());

                    // Reload dialog CSS for the new default profile's scheme.
                    let scheme = resolve_default_scheme(&cfg);
                    css_ref.load_from_string(&build_dialog_css(&scheme));

                    // Update all star icons in-place.
                    for (btn_name, btn) in stars.borrow().iter() {
                        if *btn_name == profile_name_star {
                            btn.set_icon_name("starred-symbolic");
                            btn.set_tooltip_text(Some("Default profile"));
                        } else {
                            btn.set_icon_name("non-starred-symbolic");
                            btn.set_tooltip_text(Some("Set as default"));
                        }
                    }
                    if let Some(dlg) = dialog_weak_star.upgrade() {
                        let toast = adw::Toast::new(&format!(
                            "\"{}\" is now the default profile",
                            profile_name_star
                        ));
                        toast.set_timeout(2);
                        dlg.add_toast(toast);
                    }
                }
            });
        }
        star_buttons
            .borrow_mut()
            .push((name.clone(), star_btn.clone()));
        row.add_prefix(&star_btn);

        // Mini palette strip: bg rounded rect with 8 ANSI color dots on top.
        let (scheme, _) =
            tililix_core::resolve_color_scheme(&profile.color_scheme, &config.color_schemes);
        let palette_colors: Vec<(f64, f64, f64)> =
            scheme.palette[0..8].iter().map(|c| c.to_f64()).collect();
        let bg_color = scheme.background.to_f64();
        let fg_color = scheme.foreground.to_f64();

        let dot_r = 3.0_f64;
        let dot_spacing = 10.0_f64;
        let dot_count = palette_colors.len();
        let strip_w = (dot_count as f64 * dot_spacing) + 4.0;
        let strip_h = 18.0_f64;

        let palette_strip = gtk4::DrawingArea::new();
        palette_strip.set_content_width(strip_w as i32);
        palette_strip.set_content_height(strip_h as i32);
        palette_strip.set_valign(gtk4::Align::Center);
        palette_strip.set_draw_func(move |_da, cr, w, h| {
            let w = w as f64;
            let h = h as f64;
            let radius = 4.0;

            // Rounded rectangle background.
            cr.new_sub_path();
            cr.arc(
                w - radius,
                radius,
                radius,
                -std::f64::consts::FRAC_PI_2,
                0.0,
            );
            cr.arc(
                w - radius,
                h - radius,
                radius,
                0.0,
                std::f64::consts::FRAC_PI_2,
            );
            cr.arc(
                radius,
                h - radius,
                radius,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            );
            cr.arc(
                radius,
                radius,
                radius,
                std::f64::consts::PI,
                3.0 * std::f64::consts::FRAC_PI_2,
            );
            cr.close_path();
            cr.set_source_rgb(bg_color.0, bg_color.1, bg_color.2);
            let _ = cr.fill_preserve();
            // 1px border so the strip is visible on dark backgrounds.
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.4);
            cr.set_line_width(1.0);
            let _ = cr.stroke();

            // Foreground color "Aa" text preview.
            cr.set_source_rgb(fg_color.0, fg_color.1, fg_color.2);
            cr.set_font_size(9.0);
            cr.move_to(3.0, 8.0);
            let _ = cr.show_text("Aa");

            // 8 ANSI color dots along the bottom.
            let dot_y = h - dot_r - 2.0;
            for (i, &(r, g, b)) in palette_colors.iter().enumerate() {
                let dot_x = (i as f64 * dot_spacing) + dot_r + 2.0;
                cr.arc(dot_x, dot_y, dot_r, 0.0, 2.0 * std::f64::consts::PI);
                cr.set_source_rgb(r, g, b);
                let _ = cr.fill();
            }
        });

        let chevron = gtk4::Image::from_icon_name("go-next-symbolic");
        row.add_suffix(&palette_strip);
        row.add_suffix(&chevron);

        let dialog_weak = dialog.downgrade();
        let profile_name = name.clone();
        let app_clone = app.clone();
        row.connect_activated(move |_| {
            let Some(dialog) = dialog_weak.upgrade() else {
                return;
            };
            let config = app_clone.config();
            let subpage = build_profile_editor(&profile_name, &config, &dialog);
            dialog.push_subpage(&subpage);
        });

        group.add(&row);
    }

    // Fix #4: Add Profile button with proper margin and styling.
    let add_btn = gtk4::Button::builder()
        .label("Add Profile")
        .halign(gtk4::Align::Start)
        .margin_top(12)
        .build();
    add_btn.add_css_class("pill");

    let app_weak = app.downgrade();
    let dialog_weak = dialog.downgrade();
    add_btn.connect_clicked(move |_| {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let mut config = app.config();
        let default = config
            .profiles
            .get(&config.default_profile)
            .cloned()
            .unwrap_or_default();
        let name = config.unique_profile_name("Profile");
        if config.add_profile(name, default).is_ok() {
            app.apply_and_persist_config(config);
        }
        if let Some(dlg) = dialog_weak.upgrade() {
            dlg.close();
        }
        if let Some(win) = app.active_window() {
            if let Some(win) = win.downcast_ref::<crate::window::Window>() {
                show_preferences(win);
            }
        }
    });

    group.add(&add_btn);
    page.add(&group);
    page
}

/// Builds a profile editor subpage with grouped settings and instant-apply.
fn build_profile_editor(
    profile_name: &str,
    config: &tililix_core::Config,
    dialog: &adw::PreferencesDialog,
) -> adw::NavigationPage {
    let profile = config
        .profiles
        .get(profile_name)
        .cloned()
        .unwrap_or_default();
    let is_default = profile_name == config.default_profile;

    let current_name: Rc<RefCell<String>> = Rc::new(RefCell::new(profile_name.to_string()));

    let prefs_page = adw::PreferencesPage::new();

    // ── General group ────────────────────────────────────────────────
    let general_group = adw::PreferencesGroup::builder().title("General").build();

    let name_row = adw::EntryRow::builder().title("Name").build();
    name_row.set_text(profile_name);

    {
        let current_name = Rc::clone(&current_name);
        let dialog_weak = dialog.downgrade();
        name_row.connect_apply(move |row| {
            let new_name = row.text().trim().to_string();
            let old_name = current_name.borrow().clone();
            if new_name.is_empty() || new_name == old_name {
                row.set_text(&old_name);
                return;
            }
            let Some(app) = gtk4::gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            else {
                return;
            };
            let mut cfg = app.config();
            if cfg.rename_profile_config(&old_name, &new_name).is_err() {
                log::warn!("profile rename failed: {old_name} -> {new_name}");
                row.set_text(&old_name);
                return;
            }
            let _ = app
                .workspace()
                .borrow_mut()
                .rename_profile(&old_name, &new_name);
            app.apply_and_persist_config(cfg);
            *current_name.borrow_mut() = new_name.clone();
            if let Some(dlg) = dialog_weak.upgrade() {
                if let Some(nav_page) = dlg.visible_page().and_then(|w| {
                    w.ancestor(adw::NavigationPage::static_type())
                        .and_then(|a| a.downcast::<adw::NavigationPage>().ok())
                }) {
                    nav_page.set_title(&new_name);
                }
            }
        });
    }

    general_group.add(&name_row);

    // Fix #8: removed the Default Profile switch — the star button in the
    // list page handles this now.

    prefs_page.add(&general_group);

    // ── Font group ───────────────────────────────────────────────────
    // Fix #6: use GtkFontDialogButton instead of separate family entry + size spin.
    let font_group = adw::PreferencesGroup::builder().title("Font").build();

    let font_row = adw::ActionRow::builder()
        .title("Font")
        .subtitle("Typeface and size for this profile.")
        .build();

    let font_dialog = gtk4::FontDialog::new();
    let font_desc = gtk4::pango::FontDescription::from_string(&format!(
        "{} {}",
        profile.font_family, profile.font_size
    ));
    let font_btn = gtk4::FontDialogButton::new(Some(font_dialog));
    font_btn.set_font_desc(&font_desc);
    font_btn.set_valign(gtk4::Align::Center);

    {
        let current_name = Rc::clone(&current_name);
        font_btn.connect_font_desc_notify(move |btn| {
            let name = current_name.borrow().clone();
            if let Some(desc) = btn.font_desc() {
                let family = desc.family().map(|f| f.to_string()).unwrap_or_default();
                let size = desc.size() as f64 / gtk4::pango::SCALE as f64;
                if !family.is_empty() && size > 0.0 {
                    update_profile_field(&name, |p| {
                        p.font_family = family;
                        p.font_size = size;
                    });
                }
            }
        });
    }

    font_row.add_suffix(&font_btn);
    font_group.add(&font_row);
    prefs_page.add(&font_group);

    // ── Appearance group ─────────────────────────────────────────────
    let appearance_group = adw::PreferencesGroup::builder().title("Appearance").build();

    // Color Scheme combo with palette preview in the dropdown.
    let scheme_names = build_scheme_name_list(config);
    let scheme_strs: Vec<&str> = scheme_names.iter().map(String::as_str).collect();
    let scheme_list = gtk4::StringList::new(&scheme_strs);
    let scheme_row = adw::ComboRow::new();
    scheme_row.set_title("Color Scheme");
    scheme_row.set_subtitle("The color palette for this terminal.");
    scheme_row.set_model(Some(&scheme_list));
    if let Some(idx) = scheme_names.iter().position(|n| *n == profile.color_scheme) {
        scheme_row.set_selected(idx as u32);
    }

    // Custom factory for the dropdown popup: scheme name + mini palette.
    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk4::ListItem>().expect("ListItem");
        let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        hbox.set_margin_start(6);
        hbox.set_margin_end(6);
        hbox.set_margin_top(4);
        hbox.set_margin_bottom(4);
        let label = gtk4::Label::new(None);
        label.set_halign(gtk4::Align::Start);
        label.set_hexpand(true);
        hbox.append(&label);
        let swatch = gtk4::DrawingArea::new();
        swatch.set_content_width(60);
        swatch.set_content_height(14);
        swatch.set_valign(gtk4::Align::Center);
        hbox.append(&swatch);
        item.set_child(Some(&hbox));
    });
    let config_schemes = config.color_schemes.clone();
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk4::ListItem>().expect("ListItem");
        let Some(obj) = item.item().and_downcast::<gtk4::StringObject>() else {
            return;
        };
        let scheme_name = obj.string().to_string();
        let Some(hbox) = item.child().and_downcast::<gtk4::Box>() else {
            return;
        };
        if let Some(label) = hbox.first_child().and_downcast::<gtk4::Label>() {
            label.set_text(&scheme_name);
        }
        if let Some(swatch) = hbox.last_child().and_downcast::<gtk4::DrawingArea>() {
            let (scheme, _) = tililix_core::resolve_color_scheme(&scheme_name, &config_schemes);
            let bg = scheme.background.to_f64();
            let palette: Vec<(f64, f64, f64)> =
                scheme.palette[0..8].iter().map(|c| c.to_f64()).collect();
            swatch.set_draw_func(move |_da, cr, w, h| {
                let w = w as f64;
                let h = h as f64;
                let radius = 3.0;
                cr.new_sub_path();
                cr.arc(
                    w - radius,
                    radius,
                    radius,
                    -std::f64::consts::FRAC_PI_2,
                    0.0,
                );
                cr.arc(
                    w - radius,
                    h - radius,
                    radius,
                    0.0,
                    std::f64::consts::FRAC_PI_2,
                );
                cr.arc(
                    radius,
                    h - radius,
                    radius,
                    std::f64::consts::FRAC_PI_2,
                    std::f64::consts::PI,
                );
                cr.arc(
                    radius,
                    radius,
                    radius,
                    std::f64::consts::PI,
                    3.0 * std::f64::consts::FRAC_PI_2,
                );
                cr.close_path();
                cr.set_source_rgb(bg.0, bg.1, bg.2);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(0.5, 0.5, 0.5, 0.3);
                cr.set_line_width(0.5);
                let _ = cr.stroke();
                let dot_r = 2.0;
                let dot_y = h / 2.0;
                let spacing = (w - 4.0) / 8.0;
                for (i, &(r, g, b)) in palette.iter().enumerate() {
                    let x = (i as f64 * spacing) + spacing / 2.0 + 2.0;
                    cr.arc(x, dot_y, dot_r, 0.0, 2.0 * std::f64::consts::PI);
                    cr.set_source_rgb(r, g, b);
                    let _ = cr.fill();
                }
            });
        }
    });
    scheme_row.set_list_factory(Some(&factory));

    {
        let current_name = Rc::clone(&current_name);
        let scheme_names_clone = scheme_names.clone();
        scheme_row.connect_selected_notify(move |row| {
            let idx = row.selected() as usize;
            if let Some(scheme) = scheme_names_clone.get(idx) {
                let name = current_name.borrow().clone();
                let scheme = scheme.clone();
                update_profile_field(&name, |p| p.color_scheme = scheme);
            }
        });
    }

    appearance_group.add(&scheme_row);

    // Cursor Shape combo — Fix #7: add subtitle.
    let cursor_labels = ["block", "bar", "underline"];
    let cursor_list = gtk4::StringList::new(&cursor_labels);
    let cursor_row = adw::ComboRow::new();
    cursor_row.set_title("Cursor Shape");
    cursor_row.set_subtitle("How the text cursor appears.");
    cursor_row.set_model(Some(&cursor_list));
    let cursor_idx = match profile.cursor_style {
        tililix_core::CursorStyle::Block => 0,
        tililix_core::CursorStyle::Bar => 1,
        tililix_core::CursorStyle::Underline => 2,
        _ => 1,
    };
    cursor_row.set_selected(cursor_idx);

    {
        let current_name = Rc::clone(&current_name);
        cursor_row.connect_selected_notify(move |row| {
            let style = match row.selected() {
                0 => tililix_core::CursorStyle::Block,
                2 => tililix_core::CursorStyle::Underline,
                _ => tililix_core::CursorStyle::Bar,
            };
            let name = current_name.borrow().clone();
            update_profile_field(&name, |p| p.cursor_style = style);
        });
    }

    appearance_group.add(&cursor_row);

    // Context Tint Strength — Fix #7: add subtitle.
    let tint_row = adw::ActionRow::builder()
        .title("Context Tint Strength")
        .subtitle("How strongly a session color tints the background.")
        .build();
    let tint_scale = gtk4::Scale::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .width_request(200)
        .draw_value(true)
        .value_pos(gtk4::PositionType::Right)
        .build();
    tint_scale.set_range(0.0, 1.0);
    tint_scale.set_increments(0.05, 0.1);
    tint_scale.set_value(f64::from(profile.context_tint));

    {
        let current_name = Rc::clone(&current_name);
        tint_scale.connect_value_changed(move |s| {
            let name = current_name.borrow().clone();
            let val = s.value() as f32;
            update_profile_field(&name, |p| p.context_tint = val);
        });
    }

    tint_row.add_suffix(&tint_scale);
    appearance_group.add(&tint_row);
    prefs_page.add(&appearance_group);

    // ── Shell group — Fix #7: add subtitles ──────────────────────────
    let shell_group = adw::PreferencesGroup::builder().title("Shell").build();

    let shell_row = adw::EntryRow::builder().title("Command").build();
    if !profile.shell.is_empty() {
        shell_row.set_text(&profile.shell);
    }
    shell_row.set_input_purpose(gtk4::InputPurpose::Terminal);

    {
        let current_name = Rc::clone(&current_name);
        shell_row.connect_apply(move |row| {
            let name = current_name.borrow().clone();
            let cmd = row.text().to_string();
            update_profile_field(&name, |p| p.shell = cmd);
        });
    }

    shell_group.add(&shell_row);

    let cwd_row = adw::EntryRow::builder().title("Working Directory").build();
    if !profile.working_directory.is_empty() {
        cwd_row.set_text(&profile.working_directory);
    }

    {
        let current_name = Rc::clone(&current_name);
        cwd_row.connect_apply(move |row| {
            let name = current_name.borrow().clone();
            let dir = row.text().to_string();
            update_profile_field(&name, |p| p.working_directory = dir);
        });
    }

    shell_group.add(&cwd_row);
    prefs_page.add(&shell_group);

    // ── Terminal group — Fix #7: add subtitle ────────────────────────
    let terminal_group = adw::PreferencesGroup::builder().title("Terminal").build();

    let scrollback_adj = gtk4::Adjustment::new(
        profile.scrollback_lines as f64,
        0.0,
        500_000.0,
        1000.0,
        10_000.0,
        0.0,
    );
    let scrollback_row = adw::SpinRow::new(Some(&scrollback_adj), 1.0, 0);
    scrollback_row.set_title("Scrollback Lines");
    scrollback_row.set_subtitle("Lines of history kept in memory. 0 for unlimited.");

    {
        let current_name = Rc::clone(&current_name);
        scrollback_row.connect_value_notify(move |row| {
            let name = current_name.borrow().clone();
            let lines = row.value() as usize;
            update_profile_field(&name, |p| p.scrollback_lines = lines);
        });
    }

    terminal_group.add(&scrollback_row);
    prefs_page.add(&terminal_group);

    // ── Bottom actions ───────────────────────────────────────────────
    let actions_group = adw::PreferencesGroup::new();
    let actions_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk4::Align::Center)
        .margin_top(12)
        .build();

    let clone_btn = gtk4::Button::builder().label("Clone Profile").build();
    clone_btn.add_css_class("pill");

    {
        let current_name = Rc::clone(&current_name);
        let dialog_weak = dialog.downgrade();
        clone_btn.connect_clicked(move |_| {
            let old_name = current_name.borrow().clone();
            let Some(app) = gtk4::gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            else {
                return;
            };
            let mut cfg = app.config();
            let new_name = match cfg.clone_profile(&old_name) {
                Ok(n) => n,
                Err(e) => {
                    log::warn!("clone profile failed: {e}");
                    return;
                }
            };
            app.apply_and_persist_config(cfg.clone());
            let Some(dlg) = dialog_weak.upgrade() else {
                return;
            };
            dlg.pop_subpage();
            let subpage = build_profile_editor(&new_name, &cfg, &dlg);
            dlg.push_subpage(&subpage);
        });
    }

    actions_box.append(&clone_btn);

    let delete_btn = gtk4::Button::builder().label("Delete Profile").build();
    delete_btn.add_css_class("pill");
    delete_btn.add_css_class("destructive-action");
    if is_default {
        delete_btn.set_sensitive(false);
    }

    {
        let current_name = Rc::clone(&current_name);
        let dialog_weak = dialog.downgrade();
        delete_btn.connect_clicked(move |_| {
            let name = current_name.borrow().clone();
            let Some(app) = gtk4::gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            else {
                return;
            };
            let mut cfg = app.config();
            let default = cfg.default_profile.clone();
            let _ = app.workspace().borrow_mut().rename_profile(&name, &default);
            if cfg.delete_profile(&name).is_err() {
                log::warn!("delete profile failed: {name}");
                return;
            }
            app.apply_and_persist_config(cfg);
            if let Some(dlg) = dialog_weak.upgrade() {
                dlg.pop_subpage();
            }
        });
    }

    actions_box.append(&delete_btn);
    actions_group.add(&actions_box);
    prefs_page.add(&actions_group);

    // Wrap in a ToolbarView with a header bar so the back button appears.
    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&prefs_page));

    adw::NavigationPage::new(&toolbar, profile_name)
}

/// Builds the General page with window-level settings.
fn build_general_page(
    app: &crate::application::Application,
    config: &tililix_core::Config,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("General")
        .icon_name("preferences-system-symbolic")
        .build();

    // --- Window group ---
    let window_group = adw::PreferencesGroup::builder().title("Window").build();

    // Fix #7: add subtitle.
    let opacity_row = adw::ActionRow::builder()
        .title("Background Opacity")
        .subtitle("How transparent the window is.")
        .build();

    let scale = gtk4::Scale::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .width_request(200)
        .draw_value(true)
        .value_pos(gtk4::PositionType::Right)
        .build();
    scale.set_range(0.0, 1.0);
    scale.set_increments(0.01, 0.1);
    scale.set_value(config.appearance.background_opacity);

    let app_weak = app.downgrade();
    scale.connect_value_changed(move |s| {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let mut config = app.config();
        config.appearance.background_opacity = s.value();
        app.apply_and_persist_config(config);
    });

    opacity_row.add_suffix(&scale);
    window_group.add(&opacity_row);
    page.add(&window_group);

    // --- Context Indicators group ---
    let context_group = adw::PreferencesGroup::builder()
        .title("Context Indicators")
        .description("Visual cues for session identity.")
        .build();

    // Fix #7: add subtitle.
    let border_row = adw::SwitchRow::builder()
        .title("Inner Border")
        .subtitle("Colored line around panes with a session color.")
        .active(config.appearance.context_border)
        .build();

    let app_weak2 = app.downgrade();
    border_row.connect_active_notify(move |row| {
        let Some(app) = app_weak2.upgrade() else {
            return;
        };
        let mut config = app.config();
        config.appearance.context_border = row.is_active();
        app.apply_and_persist_config(config);
    });

    context_group.add(&border_row);
    page.add(&context_group);

    page
}

/// Builds the Keybindings page placeholder.
fn build_keybindings_page() -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Keybindings")
        .icon_name("preferences-desktop-keyboard-symbolic")
        .build();

    let group = adw::PreferencesGroup::builder()
        .title("Keybindings")
        .description("Keybinding editor coming soon.")
        .build();

    page.add(&group);
    page
}
