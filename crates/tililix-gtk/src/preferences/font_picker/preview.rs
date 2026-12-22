//! The picker's preview: the sample text drawn by the pane renderer through a `PaneSurface`
//! and an `InlinePresenter` with a font system of its own, from a static snapshot (no PTY,
//! no terminal runtime).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use tililix_i18n::gettext;
use tililix_render::compat::Snapshot;
use tililix_render::preview::{FONT_PREVIEW_COLS, FONT_PREVIEW_ROWS, FONT_PREVIEW_SAMPLE};
use tililix_render::types::{
    CursorStyle, FontRenderOptions, FrameParams, SearchColors, SrgbAlpha, UnfocusedEffects,
};

use crate::font_request::FontRequest;
use crate::pane_surface::{PaneSurface, SurfaceGeometry};
use crate::presenter::{FontState, InlinePresenter, Presenter};

/// Shared by the surface's callbacks, the coalescing idle and the reload hook. It holds no
/// widget, so the surface owning it through its frame func makes no cycle.
struct PreviewState {
    snapshot: Snapshot,
    background: SrgbAlpha,
    /// The newest request, waiting for the idle.
    pending: RefCell<Option<FontRequest>>,
    /// An idle is queued to apply `pending`.
    queued: Cell<bool>,
    /// The request the presenter holds and the scale it was applied at.
    applied: RefCell<Option<(FontRequest, f64)>>,
    font: Cell<Option<FontState>>,
    /// Requests handed to the presenter, accepted or refused.
    #[cfg(test)]
    applies: Cell<u32>,
}

/// The picker's sample drawn by the pane renderer with a private `FontSystem`. Dropping it
/// with its dialog drops the surface, whose presenter then deletes the private atlases.
pub(super) struct FontPreview {
    surface: PaneSurface,
    state: Rc<PreviewState>,
    /// Rebuilds the private font system after a fontconfig change; dropped with the preview.
    _fontconfig: crate::subscribers::Subscription,
}

impl FontPreview {
    /// The sample in `scheme`'s colours, blank until the first `set_request`. Loads a font
    /// configuration (tens of ms): build one per picker, never one per selection. Follows
    /// fontconfig changes on its own (the app's reload only reaches panes).
    pub(super) fn new(scheme: &tililix_core::ColorScheme) -> Self {
        let app = crate::gl_context::app_gl()
            .expect("Application::startup creates the GL context before any window");
        let surface = PaneSurface::new(Box::new(InlinePresenter::with_own_fonts(app)));
        surface.set_cursor_from_name(None);
        surface.set_vexpand(false);
        surface.update_property(&[gtk4::accessible::Property::Label(&gettext(
            // Translators: [a11y-name] Font dialog › Preview. Read by screen readers: sample terminal text drawn in the selected font. Max 30 chars.
            "Font preview",
        ))]);
        let bg = scheme.background;
        let background = SrgbAlpha {
            rgb: [bg.r, bg.g, bg.b],
            alpha: 1.0,
        };
        surface.set_fallback_background(background);
        let state = Rc::new(PreviewState {
            snapshot: sample_snapshot(scheme),
            background,
            pending: RefCell::new(None),
            queued: Cell::new(false),
            applied: RefCell::new(None),
            font: Cell::new(None),
            #[cfg(test)]
            applies: Cell::new(0),
        });
        let frame_state = Rc::clone(&state);
        surface.set_frame_func(move |surface, presenter| {
            draw(&frame_state, surface.geometry(), presenter);
        });
        let geometry_state = Rc::downgrade(&state);
        surface.set_geometry_func(move |surface, geometry| {
            if let Some(state) = geometry_state.upgrade() {
                follow_scale(&state, surface, geometry);
            }
        });
        let fontconfig = {
            let (state, surface) = (Rc::downgrade(&state), surface.downgrade());
            crate::application::on_fontconfig_change(move || {
                if let (Some(state), Some(surface)) = (state.upgrade(), surface.upgrade()) {
                    reload(&state, &surface);
                }
            })
        };
        Self {
            surface,
            state,
            _fontconfig: fontconfig,
        }
    }

    /// The widget to pack; its height follows the sample's rows at the applied font.
    pub(super) fn widget(&self) -> &gtk4::Widget {
        self.surface.upcast_ref()
    }

