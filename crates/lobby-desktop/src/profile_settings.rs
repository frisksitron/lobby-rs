//! Settings' Profile section: the Member's display name and an always-available interactive
//! banner adjuster (drag to position, click or drag before scrolling to zoom, drop a file to
//! swap).
//!
//! The uncropped source image and framing are kept locally per Lobby so the person can return to
//! Settings and adjust their banner's position without picking or re-uploading the file again.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Bounds, Context, DispatchPhase, Entity, ExternalPaths, FontWeight,
    ImageSource, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, RenderImage, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    base::input::{InputEvent, InputState},
    canvas, div,
    prelude::FluentBuilder as _,
    px,
};
use image::Frame;
use lobby_client::{
    AccountOp, ClientStore, Intent, LobbyOrigin, Paths, UiEffect, Variant,
    banner::{
        BANNER_HEIGHT, BANNER_MAX_ZOOM, BANNER_WIDTH, BannerFraming, BannerSource,
        clear_banner_source, load_banner_source, save_banner_source, stamp_banner_blob,
    },
    copy,
};
use lobby_protocol::{BlobId, Username};

use crate::{
    components::{
        MediaImages,
        banner::{banner_backdrop, banner_rim, banner_shadowed},
        picture,
    },
    kit::ActiveTheme as _,
    scale::{design_viewport, u},
    session_entity::{SessionEntity, SessionUiEvent},
    settings_view::{GROUP_GAP, group, section},
    ui::{self, Surface},
};

/// Exact 2x scale of the default 248 x 42 Member row so framing matches the sidebar 1:1.
const STAGE_W: f32 = BANNER_WIDTH as f32;
const STAGE_H: f32 = BANNER_HEIGHT as f32;
/// Keeps the stage inside Settings' centered content column (`COLUMN_MAX_W - 2 * PAGE_INSET`).
const STAGE_MAX_W: f32 = 488.;
const STAGE_RADIUS: f32 = 12.;
const WHEEL_ZOOM_STEP: f32 = 0.10;
const FRAMING_EPS: f32 = 0.001;

struct Drag {
    start_pos: Point<Pixels>,
    start_pan_x: f32,
    start_pan_y: f32,
    stage_w: f32,
    stage_h: f32,
}

enum BannerSave {
    Idle,
    Encoding,
    Uploading {
        source: BannerSource,
        framing: BannerFraming,
    },
}

