//! Interactive banner preview and crop stage: drag anywhere (even outside the preview box) to
//! position, and scroll the wheel to zoom.
//!
//! `BannerStageState` is the retained entity owning the decoded source image, framing, GPU preview
//! texture (freed automatically on release) and pointer drag state. `BannerStage` is the stateless
//! `RenderOnce` element that renders the stage and wires mouse/scroll interactions to that state.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, Context, DispatchPhase, ElementId, Entity, ExternalPaths, FontWeight, ImageSource,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, RenderImage, RenderOnce, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    prelude::FluentBuilder as _, px, white,
};
use image::{Frame, RgbaImage};
use lobby_client::banner::{BANNER_MAX_ZOOM, BannerError, BannerFraming, BannerSource};

use super::{banner_backdrop, banner_rim, banner_shadowed, banner_solid_backdrop};
use crate::scale::u;
use crate::ui::{
    ActiveTheme as _, BORDER, HeldButtons, Icon, IconName, Surface, TestSupportExt as _,
};

/// Exact 6:1 preview stage (2x of a 240 x 40 Member row inner box), plus `BORDER` on each side so
/// the inset `banner_backdrop` keeps an exact 6:1 ratio.
const STAGE_INNER_W: f32 = 480.;
const STAGE_INNER_H: f32 = 80.;
pub const STAGE_W: f32 = STAGE_INNER_W + 2. * BORDER;
pub const STAGE_RADIUS: f32 = 12.;
const WHEEL_ZOOM_STEP: f32 = 0.10;
const FRAMING_EPS: f32 = 0.001;

struct Drag {
    start_pos: Point<Pixels>,
    start_pan_x: f32,
    start_pan_y: f32,
    stage_w: f32,
    stage_h: f32,
}

/// What sits over the banner preview to show how the Member row or Lobby switcher will look.
#[derive(Debug, Clone)]
pub enum BannerOverlay {
    Member {
        name: SharedString,
        empty_hint: Option<SharedString>,
    },
    Lobby {
        name: SharedString,
    },
}

/// Retained behavioral state for an interactive banner crop stage.
pub struct BannerStageState {
    source: Option<BannerSource>,
    preview: Option<Arc<RenderImage>>,
    framing: BannerFraming,
    drag: Option<Drag>,
    /// Wheel zoom stays off until clicked or dragged when `require_arm` is enabled on the stage.
    zoom_armed: bool,
}

