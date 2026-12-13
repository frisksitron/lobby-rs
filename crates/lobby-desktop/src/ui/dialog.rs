//! Self-owned modal dialogs and alerts with non-interactive [`Leaving`] exit ghosts.
//!
//! Dismissing a dialog removes its active interactive state, backdrop click blocker, and
//! [`crate::ui::focus_trap::FocusTrap`] immediately, pushing a non-interactive 120 ms [`Leaving`]
//! ghost (skipped under reduced motion) so clicks underneath succeed on the very next frame. The
//! backdrop respects [`crate::ui::title_bar::window_paddings`] so Linux client-side decoration
//! shadow margins are never dimmed, and dialog content is wrapped in [`Raised`] so nested controls
//! step up their surface fills automatically.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, div, hsla,
    prelude::FluentBuilder as _, px, svg,
};

use crate::scale::u;
use crate::ui::focus_trap::{FocusTrapElement as _, focus_first_in_trap};
use crate::ui::icons::IconName;
use crate::ui::motion_core::{Leaving, reduced_motion};
use crate::ui::root::WindowExt as _;
use crate::ui::style::under;
use crate::ui::surface::{BORDER, overlay_radius};
use crate::ui::test_probe::TestSupportExt as _;
use crate::ui::theme::{ActiveTheme as _, Raised, Theme};
use crate::ui::title_bar::{window_corner_radii, window_paddings};

const DIALOG_RADIUS: f32 = overlay_radius(BORDER + 16.);
const DEFAULT_DIALOG_W: f32 = 440.;
const DEFAULT_ALERT_W: f32 = 400.;
const DIALOG_PAD: f32 = 20.;
const CLOSE_SIZE: f32 = 26.;
const CLOSE_ICON: f32 = 14.;

type DecisionCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) -> bool>;
type CloseCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Unique identifier for an open dialog in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DialogId(pub(crate) u64);

impl DialogId {
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// Visual entrance and exit motion style for a [`Dialog`] or [`AlertDialog`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DialogEntrance {
    None,
    Fade,
    #[default]
    FadeSlide,
}