pub struct ProfileSettingsView {
    session: Entity<SessionEntity>,
    store: ClientStore,
    paths: Paths,
    images: Option<Entity<MediaImages>>,
    name: Entity<InputState>,
    taken: bool,
    last_avatar: Option<BlobId>,
    /// Show the Lobby's already-decoded banner from `images` until our own editable source finishes
    /// loading, unless the user just removed it.
    show_cached_avatar: bool,
    source: Option<BannerSource>,
    preview: Option<Arc<RenderImage>>,
    framing: BannerFraming,
    saved_source: Option<BannerSource>,
    saved_framing: BannerFraming,
    source_changed: bool,
    save_state: BannerSave,
    drag: Option<Drag>,
    /// Wheel zoom stays off until the user clicks or drags the banner, so scrolling Settings does
    /// not accidentally zoom it.
    zoom_armed: bool,
    error: Option<SharedString>,
    picking: Option<Task<()>>,
    loading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ProfileSettingsView {
    pub fn new(
        session: Entity<SessionEntity>,
        store: ClientStore,
        paths: Paths,
        images: Option<Entity<MediaImages>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = current_name(&session, cx);
        let last_avatar = current_avatar(&session, cx);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let mut subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => this.save_name(cx),
                InputEvent::Change => {
                    this.taken = false;
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe(&session, |this, _, cx| this.on_session_change(cx)),
            cx.subscribe_in(
                &session,
                window,
                |this, _, ev: &SessionUiEvent, window, cx| {
                    for effect in &ev.0.0 {
                        match effect {
                            UiEffect::Renamed(name) => {
                                let name = name.to_string();
                                this.name.update(cx, |n, cx| n.set_value(name, window, cx));
                                this.taken = false;
                            }
                            UiEffect::NameTaken => this.taken = true,
                            _ => {}
                        }
                    }
                    cx.notify();
                },
            ),
        ];
        if let Some(images) = &images {
            subscriptions.push(cx.observe(images, |_, _, cx| cx.notify()));
        }
        cx.on_release(|this: &mut ProfileSettingsView, cx| {
            if let Some(preview) = this.preview.take() {
                cx.drop_image(preview, None);
            }
        })
        .detach();
        let mut this = Self {
            session,
            store,
            paths,
            images,
            name,
            taken: false,
            last_avatar: last_avatar.clone(),
            show_cached_avatar: true,
            source: None,
            preview: None,
            framing: BannerFraming::default(),
            saved_source: None,
            saved_framing: BannerFraming::default(),
            source_changed: false,
            save_state: BannerSave::Idle,
            drag: None,
            zoom_armed: false,
            error: None,
            picking: None,
            loading: None,
            _subscriptions: subscriptions,
        };
        if let Some(blob) = last_avatar {
            this.load_existing(blob, cx);
        }
        this
    }

    pub fn focus_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |n, cx| n.focus(window, cx));
        cx.notify();
    }

    fn banner_target(&self, cx: &App) -> Option<(LobbyOrigin, PathBuf)> {
        let origin = self.session.read(cx).origin()?.clone();
        let dir = self.paths.banner_dir(&origin);
        Some((origin, dir))
    }

    fn on_session_change(&mut self, cx: &mut Context<Self>) {
        let next = current_avatar(&self.session, cx);
        if next != self.last_avatar {
            self.last_avatar = next.clone();
            match next {
                Some(blob) if matches!(self.save_state, BannerSave::Uploading { .. }) => {
                    if let BannerSave::Uploading { source, framing } =
                        std::mem::replace(&mut self.save_state, BannerSave::Idle)
                    {
                        self.saved_source = Some(source);
                        self.saved_framing = framing;
                        self.source_changed = false;
                    }
                    if let Some((origin, _)) = self.banner_target(cx) {
                        let store = self.store.clone();
                        cx.background_executor()
                            .spawn(async move { stamp_banner_blob(&store, &origin, &blob) })
                            .detach();
                    }
                }
                Some(blob) if !self.source_changed => {
                    self.show_cached_avatar = true;
                    self.load_existing(blob, cx);
                }
                None => {
                    self.save_state = BannerSave::Idle;
                    self.show_cached_avatar = true;
                    if !self.source_changed {
                        self.loading = None;
                        self.clear_preview(cx);
                        self.source = None;
                        self.saved_source = None;
                        self.framing = BannerFraming::default();
                        self.saved_framing = BannerFraming::default();
                        self.zoom_armed = false;
                    }
                }
                _ => {}
            }
        } else if matches!(self.save_state, BannerSave::Uploading { .. })
            && !self.running(AccountOp::Avatar, cx)
        {
            // Upload finished without updating our avatar (e.g. refused or offline): keep dirty so
            // the user can retry Save.
            self.save_state = BannerSave::Idle;
        }
        cx.notify();
    }

    fn load_existing(&mut self, blob: BlobId, cx: &mut Context<Self>) {
        let Some((origin, dir)) = self.banner_target(cx) else {
            return;
        };
        let store = self.store.clone();
        let media = self.images.as_ref().map(|i| i.read(cx).media().clone());
        self.loading = Some(cx.spawn(async move |this, cx| {
            let local_blob = blob.clone();
            let local = cx
                .background_executor()
                .spawn(async move {
                    load_banner_source(&store, &origin, &dir, &local_blob).map(|(src, framing)| {
                        let preview = src.render_bgra(framing);
                        (src, framing, preview)
                    })
                })
                .await;
            let loaded = match local {
                Some(found) => Some(found),
                None => match media {
                    Some(media) => match media.file(&blob, Variant::Square).await {
                        Ok(Ok(path)) => {
                            cx.background_executor()
                                .spawn(async move {
                                    BannerSource::from_path(&path).ok().map(|src| {
                                        let framing = BannerFraming::default();
                                        let preview = src.render_bgra(framing);
                                        (src, framing, preview)
                                    })
                                })
                                .await
                        }
                        _ => None,
                    },
                    None => None,
                },
            };
            let _ = this.update(cx, |v, cx| {
                v.loading = None;
                if v.source_changed || !v.show_cached_avatar {
                    return;
                }
                if let Some((source, framing, preview)) = loaded {
                    v.saved_source = Some(source.clone());
                    v.saved_framing = framing;
                    v.source = Some(source);
                    v.framing = framing;
                    v.set_preview(Arc::new(RenderImage::new([Frame::new(preview)])), cx);
                } else {
                    cx.notify();
                }
            });
        }));
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.preview.take() {
            cx.drop_image(old, None);
        }
    }

    fn set_preview(&mut self, next: Arc<RenderImage>, cx: &mut Context<Self>) {
        let old = self.preview.replace(next);
        if let Some(old) = old {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    fn rebuild_preview(&mut self, cx: &mut Context<Self>) {
        let Some(source) = &self.source else {
            self.clear_preview(cx);
            cx.notify();
            return;
        };
        let next = Arc::new(RenderImage::new([Frame::new(
            source.render_bgra(self.framing),
        )]));
        self.set_preview(next, cx);
    }

    fn running(&self, op: AccountOp, cx: &App) -> bool {
        self.session
            .read(cx)
            .state()
            .is_some_and(|s| s.account.running(op))
    }

    fn name_change(&self, cx: &App) -> Result<Option<Username>, &'static str> {
        let text = self.name.read(cx).value().to_string();
        let typed = Username::parse(&text).map_err(|_| copy::name_rule(&text))?;
        Ok((typed.as_str() != current_name(&self.session, cx)).then_some(typed))
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        if self.running(AccountOp::Rename, cx) {
            return;
        }
        if let Ok(Some(username)) = self.name_change(cx) {
            self.taken = false;
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::Rename(username), cx));
            cx.notify();
        }
    }

    fn has_server_picture(&self, cx: &App) -> bool {
        current_avatar(&self.session, cx).is_some()
    }

    fn is_saving_banner(&self) -> bool {
        !matches!(self.save_state, BannerSave::Idle)
    }

    fn picture_busy(&self, cx: &App) -> bool {
        self.picking.is_some() || self.is_saving_banner() || self.running(AccountOp::Avatar, cx)
    }

    fn framing_dirty(&self) -> bool {
        (self.framing.zoom - self.saved_framing.zoom).abs() > FRAMING_EPS
            || (self.framing.pan_x - self.saved_framing.pan_x).abs() > FRAMING_EPS
            || (self.framing.pan_y - self.saved_framing.pan_y).abs() > FRAMING_EPS
    }

    fn banner_dirty(&self) -> bool {
        self.source.is_some() && (self.source_changed || self.framing_dirty())
    }

    pub fn choose_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picture_busy(cx) {
            return;
        }
        let picked = crate::files::pick_one(cx);
        self.picking = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let loaded = match picked {
                Ok(Some(path)) => Some(
                    cx.background_executor()
                        .spawn(async move { BannerSource::from_path(&path) })
                        .await,
                ),
                Ok(None) => None,
                Err(_) => {
                    let _ = this.update(cx, |v, cx| {
                        v.picking = None;
                        v.error = Some(copy::PICTURE_CHOOSER_FAILED.into());
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |v, cx| {
                v.picking = None;
                match loaded {
                    Some(Ok(source)) => v.apply_new_source(source, cx),
                    Some(Err(err)) => {
                        v.error = Some(err.to_string().into());
                        cx.notify();
                    }
                    None => cx.notify(),
                }
            });
        }));
        cx.notify();
    }

    fn load_dropped(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.picture_busy(cx) {
            return;
        }
        self.picking = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { BannerSource::from_path(&path) })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.picking = None;
                match loaded {
                    Ok(source) => v.apply_new_source(source, cx),
                    Err(err) => {
                        v.error = Some(err.to_string().into());
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn apply_new_source(&mut self, source: BannerSource, cx: &mut Context<Self>) {
        self.loading = None;
        self.source = Some(source);
        self.framing = BannerFraming::default();
        self.source_changed = true;
        self.drag = None;
        self.zoom_armed = true;
        self.error = None;
        self.rebuild_preview(cx);
    }

    fn save_banner(&mut self, cx: &mut Context<Self>) {
        if !self.banner_dirty() || self.picture_busy(cx) {
            return;
        }
        let Some(source) = self.source.clone() else {
            return;
        };
        let framing = self.framing;
        let target = self.banner_target(cx);
        let store = self.store.clone();
        self.save_state = BannerSave::Encoding;
        self.zoom_armed = false;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let saved_source = source.clone();
            let encoded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = source.encode_jpeg(framing)?;
                    if let Some((origin, dir)) = target {
                        let _ = save_banner_source(&store, &origin, &dir, &source, framing, None);
                    }
                    Ok::<_, lobby_client::banner::BannerError>(bytes)
                })
                .await;
            let _ = this.update(cx, |v, cx| match encoded {
                Ok(bytes) => {
                    v.save_state = BannerSave::Uploading {
                        source: saved_source,
                        framing,
                    };
                    v.session
                        .update(cx, |s, cx| s.dispatch(Intent::SetAvatarBytes(bytes), cx));
                    cx.notify();
                }
                Err(err) => {
                    v.save_state = BannerSave::Idle;
                    v.error = Some(err.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_banner(&mut self, cx: &mut Context<Self>) {
        self.source = self.saved_source.clone();
        self.framing = self.saved_framing;
        self.source_changed = false;
        self.show_cached_avatar = true;
        self.drag = None;
        self.zoom_armed = false;
        self.error = None;
        if self.source.is_none()
            && self.loading.is_none()
            && let Some(blob) = self.last_avatar.clone()
        {
            self.load_existing(blob, cx);
        }
        self.rebuild_preview(cx);
    }

    pub fn remove_picture(&mut self, cx: &mut Context<Self>) {
        if self.picture_busy(cx) {
            return;
        }
        let has_server = self.has_server_picture(cx);
        self.loading = None;
        self.show_cached_avatar = false;
        self.source = None;
        self.saved_source = None;
        self.framing = BannerFraming::default();
        self.saved_framing = BannerFraming::default();
        self.source_changed = false;
        self.drag = None;
        self.zoom_armed = false;
        self.error = None;
        self.clear_preview(cx);
        if let Some((origin, dir)) = self.banner_target(cx) {
            let store = self.store.clone();
            cx.background_executor()
                .spawn(async move { clear_banner_source(&store, &origin, &dir) })
                .detach();
        }
        if has_server {
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::RemoveAvatar, cx));
        }
        cx.notify();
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

    fn disarm_zoom(&mut self, cx: &mut Context<Self>) {
        if self.zoom_armed {
            self.zoom_armed = false;
            cx.notify();
        }
    }

    fn begin_drag(&mut self, pos: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.source.is_none() {
            return;
        }
        self.zoom_armed = true;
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

    fn preview_name(&self, cx: &App) -> SharedString {
        let typed = self.name.read(cx).value();
        let trimmed = typed.trim();
        if !trimmed.is_empty() {
            trimmed.to_owned().into()
        } else {
            current_name(&self.session, cx).into()
        }
    }
}

impl Render for ProfileSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let danger = theme.danger;
        let primary = theme.primary;
        let border = theme.border;
        let success = theme.success;
        let surface = Surface::Sheet.ink(cx);

        // Name group.
        let saving_name = self.running(AccountOp::Rename, cx);
        let name_change = self.name_change(cx);
        let can_save_name = !saving_name && matches!(name_change, Ok(Some(_)));
        let name_note: Option<(SharedString, gpui_kit::Hsla)> = if self.taken {
            Some((copy::NAME_TAKEN.into(), danger))
        } else {
            let typed = self.name.read(cx).value();
            match (typed.trim().is_empty(), &name_change) {
                (false, Err(rule)) => Some(((*rule).into(), muted)),
                _ => None,
            }
        };
        let name_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(u(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        ui::Field::new(&self.name)
                            .id("profile-name")
                            .size(ui::Size::Page),
                    ),
            )
            .when(can_save_name || saving_name, |d| {
                d.child(
                    ui::Button::new("profile-name-save")
                        .debug_selector(|| "profile-name-save".into())
                        .variant(ui::Variant::Main)
                        .size(ui::Size::Page)
                        .label(copy::SAVE)
                        .loading(saving_name)
                        .disabled(!can_save_name)
                        .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                )
            });
        let mut name_rows = vec![name_row.into_any_element()];
        if let Some((text, color)) = name_note {
            name_rows.push(
                div()
                    .id("profile-name-note")
                    .text_xs()
                    .text_color(color)
                    .child(text)
                    .into_any_element(),
            );
        }

        // Picture / banner position adjuster group.
        let stage_w = STAGE_W
            .min(STAGE_MAX_W)
            .min((design_viewport(window).0 - 48.).max(260.));
        let stage_h = stage_w * (STAGE_H / STAGE_W);
        let scale_ratio = stage_w / STAGE_W;
        let cached_preview =
            if self.preview.is_none() && self.show_cached_avatar && !self.source_changed {
                self.images
                    .as_ref()
                    .and_then(|images| picture(images, self.last_avatar.as_ref(), cx))
            } else {
                None
            };
        let display_preview = self
            .preview
            .clone()
            .map(ImageSource::Render)
            .or(cached_preview);
        let has_banner = display_preview.is_some() || self.loading.is_some();
        let can_adjust = self.source.is_some();
        let is_dragging = self.drag.is_some();
        let zoom_armed = can_adjust && self.zoom_armed;
        let rim_color = if is_dragging || zoom_armed {
            primary
        } else if has_banner {
            gpui_kit::white().opacity(0.14)
        } else {
            border
        };
        let weak = cx.weak_entity();
        let drag_listener = can_adjust.then(|| {
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let down_ref = weak.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx: &mut App| {
                        if phase == DispatchPhase::Capture && !bounds.contains(&ev.position) {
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
                },
            )
            .absolute()
            .inset_0()
        });
        let preview_name = self.preview_name(cx);
        let stage_overlay = div()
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
                    .child({
                        let label = div()
                            .min_w_0()
                            .truncate()
                            .text_color(fg)
                            .child(preview_name.clone());
                        div()
                            .relative()
                            .top(u(-scale_ratio))
                            .min_w_0()
                            .text_size(u(24. * scale_ratio))
                            .font_weight(FontWeight::MEDIUM)
                            .child(if has_banner {
                                banner_shadowed(preview_name, label, scale_ratio)
                            } else {
                                label
                            })
                    }),
            )
            .when(!has_banner, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(muted)
                        .child("Drop an image here"),
                )
            });
        let stage = div()
            .id("profile-banner-stage")
            .debug_selector(|| "profile-banner-stage".into())
            .relative()
            .w(u(stage_w))
            .h(u(stage_h))
            .rounded(u(STAGE_RADIUS))
            .overflow_hidden()
            .bg(surface)
            .map(|d| {
                if is_dragging {
                    d.cursor_grabbing()
                } else if has_banner {
                    d.cursor_grab()
                } else {
                    d
                }
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(first) = paths.paths().first() {
                    this.load_dropped(first.clone(), cx);
                }
            }))
            .when(!has_banner, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.choose_picture(window, cx)),
                )
            })
            .when(can_adjust, |d| {
                d.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if !*hovered && this.drag.is_none() {
                        this.disarm_zoom(cx);
                    }
                }))
            })
            .when(zoom_armed, |d| {
                d.on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                    // Keep Settings from scrolling while the user zooms their banner.
                    cx.stop_propagation();
                    let dy = f32::from(ev.delta.pixel_delta(px(24.)).y); // px: wheel step
                    let delta = if dy > 0. {
                        WHEEL_ZOOM_STEP
                    } else {
                        -WHEEL_ZOOM_STEP
                    };
                    this.adjust_zoom(delta, cx);
                }))
            })
            .when_some(display_preview, |d, preview| {
                d.child(banner_backdrop(preview, surface, STAGE_RADIUS, false))
            })
            .child(stage_overlay)
            .child(banner_rim(STAGE_RADIUS, rim_color))
            .children(drag_listener)
            .test_support();

        let busy = self.picture_busy(cx);
        let dirty = self.banner_dirty();
        let uploading = self.is_saving_banner() || self.running(AccountOp::Avatar, cx);
        let can_remove = self.has_server_picture(cx) || self.source.is_some();
        let choose_label = if can_remove {
            "Change banner…"
        } else {
            "Choose banner…"
        };
        let picture_hint: Option<(SharedString, gpui_kit::Hsla)> =
            if let Some(err) = self.error.clone() {
                Some((err, danger))
            } else if zoom_armed {
                Some(("Drag to position · Scroll to zoom".into(), muted))
            } else if has_banner {
                Some((
                    "Drag to position · Click, then scroll to zoom".into(),
                    muted,
                ))
            } else {
                None
            };
        let actions = div()
            .w(u(stage_w))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(u(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(
                        ui::Button::new("picture-change")
                            .debug_selector(|| "picture-change".into())
                            .variant(ui::Variant::Other)
                            .size(ui::Size::Page)
                            .icon(IconName::Image)
                            .label(choose_label)
                            .loading(self.picking.is_some())
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_picture(window, cx)),
                            ),
                    )
                    .when(can_remove, |d| {
                        d.child(
                            ui::Button::new("picture-remove")
                                .debug_selector(|| "picture-remove".into())
                                .variant(ui::Variant::Quiet)
                                .size(ui::Size::Page)
                                .text_color(danger)
                                .label(copy::REMOVE)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.remove_picture(cx))),
                        )
                    }),
            )
            .when(dirty || uploading, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.))
                        .when(dirty && !uploading, |d| {
                            d.child(
                                ui::Button::new("picture-cancel")
                                    .debug_selector(|| "picture-cancel".into())
                                    .variant(ui::Variant::Quiet)
                                    .size(ui::Size::Page)
                                    .label("Cancel")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel_banner(cx))),
                            )
                        })
                        .child(
                            ui::Button::new("picture-save")
                                .debug_selector(|| "picture-save".into())
                                .variant(ui::Variant::Main)
                                .size(ui::Size::Page)
                                .label(copy::SAVE)
                                .loading(uploading)
                                .disabled(!dirty || busy)
                                .on_click(cx.listener(|this, _, _, cx| this.save_banner(cx))),
                        ),
                )
            });
        let stage_block = div()
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(stage)
            .when_some(picture_hint, |d, (text, color)| {
                d.child(div().text_xs().text_color(color).child(text))
            });
        let picture_rows = vec![stage_block.into_any_element(), actions.into_any_element()];

        section(
            "Profile",
            div()
                .id("profile-settings")
                .flex()
                .flex_col()
                .gap(u(GROUP_GAP))
                .child(group("Name", name_rows, cx))
                .child(group("Banner", picture_rows, cx))
                .test_support(),
            cx,
        )
    }
}

fn current_name(session: &Entity<SessionEntity>, cx: &App) -> String {
    session
        .read(cx)
        .state()
        .and_then(|s| s.my_username())
        .map(ToString::to_string)
        .unwrap_or_default()
}

fn current_avatar(session: &Entity<SessionEntity>, cx: &App) -> Option<BlobId> {
    let state = session.read(cx).state()?;
    let me = state.me.as_ref()?;
    state.members.get(me)?.avatar.clone()
}
