//! The surfaces Lobby's UI stands on.

use gpui_kit::{
    App, BoxShadow, Corners, Div, Hsla, IntoElement, ParentElement as _, Styled, div, hsla, px, rgb,
};

use super::ChromeDrag;
use crate::kit::ActiveTheme as _;
use crate::scale::{CONTROL_RADIUS, u};

/// Exact hairline ring and elevation shadow matching `gpui-component`'s `popover_style`, so
/// Lobby's popovers, menus, cards and floating toolbars share one pixel-identical edge with kit
/// menus and selects.
pub fn popover_shadow(cx: &App) -> Vec<BoxShadow> {
    let ring = cx.theme().foreground.opacity(0.10);
    let ink = hsla(0., 0., 0., 0.10);
    vec![
        BoxShadow::new(px(0.), px(0.), ring) // px: matches kit popover ring
            .blur_radius(px(0.)) // px: crisp 1px ring
            .spread_radius(px(1.)), // px: 1px outer ring
        BoxShadow::new(px(0.), px(4.), ink) // px: matches kit popover shadow
            .blur_radius(px(3.)) // px: matches kit popover shadow
            .spread_radius(px(-1.)), // px: matches kit popover shadow
        BoxShadow::new(px(0.), px(2.), ink) // px: matches kit popover shadow
            .blur_radius(px(2.)) // px: matches kit popover shadow
            .spread_radius(px(-2.)), // px: matches kit popover shadow
    ]
}

pub fn popover_surface<E: Styled>(element: E, radius: f32, cx: &App) -> E {
    let theme = cx.theme();
    element
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(popover_shadow(cx))
        .rounded(u(radius))
}

/// The width of every border Lobby draws. A border is not scaled and is not a length, so it counts
/// as this many design pixels in [`nested_radius`].
pub const BORDER: f32 = 1.;

/// The corner radius of a box whose outer edge lies `inset` inside the outer edge of a box with
/// corner radius `outer`, so the gap between the two curves is even. `inset` is the outer box's
/// border plus padding, less any negative margin of the inner box. A box that sits that deep
/// has square corners.
pub const fn nested_radius(outer: f32, inset: f32) -> f32 {
    if inset >= outer { 0. } else { outer - inset }
}

/// A visible fill keeps at least the small tier when its inset consumes the exact inner corner.
pub const fn filled_radius(outer: f32, inset: f32) -> f32 {
    let exact = nested_radius(outer, inset);
    let small = nested_radius(CONTROL_RADIUS, 4.);
    if exact < small { small } else { exact }
}

/// The corner of a box around a control with `inset` between their outer edges.
pub const fn enclosing_radius(inner: f32, inset: f32) -> f32 {
    inner + inset
}

pub const SURFACE_PAD: f32 = 8.;

/// The corner of a floating sheet.
pub const SURFACE_RADIUS: f32 = enclosing_radius(CONTROL_RADIUS, BORDER + SURFACE_PAD);

pub(crate) const CHAT_RADIUS: f32 = 12.;
pub(crate) const PAGE_RADIUS: f32 = 12.;
pub(crate) const PAGE_GUTTER: f32 = 7.;
pub(crate) const PAGE_INSET: f32 = 16.;
pub(crate) const PAGE_TOP_INSET: f32 = 7.;

pub(crate) fn page(cx: &App) -> Div {
    Surface::Page
        .div(Corners::all(PAGE_RADIUS), cx)
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
}

/// A page directly under the title bar, with no other panes beside it.
pub(crate) fn full_page(body: impl IntoElement, cx: &App) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(u(PAGE_GUTTER))
        .pb(u(PAGE_GUTTER))
        .children(chrome_gutters(PAGE_GUTTER, 0., PAGE_GUTTER, PAGE_GUTTER))
        .child(
            page(cx)
                .py(u(PAGE_TOP_INSET))
                .flex()
                .flex_col()
                .flex_1()
                .child(body),
        )
}

pub(crate) fn chrome_gutters(left: f32, top: f32, right: f32, bottom: f32) -> [ChromeDrag; 4] {
    let vertical = || div().absolute().top_0().bottom_0();
    let horizontal = || div().absolute().left(u(left)).right(u(right));
    [
        ChromeDrag::new("chrome-left", vertical().left_0().w(u(left))),
        ChromeDrag::new("chrome-top", horizontal().top_0().h(u(top))),
        ChromeDrag::new("chrome-right", vertical().right_0().w(u(right))),
        ChromeDrag::new("chrome-bottom", horizontal().bottom_0().h(u(bottom))),
    ]
}

pub(crate) fn window_chrome(cx: &App) -> Hsla {
    #[cfg(target_os = "windows")]
    return chrome_tint(cx.theme());
    #[cfg(not(target_os = "windows"))]
    return cx.theme().sidebar;
}

const CHROME_OPACITY: f32 = 0.8;
const VOICE_OPACITY: f32 = 0.8;

pub(crate) fn chrome_tint(theme: &crate::kit::Theme) -> Hsla {
    theme.sidebar.opacity(CHROME_OPACITY)
}

pub(crate) fn chrome_secondary() -> Hsla {
    rgb(0xcccfdc).into()
}

pub(crate) fn voice_group() -> Hsla {
    Hsla::from(rgb(0x3d2a70)).opacity(VOICE_OPACITY)
}

pub(crate) fn voice_control_well() -> Hsla {
    gpui_kit::black().opacity(0.28)
}

pub(crate) fn voice_control_hover() -> Hsla {
    gpui_kit::white().opacity(0.14)
}

pub(crate) fn voice_control_active() -> Hsla {
    gpui_kit::white().opacity(0.22)
}

pub(crate) fn voice_join_ring(cx: &App) -> Hsla {
    cx.theme().foreground.opacity(0.55)
}

/// The corner of a box that floats over the window (a popover, a dialog, a toast) whose controls
/// sit `inset` inside its edge. Capped at [`PAGE_RADIUS`] so every popup, card, menu and dialog
/// shares the same crisp corner radius as the chat page and kit menus.
pub const fn overlay_radius(inset: f32) -> f32 {
    let exact = enclosing_radius(CONTROL_RADIUS, inset);
    if exact > PAGE_RADIUS {
        PAGE_RADIUS
    } else {
        exact
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Page,
    Sheet,
    Menu,
    Composer,
    Message,
    OwnMessage,
}

impl Surface {
    pub fn composer_focus_edge(cx: &App) -> Hsla {
        cx.theme().muted_foreground
    }

    pub fn div(self, corners: Corners<f32>, cx: &App) -> Div {
        let base = div()
            .rounded_tl(u(corners.top_left))
            .rounded_tr(u(corners.top_right))
            .rounded_br(u(corners.bottom_right))
            .rounded_bl(u(corners.bottom_left))
            .bg(self.ink(cx));
        if self == Surface::Menu {
            base.shadow(popover_shadow(cx))
        } else {
            base.border_1().border_color(cx.theme().border)
        }
    }

    /// The fill, also used to cut the ring around a presence dot out of its surface.
    pub fn ink(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            Surface::Page => theme.background,
            Surface::OwnMessage => theme.primary,
            Surface::Composer | Surface::Message => theme.accent,
            Surface::Sheet => theme.sidebar,
            Surface::Menu => theme.popover,
        }
    }
}
