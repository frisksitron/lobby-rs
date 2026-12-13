//! Settings' Profile section: the Member's display name and an interactive banner adjuster
//! (drag to position, click or drag before scrolling to zoom, drop a file to swap).
//!
//! When a Member has no custom banner (or removes it), the server's shared default banner is shown
//! as the fallback backdrop. The uncropped custom source image and framing are kept locally per
//! Lobby so the person can return to Settings and adjust their banner without picking it again.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _,
};
use lobby_client::{
    AccountOp, ClientStore, Intent, LobbyOrigin, Paths, UiEffect, Variant,
    banner::{
        BannerFraming, BannerSource, clear_banner_source, load_banner_source, save_banner_source,
        stamp_banner_blob,
    },
    copy,
};
use lobby_protocol::{BlobId, Username};

use super::{GROUP_GAP, group, section};
use crate::{
    components::{
        BannerOverlay, BannerPreview, BannerStage, BannerStageState, MediaImages, STAGE_W, picture,
    },
    scale::{design_viewport, u},
    session_entity::{SessionEntity, SessionUiEvent},
    ui::{
        self, ActiveTheme as _, IconName, TestSupportExt as _,
        input::{InputEvent, InputState},
    },
};

/// Keeps the stage inside Settings' centered content column (`COLUMN_MAX_W - 2 * PAGE_INSET`).
const STAGE_MAX_W: f32 = 488.;
/// Fixed single-line height for the hint slot under the banner actions so showing, changing or
/// hiding the hint never shifts the sections below.
const HINT_LINE_H: f32 = 16.;

enum BannerSave {
    Idle,
    Encoding,
    Uploading {
        source: BannerSource,
        framing: BannerFraming,
    },
}

/// Lifecycle of the banner preview shown in the Profile section.
enum BannerPreviewState {
    /// Showing the server's current picture (default or cached custom) with no local replacement.
    /// `prefer_cached` pins the already-decoded server image until the user drags, zooms, or picks
    /// a new file so background source loading never swaps or shifts pixels.
    Server {
        prefer_cached: bool,
        loading: Option<Task<()>>,
    },
    /// The user just clicked Remove; show the server default while `Intent::RemoveAvatar` lands.
    Removed,
    /// The user picked or dropped a replacement source image locally (unsaved).
    Edited,
}

impl BannerPreviewState {
    fn is_edited(&self) -> bool {
        matches!(self, Self::Edited)
    }

    fn is_loading(&self) -> bool {
        matches!(
            self,
            Self::Server {
                loading: Some(_),
                ..
            }
        )
    }
}

