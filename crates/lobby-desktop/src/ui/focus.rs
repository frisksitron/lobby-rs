//! The keyboard focus ring every control draws: the theme's ring colour on the edge and a band
//! outside it that follows the corners. It sits outside the control, so a clipping parent needs
//! room for it. Also provides [`restore_window_focus`] so closing an overlay never leaves focus
//! stranded in a dropped handle.

use std::collections::HashMap;

use gpui::{
    AbsoluteLength, AnyElement, AnyWindowHandle, App, Corners, FocusHandle, Global,
    IntoElement as _, Pixels, StyleRefinement, Styled as _, WeakFocusHandle, Window, div, px,
};

pub(super) const RING_WIDTH: f32 = 3.;

#[derive(Default)]
struct WindowRoots(HashMap<AnyWindowHandle, WeakFocusHandle>);

impl Global for WindowRoots {}

/// Registers a window's root focus handle as the restoration floor for [`restore_window_focus`].
#[allow(dead_code)]
pub fn set_window_root(handle: &FocusHandle, window: &Window, cx: &mut App) {
    let key = window.window_handle();
    if cx.try_global::<WindowRoots>().is_none() {
        cx.set_global(WindowRoots::default());
    }
    let roots = cx.global_mut::<WindowRoots>();
    roots.0.retain(|_, weak| weak.upgrade().is_some());
    roots.0.insert(key, handle.downgrade());
}

fn window_root(window: &Window, cx: &App) -> Option<FocusHandle> {
    let key = window.window_handle();
    cx.try_global::<WindowRoots>()?
        .0
        .get(&key)
        .and_then(WeakFocusHandle::upgrade)
}

/// Restores keyboard focus to `fallback` when it is still valid in `window`, or falls back to
/// focusing the window root so focus is never left stranded in a dropped overlay.
#[allow(dead_code)]
pub fn restore_window_focus(fallback: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
    let root = window_root(window, cx);
    if let Some(handle) = fallback {
        let valid = match &root {
            Some(root) => handle == root || root.contains(handle, window),
            None => true,
        };
        if valid {
            window.focus(handle, cx);
            return;
        }
    }
    if let Some(ancestor) = window.focus_lost_restore_target(cx) {
        window.focus(&ancestor, cx);
        return;
    }
    if let Some(root) = root {
        window.focus(&root, cx);
    } else {
        window.blur(cx);
    }
}

/// The ring around a control whose box is `style`, for its caller to add as a child. The caller
/// also gives the control's own edge the ring colour, where it has one.
pub fn ring(style: &StyleRefinement, window: &Window, cx: &App) -> AnyElement {
    let rem = window.rem_size();
    let length = |l: Option<AbsoluteLength>| l.map(|l| l.to_pixels(rem)).unwrap_or_default();
    let radii = &style.corner_radii;
    let borders = &style.border_widths;
    let width = px(RING_WIDTH); // px: the ring is an edge, as wide at every UI scale
    let corner = |r: Option<AbsoluteLength>| length(r) + width;
    let radius = Corners {
        top_left: corner(radii.top_left),
        top_right: corner(radii.top_right),
        bottom_left: corner(radii.bottom_left),
        bottom_right: corner(radii.bottom_right),
    };
    let edge = |border: Option<AbsoluteLength>| -> Pixels { -(width + length(border)) };
    div()
        .flex_none()
        .absolute()
        .top(edge(borders.top))
        .left(edge(borders.left))
        .right(edge(borders.right))
        .bottom(edge(borders.bottom))
        .border(width)
        .border_color(super::contrast::colours(cx).focus)
        .rounded_tl(radius.top_left)
        .rounded_tr(radius.top_right)
        .rounded_bl(radius.bottom_left)
        .rounded_br(radius.bottom_right)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, TestAppContext,
    };

    struct FocusTree {
        root: FocusHandle,
        control: FocusHandle,
        overlay: FocusHandle,
    }

    impl Render for FocusTree {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .track_focus(&self.root)
                .child(div().track_focus(&self.control))
                .child(div().track_focus(&self.overlay))
        }
    }

    #[gpui::test]
    fn restore_window_focus_uses_valid_fallback_or_window_root(cx: &mut TestAppContext) {
        let (view, visual) = cx.add_window_view(|_, cx| FocusTree {
            root: cx.focus_handle(),
            control: cx.focus_handle(),
            overlay: cx.focus_handle(),
        });
        visual.update(|window, cx| {
            let unmounted = cx.focus_handle();
            let (root, control, overlay) = view.read_with(cx, |v, _| {
                (v.root.clone(), v.control.clone(), v.overlay.clone())
            });

            // Without a registered root, None blurs cleanly out of the overlay.
            window.focus(&overlay, cx);
            assert!(overlay.is_focused(window));
            restore_window_focus(None, window, cx);
            assert!(!overlay.is_focused(window));
            assert!(window.focused(cx).is_none());

            // With a registered root, valid handles restore directly.
            set_window_root(&root, window, cx);
            window.focus(&overlay, cx);
            restore_window_focus(Some(&control), window, cx);
            assert!(control.is_focused(window));

            // An unmounted handle falls back to the window root instead of stranding focus.
            window.focus(&overlay, cx);
            restore_window_focus(Some(&unmounted), window, cx);
            assert!(root.is_focused(window));

            // None also lands on the window root.
            window.focus(&overlay, cx);
            restore_window_focus(None, window, cx);
            assert!(root.is_focused(window));
        });
    }
}
