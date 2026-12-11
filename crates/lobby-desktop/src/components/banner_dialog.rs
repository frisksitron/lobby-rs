//! Minimal framing dialog opened after choosing a Member or Lobby banner image.
//! Drag anywhere (even outside the preview box) to position; scroll wheel to zoom.

use std::{path::Path, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Bounds, Context, DispatchPhase, ExternalPaths, FontWeight, ImageSource,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, RenderImage, ScrollEvent,
    SharedString, Styled as _, Window, assets::IconName, canvas, div, prelude::FluentBuilder as _,
    px,
};
use image::Frame;
use lobby_client::banner::{
    BANNER_HEIGHT, BANNER_MAX_ZOOM, BANNER_WIDTH, BannerFraming, BannerSource,
};

use super::{
    banner::{banner_backdrop, banner_rim, banner_shadowed},
    controls::{DIALOG_PAD_X, DIALOG_PAD_Y, dialog_header},
};
use crate::kit::{ActiveTheme as _, WindowExt as _, dialog};
use crate::scale::{design_viewport, device, u};
use crate::ui::{self, Icon, Surface};

/// Exact 2x scale of the default 248 x 42 Member row so framing matches the sidebar 1:1.
const STAGE_W: f32 = BANNER_WIDTH as f32;
const STAGE_H: f32 = BANNER_HEIGHT as f32;
const STAGE_RADIUS: f32 = 12.;
const DIALOG_W: f32 = 536.;
const WHEEL_ZOOM_STEP: f32 = 0.10;

#[derive(Debug, Clone)]
pub enum BannerTarget {
    Member { name: SharedString },
    Lobby { name: SharedString },
}

impl BannerTarget {
    fn title(&self) -> &'static str {
        match self {
            Self::Member { .. } => "Position picture",
            Self::Lobby { .. } => "Position Lobby picture",
        }
    }
}

struct Drag {
    start_pos: Point<Pixels>,
    start_pan_x: f32,
    start_pan_y: f32,
    stage_w: f32,
    stage_h: f32,
}

pub struct BannerDialog {
    target: BannerTarget,
    source: BannerSource,
    preview: Arc<RenderImage>,
    framing: BannerFraming,
    drag: Option<Drag>,
    error: Option<SharedString>,
}

impl BannerDialog {
    pub fn new(target: BannerTarget, source: BannerSource, cx: &mut Context<Self>) -> Self {
        let framing = BannerFraming::default();
        let preview = Arc::new(RenderImage::new([Frame::new(source.render_bgra(framing))]));
        cx.on_release(|this: &mut BannerDialog, cx| {
            cx.drop_image(this.preview.clone(), None);
        })
        .detach();
        Self {
            target,
            source,
            preview,
            framing,
            drag: None,
            error: None,
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let next = Arc::new(RenderImage::new([Frame::new(
            self.source.render_bgra(self.framing),
        )]));
        let old = std::mem::replace(&mut self.preview, next);
        cx.drop_image(old, None);
        cx.notify();
    }

    fn load_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match BannerSource::from_path(path) {
            Ok(source) => {
                self.source = source;
                self.framing = BannerFraming::default();
                self.drag = None;
                self.error = None;
                self.rebuild(cx);
            }
            Err(err) => {
                self.error = Some(err.to_string().into());
                cx.notify();
            }
        }
    }