    /// Draws `request` from the next idle. Requests made before it runs replace each other,
    /// so holding Down through the list loads only the last family.
    pub(super) fn set_request(&self, request: FontRequest) {
        queue(&self.state, &self.surface, request);
    }
}

/// A terminal of the sample's size in `scheme`'s colours (set as a pane's are), fed the
/// sample once.
fn sample_snapshot(scheme: &tililix_core::ColorScheme) -> Snapshot {
    let mut terminal = tililix_term::term::Term::new(tililix_term::term::TermConfig::test(
        FONT_PREVIEW_ROWS as u16,
        FONT_PREVIEW_COLS as u16,
    ))
    .expect("a terminal of the preview's fixed size");
    let colors = tililix_core::ColorConfig {
        foreground: scheme.foreground,
        background: scheme.background,
        cursor: scheme.cursor,
        palette: scheme.palette,
    };
    crate::terminal_widget::write_terminal_colors(&mut terminal, &colors);
    terminal.feed(FONT_PREVIEW_SAMPLE);
    let mut snapshot = Snapshot::new();
    let report = snapshot
        .frame_mut()
        .begin(
            terminal.engine_mut().frame_inputs(0),
            tililix_engine::readers::frame::ViewRequest::follow(FONT_PREVIEW_ROWS as u16),
        )
        .expect("the preview's fixed size is a valid window")
        .complete();
    snapshot.finish(&report);
    snapshot
}

/// Stores `request` and queues one idle to apply the newest stored request.
fn queue(state: &Rc<PreviewState>, surface: &PaneSurface, request: FontRequest) {
    *state.pending.borrow_mut() = Some(request);
    if state.queued.replace(true) {
        return;
    }
    let (state, surface) = (Rc::downgrade(state), surface.downgrade());
    glib::idle_add_local_once(move || {
        let (Some(state), Some(surface)) = (state.upgrade(), surface.upgrade()) else {
            return;
        };
        state.queued.set(false);
        let request = state.pending.borrow_mut().take();
        if let Some(request) = request {
            apply(&state, &surface, request);
        }
    });
}

/// Hands `request` to the presenter at the surface's scale and sizes the surface to the
/// sample's rows; the same request at the same scale does nothing. A refused font keeps the
/// previous one and is logged.
fn apply(state: &PreviewState, surface: &PaneSurface, request: FontRequest) {
    let scale = current_scale(surface);
    if state.applied.borrow().as_ref() == Some(&(request.clone(), scale)) {
        return;
    }
    #[cfg(test)]
    state.applies.set(state.applies.get() + 1);
    let ctx = surface.pango_context();
    let spec = request.spec(
        pangocairo::functions::context_get_resolution(&ctx),
        scale,
        1.0,
        FontRenderOptions::from_context(&ctx),
    );
    match surface.with_presenter(|p| p.set_font(&spec, &request.features, request.ligatures)) {
        Ok(font) => {
            state.font.set(Some(font));
            let (_, cell_height) = font.metrics.logical(scale);
            surface.set_size_request(-1, (cell_height * FONT_PREVIEW_ROWS as f64).ceil() as i32);
            surface.queue_draw();
        }
        Err(err) => log::warn!(
            "font preview: cannot load {}: {err}",
            tililix_render::text::display_safe(&request.family)
        ),
    }
    *state.applied.borrow_mut() = Some((request, scale));
}

/// Fonts were installed or removed: the private system is rebuilt and the held request
/// applied again on it.
fn reload(state: &PreviewState, surface: &PaneSurface) {
    surface.with_presenter(|p| p.fontconfig_changed());
    state.font.set(None);
    let applied = state.applied.borrow_mut().take();
    if let Some((request, _)) = applied {
        apply(state, surface, request);
    }
}

/// The surface's fractional scale once it has a geometry, else its integer scale factor.
fn current_scale(surface: &PaneSurface) -> f64 {
    let scale = surface.geometry().scale;
    if scale > 0.0 {
        scale
    } else {
        f64::from(surface.scale_factor())
    }
}

