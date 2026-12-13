//! Self-owned window title bar, client-side decoration padding, and window corner curvature.
//!
//! Draws Lobby's title bar directly on `gpui`: window drag area, double-click maximize/restore,
//! Windows and Linux caption controls using [`crate::ui::icons::IconName`], macOS traffic-light
//! spacing, and [`window_paddings`] / [`window_corner_radii`] so backdrops and pages fit inside
//! client-side decoration shadow margins.

use std::{rc::Rc, sync::OnceLock};

use gpui::{
    AnyElement, App, ClickEvent, Corners, Decorations, Edges, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement, Pixels, RenderOnce, Role, StatefulInteractiveElement as _,
    StyleRefinement, Styled, TitlebarOptions, Window, WindowButton, WindowButtonLayout,
    WindowControlArea, WindowOptions, div, point, prelude::FluentBuilder as _, px, svg,
};

use crate::scale::u;
use crate::ui::icons::IconName;
use crate::ui::style::{InteractiveElementExt as _, under};
use crate::ui::surface::SURFACE_PAD;
use crate::ui::test_probe::TestSupportExt as _;
use crate::ui::theme::Theme;

/// Default title-bar height in design pixels when the caller does not override it.
pub const DEFAULT_TITLE_BAR_HEIGHT: f32 = 34.;

/// Invisible resize/shadow margin around non-tiled client-decorated windows (Linux CSD).
const CLIENT_SHADOW_MARGIN: f32 = 10.;

/// macOS traffic-light clearance on the left edge when windowed.
const MACOS_TRAFFIC_LIGHT_PAD: f32 = 78.;

/// Windows caption control dimensions (46x34 design px, standard Win11 title-bar hit targets).
const WIN_CAPTION_W: f32 = 46.;
const CAPTION_ICON: f32 = 14.;
const LINUX_CAPTION_SIZE: f32 = 24.;
const LINUX_CAPTION_GAP: f32 = 6.;
const LINUX_CAPTION_EDGE: f32 = 8.;
const INACTIVE_CAPTION_OPACITY: f32 = 0.55;

type CloseHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Outer padding reserved by GPUI for client-side decoration drop shadows.
///
/// Returns zero on server-decorated windows (Windows, macOS) and on fullscreen or maximized
/// windows; on tiled edges of a Linux client-decorated window only the tiled edges collapse to
/// zero.
pub fn window_paddings(window: &Window) -> Edges<Pixels> {
    match window.window_decorations() {
        Decorations::Server => Edges::all(Pixels::ZERO),
        Decorations::Client { tiling } => {
            if window.is_fullscreen() || window.is_maximized() {
                return Edges::all(Pixels::ZERO);
            }
            let margin = px(CLIENT_SHADOW_MARGIN); // px: client-side decoration shadow margin
            Edges {
                top: if tiling.top { Pixels::ZERO } else { margin },
                right: if tiling.right { Pixels::ZERO } else { margin },
                bottom: if tiling.bottom { Pixels::ZERO } else { margin },
                left: if tiling.left { Pixels::ZERO } else { margin },
            }
        }
    }
}

/// Corner radii matching the OS window frame on client-decorated windows.
///
/// Returns square corners on server-decorated, fullscreen, or maximized windows, and squares any
/// corner touching a tiled edge.
pub fn window_corner_radii(window: &Window, cx: &App) -> Corners<Pixels> {
    match window.window_decorations() {
        Decorations::Server => Corners::all(Pixels::ZERO),
        Decorations::Client { tiling } => {
            if window.is_fullscreen() || window.is_maximized() {
                return Corners::all(Pixels::ZERO);
            }
            let radius = cx
                .try_global::<Theme>()
                .map(|t| t.window_radius)
                .unwrap_or(Pixels::ZERO);
            Corners {
                top_left: if tiling.top || tiling.left {
                    Pixels::ZERO
                } else {
                    radius
                },
                top_right: if tiling.top || tiling.right {
                    Pixels::ZERO
                } else {
                    radius
                },
                bottom_left: if tiling.bottom || tiling.left {
                    Pixels::ZERO
                } else {
                    radius
                },
                bottom_right: if tiling.bottom || tiling.right {
                    Pixels::ZERO
                } else {
                    radius
                },
            }
        }
    }
}

