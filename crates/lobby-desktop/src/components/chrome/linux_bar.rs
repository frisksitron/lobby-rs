//! Linux window buttons drawn inside gpui-kit's `TitleBar` with its built-in buttons off. The kit
//! still owns dragging, double-click maximize, the window menu, rounded corners and button-layout
//! updates; this adds the round buttons where the desktop's layout puts them.

use std::{rc::Rc, sync::OnceLock};

use gpui_kit::{
    AnyElement, App, ClickEvent, Decorations, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, Refineable as _, RenderOnce, StatefulInteractiveElement as _, StyleRefinement,
    Styled, TestSupportExt as _, Window, WindowButton, WindowButtonLayout, assets::IconName, div,
    prelude::FluentBuilder as _,
};

use crate::kit::{ActiveTheme as _, TitleBar};
use crate::scale::u;
use crate::ui;

const CONTROL: f32 = 24.;
const CONTROL_ICON: f32 = 16.;
const CONTROL_GAP: f32 = 6.;
const CONTROL_EDGE: f32 = 8.;

const REST: f32 = 0.09;
const HOVER: f32 = 0.18;
const PRESSED: f32 = 0.26;
/// How much of itself the bar keeps while its window is not the active one.
const BACKDROP: f32 = 0.55;

type CloseHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(gpui_kit::IntoElement)]
pub struct LinuxBar {
    style: StyleRefinement,
    children: Vec<AnyElement>,
    on_close_window: Option<CloseHandler>,
}

impl LinuxBar {
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            children: Vec::new(),
            on_close_window: None,
        }
    }

    pub fn on_close_window(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close_window = Some(Rc::new(f));
        self
    }
}

impl Styled for LinuxBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for LinuxBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// The buttons the desktop's layout names. The portal's `button-layout` is GNOME's own setting:
/// beside KDE's portal a GTK one is often installed, and it answers with the schema's default,
/// `appmenu:close`, which would leave a Plasma window with no minimize and no maximize. Only a
/// GNOME desktop is asked; every other draws GPUI's default layout.
fn button_layout(cx: &App) -> WindowButtonLayout {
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
        _ => WindowButtonLayout::linux_default(),
    }
}

impl RenderOnce for LinuxBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Nothing to close, minimize or maximize in a fullscreen window: the desktop's way out of
        // it is its own, as in any GNOME or KDE app.
        let client = matches!(window.window_decorations(), Decorations::Client { .. });
        let controls = client && !window.is_fullscreen();

        let (left, right) = if controls {
            let layout = button_layout(cx);
            let offered = window.window_controls();
            let side = |buttons: [Option<WindowButton>; 3]| {
                buttons
                    .into_iter()
                    .flatten()
                    .filter(|button| match button {
                        WindowButton::Minimize => offered.minimize,
                        WindowButton::Maximize => offered.maximize,
                        WindowButton::Close => true,
                    })
                    .map(|button| Control::new(button, self.on_close_window.clone()))
                    .collect::<Vec<_>>()
            };
            (side(layout.left), side(layout.right))
        } else {
            (Vec::new(), Vec::new())
        };
        let has_left = !left.is_empty();
        let has_right = !right.is_empty();
        let strip = |controls: Vec<Control>| {
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(u(CONTROL_GAP))
                .children(controls)
        };

        let mut bar = TitleBar::new()
            .window_controls(false)
            .when(has_left, |bar| bar.pl(u(CONTROL_EDGE)))
            .when(!has_left, |bar| bar.pl(u(crate::components::SURFACE_PAD)))
            .when(has_right, |bar| bar.pr(u(CONTROL_EDGE)));
        bar.style().refine(&self.style);
        bar.when(has_left, |bar| bar.child(strip(left).mr(u(CONTROL_GAP))))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(self.children),
            )
            .when(has_right, |bar| bar.child(strip(right).ml(u(CONTROL_GAP))))
    }
}

#[derive(IntoElement)]
struct Control {
    button: WindowButton,
    on_close_window: Option<CloseHandler>,
}

impl Control {
    fn new(button: WindowButton, on_close_window: Option<CloseHandler>) -> Self {
        Self {
            button,
            on_close_window,
        }
    }
}

impl RenderOnce for Control {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, icon) = match self.button {
            WindowButton::Minimize => ("minimize", IconName::WindowMinimize),
            WindowButton::Maximize if window.is_maximized() => ("restore", IconName::WindowRestore),
            WindowButton::Maximize => ("maximize", IconName::WindowMaximize),
            WindowButton::Close => ("close", IconName::WindowClose),
        };
        let ink = cx.theme().foreground;
        let glyph = if window.is_window_active() {
            ink
        } else {
            ink.opacity(BACKDROP)
        };
        let (button, on_close_window) = (self.button, self.on_close_window);
        div()
            .id(id)
            .test_support()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(u(CONTROL))
            .rounded_full()
            .bg(ink.opacity(REST))
            .hover(|style| style.bg(ink.opacity(HOVER)))
            .active(|style| style.bg(ink.opacity(PRESSED)))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match button {
                    WindowButton::Minimize => {
                        crate::commands::dispatch(crate::commands::Id::Minimize, window, cx)
                    }
                    WindowButton::Maximize => {
                        crate::commands::dispatch(crate::commands::Id::Maximize, window, cx)
                    }
                    WindowButton::Close => match &on_close_window {
                        Some(f) => f(&ClickEvent::default(), window, cx),
                        None => window.remove_window(),
                    },
                }
            })
            .child(ui::Icon::new(icon).size(u(CONTROL_ICON)).text_color(glyph))
    }
}