impl BannerStageState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::register_release(cx);
        Self {
            source: None,
            preview: None,
            framing: BannerFraming::default(),
            drag: None,
            zoom_armed: false,
        }
    }

    pub fn with_source(source: BannerSource, cx: &mut Context<Self>) -> Self {
        Self::register_release(cx);
        let framing = BannerFraming::default();
        let preview = Arc::new(RenderImage::new([Frame::new(source.render_bgra(framing))]));
        Self {
            source: Some(source),
            preview: Some(preview),
            framing,
            drag: None,
            zoom_armed: false,
        }
    }

    fn register_release(cx: &mut Context<Self>) {
        cx.on_release(|this: &mut BannerStageState, cx| {
            if let Some(preview) = this.preview.take() {
                cx.drop_image(preview, None);
            }
        })
        .detach();
    }

    pub fn source(&self) -> Option<&BannerSource> {
        self.source.as_ref()
    }

    pub fn has_source(&self) -> bool {
        self.source.is_some()
    }

    pub fn framing(&self) -> BannerFraming {
        self.framing
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn is_zoom_armed(&self) -> bool {
        self.source.is_some() && self.zoom_armed
    }

    pub fn framing_differs_from(&self, other: BannerFraming) -> bool {
        (self.framing.zoom - other.zoom).abs() > FRAMING_EPS
            || (self.framing.pan_x - other.pan_x).abs() > FRAMING_EPS
            || (self.framing.pan_y - other.pan_y).abs() > FRAMING_EPS
    }

    pub fn encode(&self) -> Option<Result<Arc<[u8]>, BannerError>> {
        self.source
            .as_ref()
            .map(|source| source.encode_jpeg(self.framing))
    }

    /// Installs a freshly chosen source image, resetting framing and arming wheel zoom.
    pub fn set_source(&mut self, source: BannerSource, arm_zoom: bool, cx: &mut Context<Self>) {
        self.source = Some(source);
        self.framing = BannerFraming::default();
        self.drag = None;
        self.zoom_armed = arm_zoom;
        self.rebuild_preview(cx);
    }

    /// Restores a previously saved source and framing, rebuilding the preview immediately.
    pub fn restore(
        &mut self,
        source: Option<BannerSource>,
        framing: BannerFraming,
        cx: &mut Context<Self>,
    ) {
        self.source = source;
        self.framing = framing;
        self.drag = None;
        self.zoom_armed = false;
        self.rebuild_preview(cx);
    }

    /// Installs a source, framing and pre-rendered BGRA preview decoded off the UI thread.
    pub fn set_loaded(
        &mut self,
        source: BannerSource,
        framing: BannerFraming,
        preview_bgra: RgbaImage,
        cx: &mut Context<Self>,
    ) {
        self.source = Some(source);
        self.framing = framing;
        self.drag = None;
        let next = Arc::new(RenderImage::new([Frame::new(preview_bgra)]));
        self.replace_preview(Some(next), cx);
    }

    /// Clears the source, framing and GPU preview texture.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.source = None;
        self.framing = BannerFraming::default();
        self.drag = None;
        self.zoom_armed = false;
        self.replace_preview(None, cx);
    }

    pub fn disarm_zoom(&mut self, cx: &mut Context<Self>) {
        if self.zoom_armed {
            self.zoom_armed = false;
            cx.notify();
        }
    }

    fn replace_preview(&mut self, next: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if let Some(old) = std::mem::replace(&mut self.preview, next) {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    fn rebuild_preview(&mut self, cx: &mut Context<Self>) {
        let next = self.source.as_ref().map(|source| {
            Arc::new(RenderImage::new([Frame::new(
                source.render_bgra(self.framing),
            )]))
        });
        self.replace_preview(next, cx);
    }

    fn adjust_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        if self.source.is_none() {
            return;
        }
        let next = (self.framing.zoom + delta).clamp(1.0, BANNER_MAX_ZOOM);
        if (next - self.framing.zoom).abs() > FRAMING_EPS {
            self.framing.zoom = next;
            self.rebuild_preview(cx);
        }
    }

    fn begin_drag(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        arm_zoom: bool,
        cx: &mut Context<Self>,
    ) {
        if self.source.is_none() {
            return;
        }
        if arm_zoom {
            self.zoom_armed = true;
        }
        self.drag = Some(Drag {
            start_pos: pos,
            start_pan_x: self.framing.pan_x,
            start_pan_y: self.framing.pan_y,
            stage_w: f32::from(bounds.size.width).max(1.),
            stage_h: f32::from(bounds.size.height).max(1.),
        });
        cx.notify();
    }

    fn move_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(drag), Some(source)) = (&self.drag, &self.source) else {
            return;
        };
        let (sw, sh) = source.dimensions();
        let (_, _, crop_w, crop_h, max_x, max_y) = self.framing.rect(sw as f32, sh as f32);
        let dx = f32::from(pos.x - drag.start_pos.x);
        let dy = f32::from(pos.y - drag.start_pos.y);
        if max_x > 0.5 {
            let delta = 2.0 * dx * (crop_w / drag.stage_w) / max_x;
            self.framing.pan_x = (drag.start_pan_x + delta).clamp(-1.0, 1.0);
        }
        if max_y > 0.5 {
            let delta = 2.0 * dy * (crop_h / drag.stage_h) / max_y;
            self.framing.pan_y = (drag.start_pan_y + delta).clamp(-1.0, 1.0);
        }
        self.rebuild_preview(cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }
}

type DropHandler = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
type EmptyClickHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Which backdrop image [`BannerStage`] displays.
pub enum BannerPreview {
    /// Use the stage's live editable render when loaded, falling back to `fallback`.
    Editable { fallback: Option<ImageSource> },
    /// Keep showing an already-decoded cached image (e.g. from `MediaImages`) even once the
    /// editable source loads in the background so the rendered banner never swaps or shifts.
    Cached(ImageSource),
}

impl Default for BannerPreview {
    fn default() -> Self {
        Self::Editable { fallback: None }
    }
}

impl BannerPreview {
    pub fn editable(fallback: Option<ImageSource>) -> Self {
        Self::Editable { fallback }
    }
}

/// Stateless element rendering a [`BannerStageState`] with drag-to-pan and wheel-to-zoom.
#[derive(IntoElement)]
pub struct BannerStage {
    id: ElementId,
    state: Entity<BannerStageState>,
    width: f32,
    overlay: BannerOverlay,
    preview: BannerPreview,
    loading: bool,
    interactive: bool,
    require_arm: bool,
    debug_selector: Option<&'static str>,
    on_drop: Option<DropHandler>,
    on_empty_click: Option<EmptyClickHandler>,
}