/// Right-aligned action row at the bottom of a [`Dialog`] or [`AlertDialog`].
#[derive(IntoElement, Default)]
pub struct DialogFooter {
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl DialogFooter {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Styled for DialogFooter {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for DialogFooter {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for DialogFooter {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let defaults = StyleRefinement::default()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap(u(8.));
        let mut row = div().children(self.children);
        *row.style() = self.style;
        under(row, defaults)
    }
}

/// Modal dialog builder passed to [`WindowExt::open_dialog`] and [`open`].
pub struct Dialog {
    title: Option<SharedString>,
    children: Vec<AnyElement>,
    footer: Option<AnyElement>,
    style: StyleRefinement,
    entrance: DialogEntrance,
    close_button: bool,
    overlay_closable: bool,
    keyboard: bool,
    on_ok: Option<DecisionCallback>,
    on_cancel: Option<DecisionCallback>,
    on_close: Option<CloseCallback>,
}

impl Default for Dialog {
    fn default() -> Self {
        Self::new()
    }
}

impl Dialog {
    pub fn new() -> Self {
        Self {
            title: None,
            children: Vec::new(),
            footer: None,
            style: StyleRefinement::default(),
            entrance: DialogEntrance::FadeSlide,
            close_button: true,
            overlay_closable: true,
            keyboard: true,
            on_ok: None,
            on_cancel: None,
            on_close: None,
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn entrance(mut self, entrance: DialogEntrance) -> Self {
        self.entrance = entrance;
        self
    }

    pub fn close_button(mut self, show: bool) -> Self {
        self.close_button = show;
        self
    }

    pub fn overlay_closable(mut self, closable: bool) -> Self {
        self.overlay_closable = closable;
        self
    }

    pub fn keyboard(mut self, enabled: bool) -> Self {
        self.keyboard = enabled;
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    pub fn on_ok(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_ok = Some(Rc::new(f));
        self
    }

    pub fn on_cancel(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub(crate) fn into_built(self) -> BuiltDialog {
        BuiltDialog {
            is_alert: false,
            title: self.title,
            description: None,
            icon: None,
            children: self.children,
            footer: self.footer,
            style: self.style,
            entrance: self.entrance,
            close_button: self.close_button,
            overlay_closable: self.overlay_closable,
            keyboard: self.keyboard,
            on_ok: self.on_ok,
            on_cancel: self.on_cancel,
            on_close: self.on_close,
        }
    }
}

impl Styled for Dialog {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Modal confirmation/alert dialog builder passed to [`WindowExt::open_alert_dialog`] and
/// [`open_alert`].
pub struct AlertDialog {
    title: Option<SharedString>,
    description: Option<SharedString>,
    icon: Option<AnyElement>,
    children: Vec<AnyElement>,
    footer: Option<AnyElement>,
    style: StyleRefinement,
    entrance: DialogEntrance,
    confirm: bool,
    on_ok: Option<DecisionCallback>,
    on_cancel: Option<DecisionCallback>,
    on_close: Option<CloseCallback>,
}

impl Default for AlertDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl AlertDialog {
    pub fn new() -> Self {
        Self {
            title: None,
            description: None,
            icon: None,
            children: Vec::new(),
            footer: None,
            style: StyleRefinement::default(),
            entrance: DialogEntrance::FadeSlide,
            confirm: false,
            on_ok: None,
            on_cancel: None,
            on_close: None,
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    /// Marks this alert as a confirmation dialog accepting Enter/Escape decisions.
    pub fn confirm(mut self) -> Self {
        self.confirm = true;
        self
    }

    pub fn entrance(mut self, entrance: DialogEntrance) -> Self {
        self.entrance = entrance;
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    pub fn on_ok(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_ok = Some(Rc::new(f));
        self
    }

    pub fn on_cancel(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub(crate) fn into_built(self) -> BuiltDialog {
        BuiltDialog {
            is_alert: true,
            title: self.title,
            description: self.description,
            icon: self.icon,
            children: self.children,
            footer: self.footer,
            style: self.style,
            entrance: self.entrance,
            close_button: false,
            overlay_closable: false,
            keyboard: true,
            on_ok: self.on_ok,
            on_cancel: self.on_cancel,
            on_close: self.on_close,
        }
    }
}

impl Styled for AlertDialog {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for AlertDialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Opens a [`Dialog`] styled with Lobby's theme surface, radius, and `FadeSlide` entrance.
pub fn open(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    window.open_dialog(cx, move |dialog, window, cx| {
        let theme = cx.theme();
        build(
            dialog
                .entrance(DialogEntrance::FadeSlide)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .rounded(u(DIALOG_RADIUS)),
            window,
            cx,
        )
    })
}

/// [`open`] for an [`AlertDialog`].
pub fn open_alert(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
) -> DialogId {
    window.open_alert_dialog(cx, move |alert, window, cx| {
        let theme = cx.theme();
        build(
            alert
                .entrance(DialogEntrance::FadeSlide)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .rounded(u(DIALOG_RADIUS)),
            window,
            cx,
        )
    })
}

pub(crate) struct BuiltDialog {
    pub(crate) is_alert: bool,
    pub(crate) title: Option<SharedString>,
    pub(crate) description: Option<SharedString>,
    pub(crate) icon: Option<AnyElement>,
    pub(crate) children: Vec<AnyElement>,
    pub(crate) footer: Option<AnyElement>,
    pub(crate) style: StyleRefinement,
    pub(crate) entrance: DialogEntrance,
    pub(crate) close_button: bool,
    pub(crate) overlay_closable: bool,
    pub(crate) keyboard: bool,
    pub(crate) on_ok: Option<DecisionCallback>,
    pub(crate) on_cancel: Option<DecisionCallback>,
    pub(crate) on_close: Option<CloseCallback>,
}

/// Non-interactive visual snapshot faded out by a [`Leaving`] ghost after a dialog closes.
#[derive(Clone)]
pub(crate) struct DialogGhost {
    id: DialogId,
    is_alert: bool,
    title: Option<SharedString>,
    description: Option<SharedString>,
    style: StyleRefinement,
    entrance: DialogEntrance,
}

pub(crate) type DialogBuilder = Rc<dyn Fn(&mut Window, &mut App) -> BuiltDialog>;

pub(crate) struct ActiveDialog {
    pub(crate) id: DialogId,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) opened_at: Instant,
    pub(crate) builder: DialogBuilder,
    pub(crate) latest_close: Rc<RefCell<Option<CloseCallback>>>,
    pub(crate) latest_ghost: Rc<RefCell<DialogGhost>>,
    pub(crate) initial_focus_done: Rc<Cell<bool>>,
}

impl ActiveDialog {
    pub(crate) fn new(
        id: DialogId,
        focus_handle: FocusHandle,
        opened_at: Instant,
        is_alert: bool,
        builder: DialogBuilder,
    ) -> Self {
        Self {
            id,
            focus_handle,
            opened_at,
            builder,
            latest_close: Rc::new(RefCell::new(None)),
            latest_ghost: Rc::new(RefCell::new(DialogGhost {
                id,
                is_alert,
                title: None,
                description: None,
                style: StyleRefinement::default(),
                entrance: DialogEntrance::FadeSlide,
            })),
            initial_focus_done: Rc::new(Cell::new(false)),
        }
    }

    pub(crate) fn snapshot_ghost(&self) -> DialogGhost {
        self.latest_ghost.borrow().clone()
    }

    pub(crate) fn take_close_callback(&self) -> Option<CloseCallback> {
        self.latest_close.borrow_mut().take()
    }
}

fn dialog_shadow(theme: &Theme) -> Vec<BoxShadow> {
    let ring = theme.foreground.opacity(0.10);
    let ink = hsla(0., 0., 0., 0.24);
    vec![
        BoxShadow::new(px(0.), px(0.), ring) // px: crisp 1px outer ring
            .blur_radius(px(0.)) // px: crisp 1px outer ring
            .spread_radius(px(1.)), // px: crisp 1px outer ring
        BoxShadow::new(px(0.), px(12.), ink) // px: modal elevation shadow
            .blur_radius(px(28.)) // px: modal elevation shadow
            .spread_radius(px(-4.)), // px: modal elevation shadow
    ]
}

fn entrance_progress(
    opened_at: Instant,
    entrance: DialogEntrance,
    theme: &Theme,
    window: &mut Window,
    cx: &App,
) -> f32 {
    if entrance == DialogEntrance::None || reduced_motion(cx) {
        return 1.0;
    }
    let duration = theme.motion.duration_normal;
    if duration == Duration::ZERO {
        return 1.0;
    }
    let elapsed = cx
        .background_executor()
        .now()
        .saturating_duration_since(opened_at);
    if elapsed >= duration {
        return 1.0;
    }
    window.request_animation_frame();
    let raw = elapsed.as_secs_f32() / duration.as_secs_f32();
    theme.motion.easing_enter.apply(raw)
}

/// Renders one active, interactive modal dialog with client-bounds backdrop, focus trap, and
/// [`Raised`] elevation context.
pub(crate) fn render_active_dialog(
    active: &ActiveDialog,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let built = (active.builder)(window, cx);
    if !active.initial_focus_done.replace(true) {
        let dialog_focus = active.focus_handle.clone();
        window.defer(cx, move |window, cx| {
            if window.focused(cx).as_ref() == Some(&dialog_focus) {
                focus_first_in_trap(&dialog_focus, window, cx);
            }
        });
    }
    *active.latest_close.borrow_mut() = built.on_close.clone();
    *active.latest_ghost.borrow_mut() = DialogGhost {
        id: active.id,
        is_alert: built.is_alert,
        title: built.title.clone(),
        description: built.description.clone(),
        style: built.style.clone(),
        entrance: built.entrance,
    };

    let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
    let progress = entrance_progress(active.opened_at, built.entrance, &theme, window, cx);
    let slide_y = match built.entrance {
        DialogEntrance::FadeSlide => {
            let dist = built_slide_distance(&theme, window);
            dist * (1.0 - progress)
        }
        DialogEntrance::None | DialogEntrance::Fade => Pixels::ZERO,
    };

    let pad = window_paddings(window);
    let corners = window_corner_radii(window, cx);
    let scrim = theme.overlay.opacity(progress);
    let id = active.id;

    let cancel_for_backdrop = built.on_cancel.clone();
    let cancel_for_close = built.on_cancel.clone();
    let cancel_for_action = built.on_cancel.clone();
    let overlay_closable = built.overlay_closable;

    let ok_for_key = built.on_ok.clone();
    let cancel_for_key = built.on_cancel.clone();
    let keyboard = built.keyboard;

    let close_btn = built.close_button.then(|| {
        let hover_bg = theme.hover_wash;
        let icon_color = theme.muted_foreground;
        div()
            .id(("dialog-close", id.0))
            .test_support()
            .occlude()
            .role(Role::Button)
            .aria_label("Close")
            .absolute()
            .top(u(16.))
            .right(u(16.))
            .size(u(CLOSE_SIZE))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |ev, window, cx| {
                cx.stop_propagation();
                if cancel_for_close
                    .as_ref()
                    .is_none_or(|cb| cb(ev, window, cx))
                {
                    window.close_dialog_by_id(id, cx);
                }
            })
            .child(
                svg()
                    .path(IconName::Close.path())
                    .size(u(CLOSE_ICON))
                    .text_color(icon_color),
            )
    });

    let header = if built.icon.is_some() || built.title.is_some() || built.description.is_some() {
        let title_col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(u(6.))
            .when_some(built.title.clone(), |d, title| {
                d.child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.popover_foreground)
                        .when(built.close_button, |t| t.pr(u(24.)))
                        .child(title),
                )
            })
            .when_some(built.description.clone(), |d, desc| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(desc),
                )
            });
        Some(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(u(12.))
                .w_full()
                .children(built.icon)
                .child(title_col),
        )
    } else {
        None
    };

    let body = if built.children.is_empty() {
        None
    } else {
        Some(
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .children(built.children),
        )
    };

    let default_w = if built.is_alert {
        DEFAULT_ALERT_W
    } else {
        DEFAULT_DIALOG_W
    };
    let card_defaults = StyleRefinement::default()
        .relative()
        .flex()
        .flex_col()
        .w(u(default_w))
        .max_w_full()
        .p(u(DIALOG_PAD))
        .gap(u(16.))
        .rounded(u(DIALOG_RADIUS))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(dialog_shadow(&theme));

    let role = if built.is_alert {
        Role::AlertDialog
    } else {
        Role::Dialog
    };
    let label = built.title.clone().unwrap_or_else(|| {
        if built.is_alert {
            SharedString::new_static("Alert")
        } else {
            SharedString::new_static("Dialog")
        }
    });

    let inner_content = Raised::new(
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(u(16.))
            .children(header)
            .children(body)
            .children(built.footer),
    );

    let mut card = div()
        .id("dialog")
        .test_support()
        .occlude()
        .role(role)
        .aria_label(label)
        .track_focus(&active.focus_handle)
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_action(move |_: &crate::ui::input::Cancel, window, cx| {
            if cancel_for_action
                .as_ref()
                .is_none_or(|cb| cb(&ClickEvent::default(), window, cx))
            {
                window.close_dialog_by_id(id, cx);
            }
        })
        .when(keyboard, |d| {
            d.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let mods = ev.keystroke.modifiers;
                if mods.control || mods.alt || mods.platform {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        let should_close = match &cancel_for_key {
                            Some(cb) => cb(&ClickEvent::default(), window, cx),
                            None => true,
                        };
                        if should_close {
                            window.close_dialog_by_id(id, cx);
                        }
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(cb) = &ok_for_key {
                            let should_close = cb(&ClickEvent::default(), window, cx);
                            if should_close {
                                window.close_dialog_by_id(id, cx);
                            }
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            })
        })
        .child(inner_content)
        .children(close_btn);
    *card.style() = built.style;
    let card = under(card, card_defaults)
        .opacity(progress)
        .mt(slide_y)
        .focus_trap(("dialog-focus-trap", id.0), &active.focus_handle);

    div()
        .id(("dialog-instance", id.0))
        .absolute()
        .top(pad.top)
        .right(pad.right)
        .bottom(pad.bottom)
        .left(pad.left)
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .bg(scrim)
        .flex()
        .items_center()
        .justify_center()
        .p(u(16.))
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            if !overlay_closable {
                return;
            }
            let should_close = match &cancel_for_backdrop {
                Some(cb) => cb(&ClickEvent::default(), window, cx),
                None => true,
            };
            if should_close {
                window.close_dialog_by_id(id, cx);
            }
        })
        .child(card)
        .into_any_element()
}

/// Renders a non-interactive fading exit ghost for a dialog that has already closed.
///
/// Installs no mouse listeners, no `occlude()`, no `track_focus()`, no `FocusTrap`, and no
/// `.test_support()` so pointer clicks and automation reach the app underneath immediately.
pub(crate) fn render_leaving_dialog(
    ghost: &Leaving<DialogGhost>,
    now: Instant,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let alpha = ghost.opacity(now)?;
    let snap = ghost.value();
    let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
    let pad = window_paddings(window);
    let corners = window_corner_radii(window, cx);
    let slide_y = match snap.entrance {
        DialogEntrance::FadeSlide => built_slide_distance(&theme, window) * (1.0 - alpha),
        DialogEntrance::None | DialogEntrance::Fade => Pixels::ZERO,
    };

    let default_w = if snap.is_alert {
        DEFAULT_ALERT_W
    } else {
        DEFAULT_DIALOG_W
    };
    let card_defaults = StyleRefinement::default()
        .relative()
        .flex()
        .flex_col()
        .w(u(default_w))
        .max_w_full()
        .p(u(DIALOG_PAD))
        .gap(u(12.))
        .rounded(u(DIALOG_RADIUS))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(dialog_shadow(&theme));

    let mut card = div()
        .when_some(snap.title.clone(), |d, title| {
            d.child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.popover_foreground)
                    .child(title),
            )
        })
        .when_some(snap.description.clone(), |d, desc| {
            d.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(desc),
            )
        });
    *card.style() = snap.style.clone();
    let card = under(card, card_defaults).opacity(alpha).mt(slide_y);

    Some(
        div()
            .id(("dialog-leaving", snap.id.0))
            .absolute()
            .top(pad.top)
            .right(pad.right)
            .bottom(pad.bottom)
            .left(pad.left)
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
            .rounded_bl(corners.bottom_left)
            .rounded_br(corners.bottom_right)
            .bg(theme.overlay.opacity(alpha))
            .flex()
            .items_center()
            .justify_center()
            .p(u(16.))
            .child(card)
            .into_any_element(),
    )
}

fn built_slide_distance(theme: &Theme, window: &Window) -> Pixels {
    theme.motion.distance_short.to_pixels(window.rem_size())
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc, time::Duration};

    use gpui::{
        AppContext as _, Context, FocusHandle, IntoElement, Render, TestAppContext,
        VisualTestContext, div, px,
    };

    use super::*;
    use crate::ui::motion_core::LEAVING_DURATION;
    use crate::ui::root::Root;
    use crate::ui::test_probe::{Probe, TestWindowExt as _};

    struct AppFixture {
        under_clicks: Rc<Cell<usize>>,
        button_focus: FocusHandle,
    }

    impl Render for AppFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = Rc::clone(&self.under_clicks);
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("under-button")
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Under")
                        .track_focus(&self.button_focus)
                        .w(px(140.))
                        .h(px(40.))
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                )
        }
    }

    #[derive(IntoElement)]
    struct DepthReader(Rc<Cell<u8>>);

    impl RenderOnce for DepthReader {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            self.0.set(Raised::depth(window, cx));
            div().child("Inside dialog")
        }
    }

    #[gpui::test]
    fn dialog_close_immediately_clears_active_state_restores_focus_and_allows_clicks_under_ghost(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            Theme::init(cx);
            cx.set_reduce_motion(false);
        });
        let under_clicks = Rc::new(Cell::new(0));
        let depth = Rc::new(Cell::new(0));
        let clicks_ref = Rc::clone(&under_clicks);

        let win = cx.add_window(|window, cx| {
            let app = cx.new(|cx| AppFixture {
                under_clicks: clicks_ref,
                button_focus: cx.focus_handle().tab_stop(true),
            });
            Root::new(app, window, cx)
        });
        let mut visual = VisualTestContext::from_window(win.into(), cx);
        let button_focus = visual.update(|window, cx| {
            let root = Root::read(window, cx).unwrap();
            let app = root.view().clone().downcast::<AppFixture>().unwrap();
            let handle = app.read(cx).button_focus.clone();
            window.focus(&handle, cx);
            window.render_frame(cx);
            handle
        });
        assert!(visual.update(|window, _| button_focus.is_focused(window)));

        // Open dialog and verify AccessKit Role::Dialog and Raised depth.
        let closed_count = Rc::new(Cell::new(0));
        let closed_cb = Rc::clone(&closed_count);
        let dialog_depth = Rc::clone(&depth);
        visual.update(|window, cx| {
            open(window, cx, move |dialog, _, _| {
                let closed_cb = Rc::clone(&closed_cb);
                let dialog_depth = Rc::clone(&dialog_depth);
                dialog
                    .title("Confirm Action")
                    .child(DepthReader(dialog_depth))
                    .on_close(move |_, _, _| closed_cb.set(closed_cb.get() + 1))
            });
        });

        let probe = Probe::capture(&mut visual);
        assert!(visual.update(|window, cx| window.has_active_dialog(cx)));
        probe.assert_role_label("Dialog", "Confirm Action");
        assert!(probe.snapshot("dialog").is_some());
        assert_eq!(depth.get(), 1, "dialog content runs inside Raised");

        // Close dialog: active state clears immediately, ghost runs, focus restores, click passes
        // straight through to the button underneath while the 120 ms ghost is still fading.
        visual.update(|window, cx| {
            window.close_dialog(cx);
        });
        assert!(!visual.update(|window, cx| window.has_active_dialog(cx)));
        assert_eq!(closed_count.get(), 1);
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().leaving_dialog_count()),
            1,
            "120 ms Leaving ghost is fading out"
        );
        assert!(
            visual.update(|window, _| button_focus.is_focused(window)),
            "focus restored immediately via restore_window_focus"
        );

        // Clicking underneath succeeds IMMEDIATELY even before the 120 ms ghost finishes!
        visual.update(|window, cx| {
            window.render_frame(cx);
            window.click("under-button", cx);
        });
        assert_eq!(
            under_clicks.get(),
            1,
            "non-interactive Leaving ghost must not block clicks underneath"
        );

        // Advancing past 120 ms retires the ghost cleanly.
        visual
            .executor()
            .advance_clock(LEAVING_DURATION + Duration::from_millis(1));
        visual.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().leaving_dialog_count()),
            0
        );
    }

    #[gpui::test]
    fn alert_dialog_exposes_alert_role_and_escape_closes_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            Theme::init(cx);
            cx.set_reduce_motion(true);
        });
        let win = cx.add_window(|window, cx| {
            let app = cx.new(|cx| AppFixture {
                under_clicks: Rc::new(Cell::new(0)),
                button_focus: cx.focus_handle().tab_stop(true),
            });
            Root::new(app, window, cx)
        });
        let mut visual = VisualTestContext::from_window(win.into(), cx);

        let cancelled = Rc::new(Cell::new(false));
        let flag = Rc::clone(&cancelled);
        visual.update(|window, cx| {
            open_alert(window, cx, move |alert, _, _| {
                let flag = Rc::clone(&flag);
                alert
                    .title("Leave Lobby")
                    .description("You are currently in Voice.")
                    .confirm()
                    .on_cancel(move |_, _, _| {
                        flag.set(true);
                        true
                    })
            });
        });

        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("AlertDialog", "Leave Lobby");

        visual.update(|window, cx| window.press("escape", cx));
        assert!(cancelled.get());
        assert!(!visual.update(|window, cx| window.has_active_dialog(cx)));
        // Under reduced motion no Leaving ghost is retained.
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().leaving_dialog_count()),
            0
        );
    }
}