/// A scale change applies the held request again at the new scale, from an idle (this runs
/// inside size allocation); a pending request will be applied at it anyway.
fn follow_scale(state: &Rc<PreviewState>, surface: &PaneSurface, geometry: SurfaceGeometry) {
    if state.pending.borrow().is_some() {
        return;
    }
    let applied = state.applied.borrow().clone();
    if let Some((request, scale)) = applied {
        if scale != geometry.scale {
            queue(state, surface, request);
        }
    }
}

/// Inside the surface's `snapshot()`: draws the static sample once a font was applied.
fn draw(state: &PreviewState, geometry: SurfaceGeometry, presenter: &mut dyn Presenter) {
    let Some(font) = state.font.get() else {
        return;
    };
    let ligatures = state
        .applied
        .borrow()
        .as_ref()
        .is_none_or(|(request, _)| request.ligatures);
    presenter.frame(
        &state.snapshot,
        &preview_params(geometry, font, state.background, ligatures),
    );
}

/// The params of a focused pane with its cursor hidden, cleared to the opaque scheme
/// background: no shader, opacity, context tint or selection.
fn preview_params(
    geometry: SurfaceGeometry,
    font: FontState,
    background: SrgbAlpha,
    ligatures: bool,
) -> FrameParams {
    FrameParams {
        size_px: geometry.size_px,
        scale: geometry.scale,
        top_inset_px: 0,
        focused: true,
        cursor_visible: false,
        cursor_style: CursorStyle::Block,
        selection_color: SrgbAlpha {
            rgb: [0, 0, 0],
            alpha: 0.0,
        },
        hovered_url: Vec::new(),
        unfocused: UnfocusedEffects::default(),
        background,
        ligatures,
        feature_set: font.feature_set,
        preedit: None,
        search_colors: SearchColors::default(),
        shader: None,
    }
}

#[cfg(test)]
impl FontPreview {
    /// Requests handed to the presenter so far.
    pub(super) fn applies(&self) -> u32 {
        self.state.applies.get()
    }

    /// The family of the request the presenter holds.
    pub(super) fn applied_family(&self) -> Option<String> {
        self.state
            .applied
            .borrow()
            .as_ref()
            .map(|(request, _)| request.family.clone())
    }

    /// Entries of the preview's own font system.
    pub(super) fn font_entries(&self) -> Option<usize> {
        self.surface.with_presenter(|p| p.font_entries())
    }

    /// The grid the presenter draws with.
    pub(super) fn grid_id(&self) -> Option<tililix_render::types::GridId> {
        self.surface.with_presenter(|p| p.grid_id())
    }

    /// The presenter's frame counters.
    pub(super) fn counters(&self) -> crate::presenter::PresenterCounters {
        self.surface.with_presenter(|p| p.counters())
    }

    /// Runs the fontconfig hook as a font installation would.
    pub(super) fn simulate_fontconfig_change(&self) {
        reload(&self.state, &self.surface);
    }

