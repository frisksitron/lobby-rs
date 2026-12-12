//! Minimal framing dialog opened after choosing a Member or Lobby banner image.
//! Drag anywhere (even outside the preview box) to position; scroll wheel to zoom.

use std::{path::Path, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use lobby_client::banner::{BannerError, BannerSource};

use super::stage::{BannerOverlay, BannerStage, BannerStageState, STAGE_W};
use crate::components::controls::{DIALOG_PAD_X, DIALOG_PAD_Y, dialog_header};
use crate::kit::{ActiveTheme as _, WindowExt as _, dialog};
use crate::scale::{design_viewport, device, u};
use crate::ui;

const DIALOG_W: f32 = 536.;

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

    fn overlay(&self) -> BannerOverlay {
        match self {
            Self::Member { name } => BannerOverlay::Member {
                name: name.clone(),
                empty_hint: None,
            },
            Self::Lobby { name } => BannerOverlay::Lobby { name: name.clone() },
        }
    }
}

pub struct BannerDialog {
    target: BannerTarget,
    stage: Entity<BannerStageState>,
    error: Option<SharedString>,
    _stage_sub: Subscription,
}

impl BannerDialog {
    pub fn new(target: BannerTarget, source: BannerSource, cx: &mut Context<Self>) -> Self {
        let stage = cx.new(|cx| BannerStageState::with_source(source, cx));
        let _stage_sub = cx.observe(&stage, |_, _, cx| cx.notify());
        Self {
            target,
            stage,
            error: None,
            _stage_sub,
        }
    }

    fn load_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match BannerSource::from_path(path) {
            Ok(source) => {
                self.error = None;
                self.stage
                    .update(cx, |s, cx| s.set_source(source, false, cx));
            }
            Err(err) => {
                self.error = Some(err.to_string().into());
                cx.notify();
            }
        }
    }

    pub fn encode(&self, cx: &App) -> Result<Arc<[u8]>, BannerError> {
        self.stage
            .read(cx)
            .encode()
            .expect("BannerDialog always holds a BannerSource")
    }
}

impl Render for BannerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let stage_w = STAGE_W.min((design_viewport(window).0 - 64.).max(260.));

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
                    .child(BannerStage::new(
                        "banner-crop-stage",
                        &self.stage,
                        stage_w,
                        self.target.overlay(),
                    ))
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
                        if let Ok(bytes) = view_btn.read(cx).encode(cx) {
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
            .on_ok(move |_, window, cx| match view_ok.read(cx).encode(cx) {
                Ok(bytes) => {
                    save_ok(bytes, window, cx);
                    true
                }
                Err(_) => false,
            })
    });
}