/// Self-owned draggable window title bar with platform caption controls.
#[derive(IntoElement)]
pub struct TitleBar {
    style: StyleRefinement,
    children: Vec<AnyElement>,
    show_window_controls: bool,
    on_close_window: Option<CloseHandler>,
}

impl Default for TitleBar {
    fn default() -> Self {
        Self::new()
    }
}

impl TitleBar {
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            children: Vec::new(),
            show_window_controls: true,
            on_close_window: None,
        }
    }

    /// Default [`WindowOptions`] enabling a transparent custom title bar on all platforms.
    pub fn window_options() -> WindowOptions {
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: None,
                appears_transparent: true,
                traffic_light_position: Some(point(
                    px(12.), // px: macOS traffic light x offset
                    px(12.), // px: macOS traffic light y offset
                )),
            }),
            ..Default::default()
        }
    }

    /// Enables or disables built-in minimize, maximize/restore, and close buttons.
    pub fn window_controls(mut self, show: bool) -> Self {
        self.show_window_controls = show;
        self
    }

    /// Overrides the action performed when the close caption control is clicked.
    pub fn on_close_window(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close_window = Some(Rc::new(handler));
        self
    }
}

impl Styled for TitleBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for TitleBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// The portal's `button-layout` is GNOME's own setting: beside KDE's portal a GTK one is often
/// installed and answers with the schema default (`appmenu:close`), leaving a Plasma window with
/// no minimize or maximize. Only query the portal layout on GNOME; other desktops use GPUI's
/// default layout.
fn linux_button_layout(cx: &App) -> WindowButtonLayout {
    static GNOME: OnceLock<bool> = OnceLock::new();
    let gnome = *GNOME.get_or_init(|| {
        std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktops| {
            desktops
                .split(':')
                .any(|desktop| desktop.eq_ignore_ascii_case("GNOME"))
        })
    });
    match cx.button_layout() {
        Some(layout) if gnome => layout,
        _ => WindowButtonLayout {
            left: [None; 3],
            right: [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close),
            ],
        },
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
        let active = window.is_window_active();
        let fullscreen = window.is_fullscreen();
        let client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });

        let macos_left_pad = cfg!(target_os = "macos") && !fullscreen;
        let show_win_controls =
            cfg!(target_os = "windows") && self.show_window_controls && !fullscreen;
        let show_linux_controls = cfg!(target_os = "linux")
            && client_decorated
            && self.show_window_controls
            && !fullscreen;

        let (linux_left, linux_right) = if show_linux_controls {
            let layout = linux_button_layout(cx);
            let offered = window.window_controls();
            let build_side = |buttons: [Option<WindowButton>; 3]| -> Vec<AnyElement> {
                buttons
                    .into_iter()
                    .flatten()
                    .filter(|btn| match btn {
                        WindowButton::Minimize => offered.minimize,
                        WindowButton::Maximize => offered.maximize,
                        WindowButton::Close => true,
                    })
                    .map(|btn| {
                        linux_caption_button(
                            btn,
                            window.is_maximized(),
                            active,
                            self.on_close_window.clone(),
                            &theme,
                        )
                        .into_any_element()
                    })
                    .collect()
            };
            (build_side(layout.left), build_side(layout.right))
        } else {
            (Vec::new(), Vec::new())
        };

        let has_linux_left = !linux_left.is_empty();
        let has_linux_right = !linux_right.is_empty();

        let defaults = StyleRefinement::default()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(u(DEFAULT_TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(theme.title_bar)
            .text_color(theme.foreground)
            .border_b_1()
            .border_color(theme.title_bar_border);

        let mut bar = div()
            .id("title-bar")
            .window_control_area(WindowControlArea::Drag)
            .on_double_click(|_, window, _| {
                window.zoom_window();
            })
            .when(client_decorated, |bar| {
                bar.on_mouse_down(MouseButton::Right, |ev, window, _| {
                    window.show_window_menu(ev.position);
                })
            });
        *bar.style() = self.style;
        let bar = under(bar, defaults);

        let content = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(macos_left_pad, |d| d.pl(u(MACOS_TRAFFIC_LIGHT_PAD)))
            .children(self.children);

        bar.when(cfg!(target_os = "linux") && !has_linux_left, |b| {
            b.pl(u(SURFACE_PAD))
        })
        .when(has_linux_left, |b| {
            b.child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .pl(u(LINUX_CAPTION_EDGE))
                    .pr(u(LINUX_CAPTION_GAP))
                    .gap(u(LINUX_CAPTION_GAP))
                    .children(linux_left),
            )
        })
        .child(content)
        .when(has_linux_right, |b| {
            b.child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .pl(u(LINUX_CAPTION_GAP))
                    .pr(u(LINUX_CAPTION_EDGE))
                    .gap(u(LINUX_CAPTION_GAP))
                    .children(linux_right),
            )
        })
        .when(show_win_controls, |b| {
            b.child(windows_caption_controls(
                window.is_maximized(),
                active,
                self.on_close_window,
                &theme,
            ))
        })
        .test_support()
    }
}