    fn adjust_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (self.framing.zoom + delta).clamp(1.0, BANNER_MAX_ZOOM);
        if (next - self.framing.zoom).abs() > 0.001 {
            self.framing.zoom = next;
            self.rebuild(cx);
        }
    }

    fn begin_drag(&mut self, pos: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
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
        let Some(drag) = &self.drag else {
            return;
        };
        let (sw, sh) = self.source.dimensions();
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
        self.rebuild(cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    pub fn encode(&self) -> Result<Arc<[u8]>, lobby_client::banner::BannerError> {
        self.source.encode_jpeg(self.framing)
    }
}

impl Render for BannerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let fg = theme.foreground;
        let danger = theme.danger;
        let surface = Surface::Sheet.ink(cx);
        let stage_w = STAGE_W.min((design_viewport(window).0 - 64.).max(260.));
        let stage_h = stage_w * (STAGE_H / STAGE_W);
        let scale_ratio = stage_w / STAGE_W;
        let is_dragging = self.drag.is_some();
        let rim_color = if is_dragging {
            theme.primary
        } else {
            gpui_kit::white().opacity(0.14)
        };
        let weak = cx.weak_entity();
        let drag_listener = canvas(
            move |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                let down_ref = weak.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Bubble
                        && ev.button == MouseButton::Left
                        && bounds.contains(&ev.position)
                    {
                        let _ = down_ref.update(cx, |v, cx| {
                            v.begin_drag(ev.position, bounds, cx);
                        });
                    }
                });
                let move_ref = weak.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx: &mut App| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = move_ref.update(cx, |v, cx| {
                        if v.drag.is_none() {
                            return;
                        }
                        if ev.pressed_button == Some(MouseButton::Left) {
                            v.move_drag(ev.position, cx);
                        } else {
                            v.end_drag(cx);
                        }
                    });
                });
                let up_ref = weak.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx: &mut App| {
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                        let _ = up_ref.update(cx, |v, cx| v.end_drag(cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        let overlay = match &self.target {
            BannerTarget::Member { name } => div()
                .relative()
                .size_full()
                .px(u(20. * scale_ratio))
                .flex()
                .items_center()
                .gap(u(16. * scale_ratio))
                .child(
                    div()
                        .size(u(16. * scale_ratio))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(theme.success),
                )
                .child(
                    div()
                        .relative()
                        .top(u(-scale_ratio))
                        .min_w_0()
                        .text_size(u(24. * scale_ratio))
                        .font_weight(FontWeight::MEDIUM)
                        .child(banner_shadowed(
                            name.clone(),
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(fg)
                                .child(name.clone()),
                            scale_ratio,
                        )),
                ),
            BannerTarget::Lobby { name } => div()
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

        let stage = div()
            .id("banner-crop-stage")
            .relative()
            .w(u(stage_w))
            .h(u(stage_h))
            .rounded(u(STAGE_RADIUS))
            .overflow_hidden()
            .bg(surface)
            .map(|d| {
                if is_dragging {
                    d.cursor_grabbing()
                } else {
                    d.cursor_grab()
                }
            })
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let dy = f32::from(ev.delta.pixel_delta(px(24.)).y); // px: wheel step
                let delta = if dy > 0. {
                    WHEEL_ZOOM_STEP
                } else {
                    -WHEEL_ZOOM_STEP
                };
                this.adjust_zoom(delta, cx);
            }))
            .child(banner_backdrop(
                ImageSource::Render(self.preview.clone()),
                surface,
                STAGE_RADIUS,
                false,
            ))
            .child(overlay)
            .child(banner_rim(STAGE_RADIUS, rim_color))
            .child(drag_listener);

        div()
            .id("banner-crop-dialog")
            .flex()
            .flex_col()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(first) = paths.paths().first() {
                    this.load_path(first, cx);
                }
            }))
            .child(dialog_header(self.target.title(), "banner-close", cx))
            .child(
                div()
                    .px(u(DIALOG_PAD_X))
                    .py(u(DIALOG_PAD_Y))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(u(8.))
                    .child(stage)
                    .when_some(self.error.clone(), |d, err| {
                        d.child(div().w(u(stage_w)).text_xs().text_color(danger).child(err))
                    }),
            )
    }
}

/// Opens the banner framing dialog for `source`, calling `on_save` with the encoded JPEG bytes.
pub fn open_banner_dialog(
    target: BannerTarget,
    source: BannerSource,
    window: &mut Window,
    cx: &mut App,
    on_save: impl Fn(Arc<[u8]>, &mut Window, &mut App) + 'static,
) {
    let view = cx.new(|cx| BannerDialog::new(target, source, cx));
    let save = Rc::new(on_save);
    dialog::open(window, cx, move |dialog, window, cx| {
        let width = DIALOG_W.min((design_viewport(window).0 - 32.).max(320.));
        let theme = cx.theme();
        let body = view.clone();
        let save_ok = save.clone();
        let save_btn = save.clone();
        let view_ok = view.clone();
        let view_btn = view.clone();
        let footer = div()
            .w_full()
            .px(u(DIALOG_PAD_X))
            .py(u(10.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.35))
            .flex()
            .items_center()
            .justify_end()
            .gap(u(8.))
            .child(
                ui::Button::new("banner-cancel")
                    .size(ui::Size::Bar)
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                ui::Button::new("banner-save")
                    .size(ui::Size::Bar)
                    .variant(ui::Variant::Main)
                    .label(lobby_client::copy::SAVE)
                    .on_click(move |_, window, cx| {
                        if let Ok(bytes) = view_btn.read(cx).encode() {
                            save_btn(bytes, window, cx);
                            window.close_dialog(cx);
                        }
                    }),
            );
        dialog
            .close_button(false)
            .p_0()
            .w(device(width, window))
            .child(div().flex().flex_col().child(body).child(footer))
            .on_ok(move |_, window, cx| match view_ok.read(cx).encode() {
                Ok(bytes) => {
                    save_ok(bytes, window, cx);
                    true
                }
                Err(_) => false,
            })
    });
}
