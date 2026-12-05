//! Shared right-fade banner backdrop for Member rows, the Lobby switcher and chat author pills.
//! The image and its gradient scrim sit inside the outer `1 px` rim with `nested_radius`, so no
//! bright image pixel peeks past the rounded corner curve.

use gpui_kit::{
    Hsla, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Styled as _, StyledImage as _, div, img, linear_color_stop, linear_gradient,
};

use crate::scale::u;
use crate::ui::{BORDER, nested_radius};

pub const BANNER_OPACITY: f32 = 0.60;
const BANNER_LEFT_ALPHA: f32 = 0.76;
const BANNER_RIGHT_ALPHA: f32 = 0.13;
const BANNER_OFFLINE_SCALE: f32 = 0.40;

/// Faded banner image with a left-to-right gradient scrim back into `surface`.
pub fn right_fade_banner(
    image: ImageSource,
    surface: Hsla,
    radius: f32,
    dimmed: bool,
) -> impl IntoElement {
    let inner = nested_radius(radius, BORDER);
    let opacity = if dimmed {
        BANNER_OPACITY * BANNER_OFFLINE_SCALE
    } else {
        BANNER_OPACITY
    };
    let scrim = linear_gradient(
        90.,
        linear_color_stop(surface.opacity(BANNER_LEFT_ALPHA), 0.10),
        linear_color_stop(surface.opacity(BANNER_RIGHT_ALPHA), 0.96),
    );
    div()
        .absolute()
        .inset(u(BORDER))
        .flex()
        .rounded(u(inner))
        .overflow_hidden()
        .bg(surface)
        .child(
            img(image)
                .debug_selector(|| "banner-img".into())
                .size_full()
                .rounded(u(inner))
                .object_fit(ObjectFit::Cover)
                .opacity(opacity),
        )
        .child(div().absolute().inset_0().rounded(u(inner)).bg(scrim))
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

    use gpui_kit::{
        Context, Render, RenderImage, TestAppContext, VisualTestContext, Window, px, size,
    };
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
                .child(right_fade_banner(
                    ImageSource::Render(self.img.clone()),
                    gpui_kit::black(),
                    self.radius,
                    false,
                ))
        }
    }

    fn square_image(edge: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new([Frame::new(RgbaImage::new(edge, edge))]))
    }

    #[gpui_kit::test]
    fn square_images_fill_wide_banner_bounds(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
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