fn caption_icon(icon: IconName, color: gpui::Hsla) -> impl IntoElement {
    svg()
        .path(icon.path())
        .size(u(CAPTION_ICON))
        .flex_shrink_0()
        .text_color(color)
}

fn windows_caption_controls(
    maximized: bool,
    active: bool,
    on_close_window: Option<CloseHandler>,
    theme: &Theme,
) -> impl IntoElement {
    let fg = if active {
        theme.foreground
    } else {
        theme.foreground.opacity(INACTIVE_CAPTION_OPACITY)
    };
    let hover_bg = theme.hover_wash;
    let active_bg = theme.press_wash;
    let close_hover = theme.danger;
    let close_active = theme.danger_active;
    let close_hover_fg = theme.danger_foreground;

    let min_btn = div()
        .id("title-bar-minimize")
        .test_support()
        .occlude()
        .role(Role::Button)
        .aria_label("Minimize")
        .window_control_area(WindowControlArea::Min)
        .flex()
        .items_center()
        .justify_center()
        .w(u(WIN_CAPTION_W))
        .h_full()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.minimize_window();
        })
        .child(caption_icon(IconName::WindowMinimize, fg));

    let (max_id, max_label, max_icon) = if maximized {
        ("title-bar-restore", "Restore", IconName::WindowRestore)
    } else {
        ("title-bar-maximize", "Maximize", IconName::WindowMaximize)
    };
    let max_btn = div()
        .id(max_id)
        .test_support()
        .occlude()
        .role(Role::Button)
        .aria_label(max_label)
        .window_control_area(WindowControlArea::Max)
        .flex()
        .items_center()
        .justify_center()
        .w(u(WIN_CAPTION_W))
        .h_full()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.zoom_window();
        })
        .child(caption_icon(max_icon, fg));

    let close_btn = div()
        .id("title-bar-close")
        .test_support()
        .occlude()
        .role(Role::Button)
        .aria_label("Close")
        .window_control_area(WindowControlArea::Close)
        .flex()
        .items_center()
        .justify_center()
        .w(u(WIN_CAPTION_W))
        .h_full()
        .hover(move |s| s.bg(close_hover).text_color(close_hover_fg))
        .active(move |s| s.bg(close_active).text_color(close_hover_fg))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            match &on_close_window {
                Some(handler) => handler(ev, window, cx),
                None => window.remove_window(),
            }
        })
        .child(caption_icon(IconName::WindowClose, fg));

    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h_full()
        .child(min_btn)
        .child(max_btn)
        .child(close_btn)
}

