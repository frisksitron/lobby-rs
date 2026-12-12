//! Unstyled avatar primitive (`Avatar`, `AvatarImage`, `AvatarFallback`) built directly on `gpui`.
//!
//! Defaults to circular clipping (`rounded_full()`) with centered fallback initials, while letting
//! callers override shape, borders, and sizing through `Styled`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, Empty, ImageSource, InteractiveElement, Interactivity, IntoElement,
    ObjectFit, ParentElement, Refineable as _, RenderOnce, SharedString, StyleRefinement, Styled,
    StyledImage as _, Window, div, img,
};

/// Image layer rendered inside an [`Avatar`].
pub struct AvatarImage {
    source: ImageSource,
    style: StyleRefinement,
    object_fit: ObjectFit,
}

impl AvatarImage {
    pub fn new(source: impl Into<ImageSource>) -> Self {
        Self {
            source: source.into(),
            style: StyleRefinement::default(),
            object_fit: ObjectFit::Cover,
        }
    }

    pub fn object_fit(mut self, fit: ObjectFit) -> Self {
        self.object_fit = fit;
        self
    }

    fn build(self, fallback: Option<AvatarFallback>) -> AnyElement {
        let mut image = img(self.source).size_full().object_fit(self.object_fit);
        image.style().refine(&self.style);
        if let Some(fallback) = fallback {
            let slot = Rc::new(RefCell::new(Some(fallback.into_any_element())));
            let loading_slot = slot.clone();
            let error_slot = slot;
            image = image
                .with_loading(move || {
                    loading_slot
                        .borrow_mut()
                        .take()
                        .unwrap_or_else(|| Empty.into_any_element())
                })
                .with_fallback(move || {
                    error_slot
                        .borrow_mut()
                        .take()
                        .unwrap_or_else(|| Empty.into_any_element())
                });
        }
        image.into_any_element()
    }
}

impl Styled for AvatarImage {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// Fallback content (typically initials) rendered when an [`Avatar`] has no image or its image
/// cannot be displayed.
#[derive(IntoElement)]
pub struct AvatarFallback {
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl AvatarFallback {
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }
}

impl Default for AvatarFallback {
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for AvatarFallback {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for AvatarFallback {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for AvatarFallback {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut el = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .children(self.children);
        el.style().refine(&self.style);
        el
    }
}

/// Circular (by default) avatar container holding an optional [`AvatarImage`] and
/// [`AvatarFallback`].
#[derive(IntoElement)]
pub struct Avatar {
    base: Div,
    image: Option<AvatarImage>,
    fallback: Option<AvatarFallback>,
    accessibility_label: Option<SharedString>,
}

impl Avatar {
    pub fn new() -> Self {
        let base = div()
            .relative()
            .overflow_hidden()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center();
        Self {
            base,
            image: None,
            fallback: None,
            accessibility_label: None,
        }
    }

    pub fn image(mut self, image: AvatarImage) -> Self {
        self.image = Some(image);
        self
    }

    pub fn fallback(mut self, fallback: AvatarFallback) -> Self {
        self.fallback = Some(fallback);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }
}

impl Default for Avatar {
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for Avatar {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Avatar {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let child = match (self.image, self.fallback) {
            (Some(image), fallback) => Some(image.build(fallback)),
            (None, Some(fallback)) => Some(fallback.into_any_element()),
            (None, None) => None,
        };
        let _ = self.accessibility_label;
        self.base.children(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::u;
    use gpui::{Context, Render, RenderImage, TestAppContext, VisualTestContext, hsla, px};
    use image::{Frame, Rgba, RgbaImage};
    use std::sync::Arc;

    struct AvatarFixture {
        picture: Arc<RenderImage>,
    }

    impl Render for AvatarFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .gap_2()
                .child(
                    Avatar::new()
                        .debug_selector(|| "fallback-avatar".into())
                        .size(u(32.))
                        .fallback(
                            AvatarFallback::new().bg(hsla(0.6, 0.5, 0.4, 1.0)).child(
                                div()
                                    .debug_selector(|| "fallback-initials".into())
                                    .child("AL"),
                            ),
                        ),
                )
                .child(
                    Avatar::new()
                        .debug_selector(|| "image-avatar".into())
                        .size(u(40.))
                        .image(AvatarImage::new(self.picture.clone()).rounded_full())
                        .fallback(AvatarFallback::new().child("IM")),
                )
        }
    }

    #[gpui::test]
    fn renders_fallback_initials_and_image_with_expected_bounds(cx: &mut TestAppContext) {
        let buffer = RgbaImage::from_pixel(4, 4, Rgba([80, 140, 220, 255]));
        let picture = Arc::new(RenderImage::new([Frame::new(buffer)]));
        let (_, visual) = cx.add_window_view(|_, _| AvatarFixture { picture });
        let visual: &mut VisualTestContext = visual;
        visual.update(|window, cx| window.draw(cx).clear(cx));

        let fallback_box = visual
            .debug_bounds("fallback-avatar")
            .expect("fallback avatar bounds");
        let initials_box = visual
            .debug_bounds("fallback-initials")
            .expect("initials bounds");
        assert_eq!(fallback_box.size.width, px(32.));
        assert_eq!(fallback_box.size.height, px(32.));
        let (ac, ic) = (fallback_box.center(), initials_box.center());
        assert!((ac.x - ic.x).abs() <= px(1.) && (ac.y - ic.y).abs() <= px(1.));

        let image_box = visual
            .debug_bounds("image-avatar")
            .expect("image avatar bounds");
        assert_eq!(image_box.size.width, px(40.));
        assert_eq!(image_box.size.height, px(40.));
    }
}
