//! The content shared by the paste, clipboard and link-open dialogs: the
//! untrusted text in a scrolled monospace frame, then the dialog's body.

use gtk4::prelude::*;

/// A dialog's extra child and its preview label.
pub(crate) struct PreviewBox {
    /// The vertical box to give `AlertDialog::set_extra_child`; callers
    /// append their own rows (a check button, a note) after the body.
    pub(crate) root: gtk4::Box,
    /// The text shown; callers that update the preview set its text.
    pub(crate) text: gtk4::Label,
}

/// `text` (already escaped by the caller when untrusted) in a scrolled
/// frame at most 200 px tall, then `body` under it. The dialog's own body
/// must stay empty: `AlertDialog` always puts it above the extra child. The
/// label is selectable for copying by hand but never focusable: focus
/// landing in it would select the text, which sets the primary selection to
/// untrusted content.
pub(crate) fn preview_box(text: &str, body: Option<&str>) -> PreviewBox {
    let label = gtk4::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.set_margin_top(6);
    label.set_margin_bottom(6);
    label.set_margin_start(8);
    label.set_margin_end(8);
    label.set_selectable(true);
    label.set_focusable(false);
    label.add_css_class("monospace");
    label.add_css_class("dim-label");

    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_child(Some(&label));
    scrolled.set_max_content_height(200);
    scrolled.set_propagate_natural_height(true);
    scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

    let frame = gtk4::Frame::new(None);
    frame.set_child(Some(&scrolled));

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    root.set_margin_start(12);
    root.set_margin_end(12);
    // AlertDialog sizes itself to its buttons; a minimum width on the
    // content is the only way to widen it.
    root.set_width_request(460);
    root.append(&frame);
    if let Some(body) = body {
        let body = gtk4::Label::new(Some(body));
        body.set_wrap(true);
        body.set_xalign(0.0);
        root.append(&body);
    }
    PreviewBox { root, text: label }
}