    /// The newest frame.
    pub(super) fn latest(&self) -> Option<gdk4::Texture> {
        self.surface.with_presenter(|p| p.latest())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::testing::scheme;
    use super::*;
    use crate::presenter::test_support::pump_until;
    use tililix_render::types::{CellMetrics, FeatureSetId};

    /// Fira Code-like request for `family`: 12 pt, 400/700, no feature switch.
    fn request(family: &str) -> FontRequest {
        FontRequest {
            family: family.to_owned(),
            points: 12.0,
            weight: Some(400),
            bold_weight: Some(700),
            features: Vec::new(),
            ligatures: true,
        }
    }

    /// Bottom-right pixel of `texture` as premultiplied RGBA8, in the colour state the frame
    /// was declared in (direct frames are linear).
    fn last_pixel(texture: &gdk4::Texture) -> [u8; 4] {
        let mut downloader = gdk4::TextureDownloader::new(texture);
        downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = downloader.download_bytes();
        let (w, h) = (texture.width() as usize, texture.height() as usize);
        let i = (h - 1) * stride + (w - 1) * 4;
        [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
    }

    /// The 8-bit value an sRGB channel `c` is stored as in a frame declared `linear` or not.
    fn stored(c: u8, linear: bool) -> u8 {
        if !linear {
            return c;
        }
        let v = f64::from(c) / 255.0;
        let l = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        (l * 255.0).round() as u8
    }

    /// A window showing `preview`, wide enough for its 48 columns.
    fn show(preview: &FontPreview) -> gtk4::Window {
        let window = gtk4::Window::new();
        window.set_default_size(640, 300);
        window.set_child(Some(preview.widget()));
        window.present();
        window
    }

    #[test]
    fn preview_params_draw_no_cursor_shader_or_translucency() {
        let geometry = SurfaceGeometry {
            size_px: (480, 200),
            scale: 1.5,
            top_inset_px: 0,
        };
        let font = FontState {
            metrics: CellMetrics::default(),
            feature_set: FeatureSetId(3),
        };
        let background = SrgbAlpha {
            rgb: [1, 2, 3],
            alpha: 1.0,
        };
        let p = preview_params(geometry, font, background, false);
        assert_eq!((p.size_px, p.scale, p.top_inset_px), ((480, 200), 1.5, 0));
        assert!(p.focused && !p.cursor_visible);
        assert!(p.shader.is_none() && p.preedit.is_none() && p.hovered_url.is_empty());
        assert_eq!(p.background, background);
        assert_eq!((p.ligatures, p.feature_set), (false, FeatureSetId(3)));
        assert_eq!(p.unfocused, UnfocusedEffects::default());
        assert_eq!(p.selection_color.alpha, 0.0);
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_preview_coalesces"]
    fn font_picker_preview_coalesces_requests() {
        crate::test_display::init_test_display_with_test_fonts();
        let preview = FontPreview::new(&scheme());
        for family in ["Fira Code", "Fira Mono", "Cascadia Code"]
            .iter()
            .cycle()
            .take(20)
        {
            preview.set_request(request(family));
        }
        assert_eq!(preview.applies(), 0, "nothing before the idle");
        assert!(pump_until(Duration::from_secs(2), || preview.applies() > 0));
        assert_eq!(preview.applies(), 1, "one idle for twenty requests");
        assert_eq!(preview.applied_family().as_deref(), Some("Fira Mono"));
        preview.set_request(request("Fira Mono"));
        // Any idle the unchanged request queued is already due: one drain runs it.
        let ctx = glib::MainContext::default();
        for _ in 0..500 {
            if !ctx.iteration(false) {
                break;
            }
        }
        assert_eq!(preview.applies(), 1, "an unchanged request loads nothing");
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_preview_draws"]
    fn font_picker_preview_draws_the_sample_in_the_scheme() {
        crate::test_display::init_test_display_with_test_fonts();
        let scheme = scheme();
        let preview = FontPreview::new(&scheme);
        let window = show(&preview);
        preview.set_request(request("Fira Code"));
        assert!(
            pump_until(Duration::from_secs(5), || preview.counters().renders > 0),
            "no frame"
        );
        assert_eq!(preview.font_entries(), Some(1));
        assert!(
            preview.widget().height_request() > 0,
            "sized from the cell metrics"
        );
        let texture = preview.latest().expect("a frame");
        let [r, g, b, a] = last_pixel(&texture);
        let bg = scheme.background;
        let linear = texture.color_state() == gdk4::ColorState::srgb_linear();
        for (got, want) in [(r, bg.r), (g, bg.g), (b, bg.b)] {
            assert!(
                got.abs_diff(stored(want, linear)) <= 2,
                "{:?} is not the scheme background",
                [r, g, b]
            );
        }
        assert_eq!(a, 255, "opaque");
        window.close();
    }

    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh font_picker_preview_reloads"]
    fn font_picker_preview_reloads_after_a_fontconfig_change() {
        crate::test_display::init_test_display_with_test_fonts();
        let preview = FontPreview::new(&scheme());
        let window = show(&preview);
        preview.set_request(request("Fira Code"));
        assert!(pump_until(Duration::from_secs(5), || preview
            .counters()
            .renders
            > 0));
        let renders = preview.counters().renders;
        preview.simulate_fontconfig_change();
        assert_eq!(preview.applies(), 2, "the request was applied again");
        assert_eq!(preview.font_entries(), Some(1), "on a fresh font system");
        assert!(
            pump_until(Duration::from_secs(5), || preview.counters().renders
                > renders),
            "no frame after the reload"
        );
        window.close();
    }
}
