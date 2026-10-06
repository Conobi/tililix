//! The desktop accent colour, read from libadwaita for the `System` setting.

use tililix_core::accent::Rgb;

/// libadwaita's resolved accent: the user's GNOME accent where the platform
/// exposes one, else libadwaita's default blue.
pub(crate) fn system_rgb() -> Rgb {
    let rgba = libadwaita::StyleManager::default().accent_color_rgba();
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    (byte(rgba.red()), byte(rgba.green()), byte(rgba.blue()))
}