pub struct ProfileSettingsView {
    session: Entity<SessionEntity>,
    store: ClientStore,
    paths: Paths,
    images: Option<Entity<MediaImages>>,
    name: Entity<InputState>,
    taken: bool,
    last_avatar: Option<BlobId>,
    preview_state: BannerPreviewState,
    stage: Entity<BannerStageState>,
    saved_source: Option<BannerSource>,
    saved_framing: BannerFraming,
    save_state: BannerSave,
    error: Option<SharedString>,
    picking: Option<Task<()>>,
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
        let default_blob = default_avatar(&session, cx);
        let is_default = is_default_avatar(last_avatar.as_ref(), default_blob.as_ref());
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let stage = cx.new(BannerStageState::new);
        let account_topic = session.read(cx).account_topic();
        let mut subscriptions = vec![
            cx.observe(&stage, |this, _, cx| {
                if this.banner_dirty(cx)
                    && let BannerPreviewState::Server { prefer_cached, .. } =
                        &mut this.preview_state
                {
                    *prefer_cached = false;
                }
                cx.notify();
            }),
            cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { secondary: false } => this.save_name(cx),
                InputEvent::Change => {
                    this.taken = false;
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe(&account_topic, |this, _, cx| this.on_session_change(cx)),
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
        let prefer_cached = !is_default
            && last_avatar.as_ref().is_some_and(|blob| {
                images
                    .as_ref()
                    .is_some_and(|i| i.read(cx).shown(blob, Variant::Square))
            });
        let mut this = Self {
            session,
            store,
            paths,
            images,
            name,
            taken: false,
            last_avatar: last_avatar.clone(),
            preview_state: BannerPreviewState::Server {
                prefer_cached,
                loading: None,
            },
            stage,
            saved_source: None,
            saved_framing: BannerFraming::default(),
            save_state: BannerSave::Idle,
            error: None,
            picking: None,
            _subscriptions: subscriptions,
        };
        if !is_default && let Some(blob) = last_avatar {
            this.load_existing(blob, prefer_cached, cx);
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
        let default_blob = default_avatar(&self.session, cx);
        if next != self.last_avatar {
            self.last_avatar = next.clone();
            if is_default_avatar(next.as_ref(), default_blob.as_ref()) {
                self.save_state = BannerSave::Idle;
                if !self.preview_state.is_edited() {
                    self.preview_state = BannerPreviewState::Server {
                        prefer_cached: false,
                        loading: None,
                    };
                    self.saved_source = None;
                    self.saved_framing = BannerFraming::default();
                    self.stage.update(cx, |s, cx| s.clear(cx));
                }
            } else if let Some(blob) = next {
                if matches!(self.save_state, BannerSave::Uploading { .. }) {
                    if let BannerSave::Uploading { source, framing } =
                        std::mem::replace(&mut self.save_state, BannerSave::Idle)
                    {
                        self.saved_source = Some(source);
                        self.saved_framing = framing;
                        self.preview_state = BannerPreviewState::Server {
                            prefer_cached: false,
                            loading: None,
                        };
                    }
                    if let Some((origin, _)) = self.banner_target(cx) {
                        let store = self.store.clone();
                        cx.background_executor()
                            .spawn(async move { stamp_banner_blob(&store, &origin, &blob) })
                            .detach();
                    }
                } else if !self.preview_state.is_edited() {
                    let prefer_cached = self
                        .images
                        .as_ref()
                        .is_some_and(|i| i.read(cx).shown(&blob, Variant::Square));
                    self.load_existing(blob, prefer_cached, cx);
                }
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

    fn load_existing(&mut self, blob: BlobId, prefer_cached: bool, cx: &mut Context<Self>) {
        let Some((origin, dir)) = self.banner_target(cx) else {
            return;
        };
        let store = self.store.clone();
        let media = self.images.as_ref().map(|i| i.read(cx).media().clone());
        let task = cx.spawn(async move |this, cx| {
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
                let BannerPreviewState::Server { loading, .. } = &mut v.preview_state else {
                    return;
                };
                *loading = None;
                if let Some((source, framing, preview)) = loaded {
                    v.saved_source = Some(source.clone());
                    v.saved_framing = framing;
                    v.stage
                        .update(cx, |s, cx| s.set_loaded(source, framing, preview, cx));
                } else {
                    cx.notify();
                }
            });
        });
        self.preview_state = BannerPreviewState::Server {
            prefer_cached,
            loading: Some(task),
        };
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

    fn has_custom_server_picture(&self, cx: &App) -> bool {
        let current = current_avatar(&self.session, cx);
        let default = default_avatar(&self.session, cx);
        !is_default_avatar(current.as_ref(), default.as_ref())
    }

    fn is_saving_banner(&self) -> bool {
        !matches!(self.save_state, BannerSave::Idle)
    }

    fn picture_busy(&self, cx: &App) -> bool {
        self.picking.is_some() || self.is_saving_banner() || self.running(AccountOp::Avatar, cx)
    }

    fn banner_dirty(&self, cx: &App) -> bool {
        let stage = self.stage.read(cx);
        stage.has_source()
            && (self.preview_state.is_edited() || stage.framing_differs_from(self.saved_framing))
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
        self.preview_state = BannerPreviewState::Edited;
        self.error = None;
        self.stage
            .update(cx, |s, cx| s.set_source(source, true, cx));
    }

    fn save_banner(&mut self, cx: &mut Context<Self>) {
        if !self.banner_dirty(cx) || self.picture_busy(cx) {
            return;
        }
        let stage = self.stage.read(cx);
        let Some(source) = stage.source().cloned() else {
            return;
        };
        let framing = stage.framing();
        let target = self.banner_target(cx);
        let store = self.store.clone();
        self.save_state = BannerSave::Encoding;
        self.error = None;
        self.stage.update(cx, |s, cx| s.disarm_zoom(cx));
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
        let saved_source = self.saved_source.clone();
        let saved_framing = self.saved_framing;
        let was_loading = self.preview_state.is_loading();
        self.error = None;
        if saved_source.is_none()
            && !was_loading
            && self.has_custom_server_picture(cx)
            && let Some(blob) = self.last_avatar.clone()
        {
            let prefer_cached = self
                .images
                .as_ref()
                .is_some_and(|i| i.read(cx).shown(&blob, Variant::Square));
            self.load_existing(blob, prefer_cached, cx);
        } else if !was_loading {
            self.preview_state = BannerPreviewState::Server {
                prefer_cached: false,
                loading: None,
            };
        }
        self.stage
            .update(cx, |s, cx| s.restore(saved_source, saved_framing, cx));
    }

    pub fn remove_picture(&mut self, cx: &mut Context<Self>) {
        if self.picture_busy(cx) {
            return;
        }
        let has_custom = self.has_custom_server_picture(cx);
        self.preview_state = BannerPreviewState::Removed;
        self.saved_source = None;
        self.saved_framing = BannerFraming::default();
        self.error = None;
        self.stage.update(cx, |s, cx| s.clear(cx));
        if let Some((origin, dir)) = self.banner_target(cx) {
            let store = self.store.clone();
            cx.background_executor()
                .spawn(async move { clear_banner_source(&store, &origin, &dir) })
                .detach();
        }
        if has_custom {
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::RemoveAvatar, cx));
        }
        cx.notify();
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
        let muted = theme.muted_foreground;
        let danger = theme.danger;

        // Name group.
        let saving_name = self.running(AccountOp::Rename, cx);
        let name_change = self.name_change(cx);
        let can_save_name = !saving_name && matches!(name_change, Ok(Some(_)));
        let name_note: Option<(SharedString, Hsla)> = if self.taken {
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

        // Banner group: live preview + actions; server default shows as fallback when no custom
        // banner is set.
        let stage_w = STAGE_W
            .min(STAGE_MAX_W)
            .min((design_viewport(window).0 - 48.).max(260.));
        let (has_source, zoom_armed) = {
            let stage = self.stage.read(cx);
            (stage.has_source(), stage.is_zoom_armed())
        };
        let has_custom_server = self.has_custom_server_picture(cx);
        let default_blob = default_avatar(&self.session, cx);
        let loading_existing = has_custom_server && self.preview_state.is_loading();
        let stage_preview = match &self.preview_state {
            BannerPreviewState::Server {
                prefer_cached: true,
                ..
            } => match self
                .images
                .as_ref()
                .and_then(|images| picture(images, self.last_avatar.as_ref(), cx))
            {
                Some(cached) => BannerPreview::Cached(cached),
                None => BannerPreview::editable(None),
            },
            BannerPreviewState::Server {
                prefer_cached: false,
                ..
            } => {
                let fallback = if has_source || loading_existing {
                    None
                } else {
                    let blob = if has_custom_server {
                        self.last_avatar.as_ref()
                    } else {
                        default_blob.as_ref()
                    };
                    self.images
                        .as_ref()
                        .and_then(|images| picture(images, blob, cx))
                };
                BannerPreview::editable(fallback)
            }
            BannerPreviewState::Removed => {
                let fallback = (!has_source)
                    .then(|| {
                        self.images
                            .as_ref()
                            .and_then(|images| picture(images, default_blob.as_ref(), cx))
                    })
                    .flatten();
                BannerPreview::editable(fallback)
            }
            BannerPreviewState::Edited => BannerPreview::editable(None),
        };
        let drop_view = cx.weak_entity();
        let click_view = cx.weak_entity();
        let stage = BannerStage::new(
            "profile-banner-stage",
            &self.stage,
            stage_w,
            BannerOverlay::Member {
                name: self.preview_name(cx),
                empty_hint: Some("Drop an image here".into()),
            },
        )
        .debug_selector_id("profile-banner-stage")
        .interactive(has_source)
        .preview(stage_preview)
        .loading(loading_existing)
        .require_arm(true)
        .on_drop_file(move |path, _, cx| {
            let _ = drop_view.update(cx, |v, cx| v.load_dropped(path, cx));
        })
        .on_empty_click(move |window, cx| {
            let _ = click_view.update(cx, |v, cx| v.choose_picture(window, cx));
        });

        let busy = self.picture_busy(cx);
        let dirty = self.banner_dirty(cx);
        let uploading = self.is_saving_banner() || self.running(AccountOp::Avatar, cx);
        let can_remove = has_custom_server || has_source;
        let choose_label = if can_remove {
            "Change banner…"
        } else {
            "Choose banner…"
        };
        let picture_hint: Option<(SharedString, Hsla)> = if let Some(err) = self.error.clone() {
            Some((err, danger))
        } else if zoom_armed {
            Some(("Drag to position · Scroll to zoom".into(), muted))
        } else if has_source || loading_existing {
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
        let hint_slot = div()
            .w(u(stage_w))
            .min_h(u(HINT_LINE_H))
            .text_xs()
            .line_height(u(HINT_LINE_H))
            .when_some(picture_hint, |d, (text, color)| {
                d.text_color(color).child(text)
            });
        let footer_block = div()
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(actions)
            .child(hint_slot);
        let picture_rows = vec![stage.into_any_element(), footer_block.into_any_element()];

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

fn default_avatar(session: &Entity<SessionEntity>, cx: &App) -> Option<BlobId> {
    session
        .read(cx)
        .state()?
        .lobby
        .as_ref()?
        .default_avatar
        .clone()
}

fn is_default_avatar(avatar: Option<&BlobId>, default: Option<&BlobId>) -> bool {
    avatar.is_none() || (default.is_some() && avatar == default)
}