impl BannerStage {
    pub fn new(
        id: impl Into<ElementId>,
        state: &Entity<BannerStageState>,
        width: f32,
        overlay: BannerOverlay,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            width,
            overlay,
            preview: BannerPreview::Editable { fallback: None },
            loading: false,
            interactive: true,
            require_arm: false,
            debug_selector: None,
            on_drop: None,
            on_empty_click: None,
        }
    }

    /// Selects how the stage resolves its backdrop preview image.
    pub fn preview(mut self, preview: BannerPreview) -> Self {
        self.preview = preview;
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// Disables drag-to-pan, wheel-to-zoom and empty-stage click (used for fixed presets and
    /// Default previews while still allowing drag-and-drop of a new file).
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// Requires a click or drag on the stage before wheel events zoom, preventing accidental zoom
    /// while scrolling a surrounding page.
    pub fn require_arm(mut self, require: bool) -> Self {
        self.require_arm = require;
        self
    }

    pub fn debug_selector_id(mut self, selector: &'static str) -> Self {
        self.debug_selector = Some(selector);
        self
    }

    pub fn on_drop_file(
        mut self,
        handler: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_drop = Some(Rc::new(handler));
        self
    }

    pub fn on_empty_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_empty_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for BannerStage {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let primary = theme.primary;
        let border = theme.border;
        let success = theme.success;
        let surface = Surface::Sheet.ink(cx);

        let stage_w = self.width;
        let inner_w = (stage_w - 2. * BORDER).max(1.);
        let inner_h = inner_w * (STAGE_INNER_H / STAGE_INNER_W);
        let stage_h = inner_h + 2. * BORDER;
        let scale_ratio = inner_w / STAGE_INNER_W;

        let (preview, can_adjust, is_dragging, zoom_armed) = {
            let state = self.state.read(cx);
            let editable = self.interactive && state.source.is_some();
            (
                state.preview.clone(),
                editable,
                editable && state.drag.is_some(),
                editable && (!self.require_arm || state.zoom_armed),
            )
        };
        let rendered_preview = self
            .interactive
            .then_some(preview)
            .flatten()
            .map(ImageSource::Render);
        let display_preview = match self.preview {
            BannerPreview::Cached(cached) => Some(cached),
            BannerPreview::Editable { fallback } => rendered_preview.or(fallback),
        };
        let member_default = display_preview.is_none()
            && !self.loading
            && matches!(self.overlay, BannerOverlay::Member { .. });
        let default_fill = theme.banner_default;
        let has_banner = display_preview.is_some() || member_default || self.loading;
        let rim_color = if is_dragging || (self.require_arm && zoom_armed) {
            primary
        } else if has_banner {
            white().opacity(0.14)
        } else {
            border
        };

        let weak = self.state.downgrade();
        let require_arm = self.require_arm;
        let drag_listener = can_adjust.then(|| {
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let down_ref = weak.clone();
                    window.on_mouse_event(
                        move |ev: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
                            if require_arm
                                && phase == DispatchPhase::Capture
                                && !bounds.contains(&ev.position)
                            {
                                let _ = down_ref.update(cx, |v, cx| {
                                    if v.drag.is_none() {
                                        v.disarm_zoom(cx);
                                    }
                                });
                                return;
                            }
                            if phase == DispatchPhase::Bubble
                                && ev.button == MouseButton::Left
                                && bounds.contains(&ev.position)
                            {
                                let _ = down_ref.update(cx, |v, cx| {
                                    v.begin_drag(ev.position, bounds, require_arm, cx);
                                });
                                let cancel_ref = down_ref.clone();
                                HeldButtons::on_cancel(
                                    "banner-drag",
                                    move |_, cx| {
                                        let _ = cancel_ref.update(cx, |v, cx| v.end_drag(cx));
                                    },
                                    window,
                                    cx,
                                );
                            }
                        },
                    );
                    let move_ref = weak.clone();
                    window.on_mouse_event(
                        move |ev: &MouseMoveEvent, phase, window: &mut Window, cx: &mut App| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            let held = HeldButtons::is_button_held(MouseButton::Left, window, cx)
                                .unwrap_or(true);
                            let mut ended = false;
                            let _ = move_ref.update(cx, |v, cx| {
                                if v.drag.is_none() {
                                    return;
                                }
                                if ev.pressed_button == Some(MouseButton::Left) && held {
                                    v.move_drag(ev.position, cx);
                                } else {
                                    v.end_drag(cx);
                                    ended = true;
                                }
                            });
                            if ended {
                                HeldButtons::clear_cancel("banner-drag", window, cx);
                            }
                        },
                    );
                    let up_ref = weak.clone();
                    window.on_mouse_event(
                        move |ev: &MouseUpEvent, phase, window: &mut Window, cx: &mut App| {
                            if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                                let _ = up_ref.update(cx, |v, cx| v.end_drag(cx));
                                HeldButtons::clear_cancel("banner-drag", window, cx);
                            }
                        },
                    );
                    if require_arm {
                        let scroll_ref = weak.clone();
                        window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx: &mut App| {
                            if phase == DispatchPhase::Capture && !bounds.contains(&ev.position) {
                                let _ = scroll_ref.update(cx, |v, cx| {
                                    if v.drag.is_none() {
                                        v.disarm_zoom(cx);
                                    }
                                });
                            }
                        });
                    }
                },
            )
            .absolute()
            .inset_0()
        });

        let overlay = match self.overlay {
            BannerOverlay::Member { name, empty_hint } => {
                let label = div()
                    .min_w_0()
                    .truncate()
                    .text_color(fg)
                    .child(name.clone());
                div()
                    .relative()
                    .size_full()
                    .px(u(20. * scale_ratio))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(12. * scale_ratio))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(u(16. * scale_ratio))
                            .child(
                                div()
                                    .size(u(16. * scale_ratio))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(success),
                            )
                            .child(
                                div()
                                    .relative()
                                    .top(u(-scale_ratio))
                                    .min_w_0()
                                    .text_size(u(24. * scale_ratio))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(if has_banner {
                                        banner_shadowed(name, label, scale_ratio)
                                    } else {
                                        label
                                    }),
                            ),
                    )
                    .when(!can_adjust && !self.loading, |d| {
                        d.when_some(empty_hint, |d, hint| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(hint),
                            )
                        })
                    })
            }
            BannerOverlay::Lobby { name } => div()
                .relative()
                .size_full()
                .px(u(20. * scale_ratio))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(12. * scale_ratio))
                .child(
                    div()
                        .min_w_0()
                        .text_size(u(26. * scale_ratio))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(banner_shadowed(
                            name.clone(),
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(fg)
                                .child(name.clone()),
                            scale_ratio,
                        )),
                )
                .child(
                    Icon::new(IconName::ChevronsUpDown)
                        .size(u(22. * scale_ratio))
                        .flex_shrink_0()
                        .text_color(fg),
                ),
        };

        let hover_state = self.state.downgrade();
        let scroll_state = self.state.downgrade();
        let stage = div()
            .id(self.id)
            .when_some(self.debug_selector, |d, sel| {
                d.debug_selector(move || sel.into())
            })
            .relative()
            .w(u(stage_w))
            .h(u(stage_h))
            .rounded(u(STAGE_RADIUS))
            .overflow_hidden()
            .bg(surface)
            .map(|d| {
                if is_dragging {
                    d.cursor_grabbing()
                } else if can_adjust {
                    d.cursor_grab()
                } else {
                    d
                }
            })
            .when_some(self.on_drop, |d, on_drop| {
                d.on_drop(move |paths: &ExternalPaths, window, cx| {
                    if let Some(first) = paths.paths().first() {
                        on_drop(first.clone(), window, cx);
                    }
                })
            })
            .when(!can_adjust && !self.loading, |d| {
                d.when_some(self.on_empty_click, |d, on_empty_click| {
                    d.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_empty_click(window, cx);
                    })
                })
            })
            .when(can_adjust && require_arm, |d| {
                d.on_hover(move |hovered: &bool, _, cx| {
                    if !*hovered {
                        let _ = hover_state.update(cx, |v, cx| {
                            if v.drag.is_none() {
                                v.disarm_zoom(cx);
                            }
                        });
                    }
                })
            })
            .when(zoom_armed, |d| {
                d.on_scroll(move |ev: &ScrollEvent, _, cx| {
                    if require_arm {
                        // Keep a surrounding scrollable page still while zooming the banner.
                        cx.stop_propagation();
                    }
                    let dy = f32::from(ev.delta.pixel_delta(px(24.)).y); // px: wheel step
                    let delta = if dy > 0. {
                        WHEEL_ZOOM_STEP
                    } else {
                        -WHEEL_ZOOM_STEP
                    };
                    let _ = scroll_state.update(cx, |v, cx| v.adjust_zoom(delta, cx));
                })
            })
            .when_some(display_preview, |d, preview| {
                d.child(banner_backdrop(preview, surface, STAGE_RADIUS, false))
            })
            .when(member_default, |d| {
                d.child(banner_solid_backdrop(
                    default_fill,
                    surface,
                    STAGE_RADIUS,
                    false,
                ))
            })
            .child(overlay)
            .child(banner_rim(STAGE_RADIUS, rim_color))
            .children(drag_listener);

        if self.debug_selector.is_some() {
            stage.test_support().into_any_element()
        } else {
            stage.into_any_element()
        }
    }
}
