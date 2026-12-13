//! Shared full-bleed banner backdrop and crisp two-step text drop shadow for Member rows, the
//! Lobby switcher, chat author pills and banner previews. The image sits inside the outer `1 px`
//! rim with `nested_radius`, so no bright image pixel peeks past the rounded corner curve.

pub mod dialog;
pub mod stage;

pub use dialog::{BannerDialog, BannerTarget, open_banner_dialog};
pub use stage::{BannerOverlay, BannerPreview, BannerStage, BannerStageState, STAGE_W};

use gpui::{
    Div, Hsla, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    SharedString, Styled as _, StyledImage as _, black, div, img, prelude::FluentBuilder as _,
};

use crate::scale::u;
use crate::ui::{BORDER, nested_radius};

pub const BANNER_OPACITY: f32 = 1.0;
const BANNER_OFFLINE_OPACITY: f32 = 0.36;
pub const BANNER_RIM_ALPHA: f32 = 0.12;

const SHADOW_NEAR_Y: f32 = 1.;
const SHADOW_FAR_Y: f32 = 2.;
const SHADOW_NEAR_ALPHA: f32 = 0.92;
const SHADOW_FAR_ALPHA: f32 = 0.45;
/// Extra vertical bleed keeps descender drop shadows unclipped while `overflow_hidden` truncates.
const SHADOW_BLEED: f32 = 2.;

/// Full-bleed banner image. Active banners render completely opaque over `surface`; dimmed
/// (offline or deactivated) banners drop the opaque backing so they recede into the sidebar chrome.
pub fn banner_backdrop(
    image: ImageSource,
    surface: Hsla,
    radius: f32,
    dimmed: bool,
) -> impl IntoElement {
    let inner = nested_radius(radius, BORDER);
    let opacity = if dimmed {
        BANNER_OFFLINE_OPACITY
    } else {
        BANNER_OPACITY
    };
    div()
        .absolute()
        .inset(u(BORDER))
        .flex()
        .rounded(u(inner))
        .overflow_hidden()
        .when(!dimmed, |d| d.bg(surface))
        .child(
            img(image)
                .debug_selector(|| "banner-img".into())
                .size_full()
                .rounded(u(inner))
                .object_fit(ObjectFit::Cover)
                .opacity(opacity),
        )
}

/// Solid-color full-bleed banner card drawn when a Member has no custom picture.
pub fn banner_solid_backdrop(
    color: Hsla,
    surface: Hsla,
    radius: f32,
    dimmed: bool,
) -> impl IntoElement {
    let inner = nested_radius(radius, BORDER);
    let fill = if dimmed {
        color.opacity(BANNER_OFFLINE_OPACITY)
    } else {
        color
    };
    div()
        .absolute()
        .inset(u(BORDER))
        .rounded(u(inner))
        .overflow_hidden()
        .when(!dimmed, |d| d.bg(surface))
        .child(div().size_full().rounded(u(inner)).bg(fill))
}

/// Wraps a single-line label over an active banner with a crisp two-step downward drop shadow.
/// Inherits font size, line height and weight from its parent so shadows truncate identically to
/// `foreground`. `scale` is `1.` at normal UI size and `scale_ratio` on magnified crop stages.
pub fn banner_shadowed(text: SharedString, foreground: impl IntoElement, scale: f32) -> Div {
    let bleed = SHADOW_BLEED * scale;
    let layer = |dy: f32, alpha: f32| {
        div()
            .absolute()
            .top(u(bleed + dy * scale))
            .left_0()
            .right_0()
            .truncate()
            .text_color(black().opacity(alpha))
            .child(text.clone())
    };
    div()
        .relative()
        .min_w_0()
        .overflow_hidden()
        .py(u(bleed))
        .my(u(-bleed))
        .child(layer(SHADOW_FAR_Y, SHADOW_FAR_ALPHA))
        .child(layer(SHADOW_NEAR_Y, SHADOW_NEAR_ALPHA))
        .child(foreground)
}

/// Crisp `1 px` rim drawn over a banner card so corners stay clean against dark chrome.
pub fn banner_rim(radius: f32, color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(u(radius))
        .border_1()
        .border_color(color)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Context, Render, RenderImage, TestAppContext, VisualTestContext, Window, px, size};
    use image::{Frame, RgbaImage};

    use super::*;

    struct BoxBanner {
        w: f32,
        h: f32,
        radius: f32,
        img: Arc<RenderImage>,
    }

    impl Render for BoxBanner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(u(self.w))
                .h(u(self.h))
                .rounded(u(self.radius))
                .overflow_hidden()
                .child(banner_backdrop(
                    ImageSource::Render(self.img.clone()),
                    black(),
                    self.radius,
                    false,
                ))
        }
    }

    fn square_image(edge: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new([Frame::new(RgbaImage::new(edge, edge))]))
    }

    #[gpui::test]
    fn square_images_fill_wide_banner_bounds(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        for (edge, w, h, radius) in [(84_u32, 184., 42., 12.), (256_u32, 136., 28., 8.)] {
            let img = square_image(edge);
            let (_, cx) = cx.add_window_view(move |_, _| BoxBanner { w, h, radius, img });
            let cx: &mut VisualTestContext = cx;
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let img_bounds = cx.debug_bounds("banner-img").expect("banner img bounds");
            let expected_size = size(px(w - 2. * BORDER), px(h - 2. * BORDER));
            assert_eq!(
                img_bounds.size, expected_size,
                "{edge}x{edge} inside {w}x{h} must fill exact inset box"
            );
        }
    }
}