fn linux_caption_button(
    button: WindowButton,
    maximized: bool,
    active: bool,
    on_close_window: Option<CloseHandler>,
    theme: &Theme,
) -> impl IntoElement {
    let (id, label, icon) = match button {
        WindowButton::Minimize => ("minimize", "Minimize", IconName::WindowMinimize),
        WindowButton::Maximize if maximized => ("restore", "Restore", IconName::WindowRestore),
        WindowButton::Maximize => ("maximize", "Maximize", IconName::WindowMaximize),
        WindowButton::Close => ("close", "Close", IconName::WindowClose),
    };
    let ink = theme.foreground;
    let glyph = if active {
        ink
    } else {
        ink.opacity(INACTIVE_CAPTION_OPACITY)
    };
    let rest_bg = ink.opacity(0.09);
    let hover_bg = ink.opacity(0.18);
    let active_bg = ink.opacity(0.26);

    div()
        .id(id)
        .test_support()
        .occlude()
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(u(LINUX_CAPTION_SIZE))
        .rounded_full()
        .bg(rest_bg)
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            match button {
                WindowButton::Minimize => window.minimize_window(),
                WindowButton::Maximize => window.zoom_window(),
                WindowButton::Close => match &on_close_window {
                    Some(handler) => handler(ev, window, cx),
                    None => window.remove_window(),
                },
            }
        })
        .child(caption_icon(icon, glyph))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, IntoElement, Render, TestAppContext, div, px};

    use super::*;
    use crate::ui::test_probe::Probe;
    #[cfg(target_os = "windows")]
    use crate::ui::test_probe::TestWindowExt as _;

    struct TitleBarFixture {
        close_clicks: Rc<Cell<usize>>,
        show_controls: bool,
    }

    impl Render for TitleBarFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = Rc::clone(&self.close_clicks);
            div().size_full().flex().flex_col().child(
                TitleBar::new()
                    .window_controls(self.show_controls)
                    .h(u(40.))
                    .border_b_0()
                    .on_close_window(move |_, _, _| clicks.set(clicks.get() + 1))
                    .child(div().id("bar-title").child("Lobby").test_support()),
            )
        }
    }

    #[gpui::test]
    fn title_bar_renders_and_invokes_close_callback(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let close_clicks = Rc::new(Cell::new(0));
        let seen = Rc::clone(&close_clicks);
        let (_, mut visual, probe) = Probe::render(cx, move |_, _| TitleBarFixture {
            close_clicks: seen,
            show_controls: true,
        });

        assert!(probe.snapshot("bar-title").is_some());
        assert_eq!(
            visual.update(|window, _| window_paddings(window)),
            Edges::all(px(0.))
        );
        assert_eq!(
            visual.update(|window, cx| window_corner_radii(window, cx)),
            Corners::all(px(0.))
        );

        #[cfg(target_os = "windows")]
        {
            probe.assert_role_label("Button", "Minimize");
            probe.assert_role_label("Button", "Maximize");
            probe.assert_role_label("Button", "Close");
            visual.update(|window, cx| window.click("title-bar-close", cx));
            assert_eq!(close_clicks.get(), 1);
        }

        let opts = TitleBar::window_options();
        assert!(opts.titlebar.is_some());
        assert!(opts.titlebar.unwrap().appears_transparent);
    }

    #[gpui::test]
    fn title_bar_can_hide_built_in_window_controls(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let (_, _, probe) = Probe::render(cx, |_, _| TitleBarFixture {
            close_clicks: Rc::new(Cell::new(0)),
            show_controls: false,
        });
        assert!(probe.snapshot("title-bar-close").is_none());
        assert!(probe.snapshot("title-bar-minimize").is_none());
    }
}
