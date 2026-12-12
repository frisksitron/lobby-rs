//! Lobby's button built directly on `gpui`: press, Enter and Space in [`PRESSABLE`],
//! `:focus-visible`, `Role::Button` accessibility, Lobby's look for a [`Variant`] at a [`Size`],
//! an icon, loading and a tooltip. A Main, Other and Destructive are keys that a press pushes down
//! (`ui::key`). Quiet answers with colour alone.
//!
//! ```ignore
//! Button::new("settings-toggle")
//!     .size(Size::Bar)
//!     .icon(IconName::Settings)
//!     .accessibility_label("Settings")
//!     .tooltip("Settings (Ctrl+,)")
//!     .selected(open)
//!     .on_click(|_, window, cx| ..)
//! ```

use std::rc::Rc;

use gpui::{
    AnyElement, App, Background, ClickEvent, Div, ElementId, Entity, FocusHandle, Hsla,
    InteractiveElement, Interactivity, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    NoAction, ParentElement, Pixels, Refineable as _, RenderOnce, Role, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Toggled, Window, div,
    prelude::FluentBuilder as _, relative, white,
};

use super::{
    Icon, Size, Spinner, contrast, focus, focus_visible,
    key::{self, Key},
    motion,
    style::{GlobalState, Selectable, h_flex},
    test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
    theme::ActiveTheme as _,
    tooltip::with_tooltip,
};
use crate::scale::u;

/// The key context of a control that Enter and Space press while it has the focus. GPUI runs a
/// key binding before the focused element sees the key, so without this a dialog's Enter =
/// Confirm would beat its focused Cancel.
pub const PRESSABLE: &str = "Pressable";

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", NoAction, Some(PRESSABLE)),
        KeyBinding::new("space", NoAction, Some(PRESSABLE)),
    ]);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Variant {
    /// The default commit of its surface, the one Enter runs.
    Main,
    /// A quiet command among others: toolbars, the title bar, Cancel.
    #[default]
    Quiet,
    /// A command that stands on its own.
    Other,
    /// A commit that destroys or leaves something.
    Destructive,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: Stateful<Div>,
    focus_override: Option<FocusHandle>,
    variant: Variant,
    size: Size,
    icon: Option<Icon>,
    label: Option<SharedString>,
    accessibility_label: Option<SharedString>,
    tooltip: Option<SharedString>,
    children: Vec<AnyElement>,
    selected: bool,
    toggled: Option<bool>,
    disabled: bool,
    loading: bool,
    on_chrome: bool,
    hover_bg: Option<Hsla>,
    hover_fg: Option<Hsla>,
    active_bg: Option<Hsla>,
    on_click: Option<ClickHandler>,
    leads: Option<PressLink>,
    follows: Option<PressLink>,
}

/// A press one key shares with the keys it takes down with it, as Deafen takes Mute: the key that
/// [`Button::presses`] the link holds its press in it, and a key [`Button::pressed_with`] the link
/// goes down while that press is held. Which keys follow, and when, is the caller's to decide.
#[derive(Clone)]
pub struct PressLink(Entity<bool>);

impl PressLink {
    /// The link keyed `id` in the element being drawn, which keeps it while it is drawn.
    pub fn new(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        Self(window.use_keyed_state(id, cx, |_, _| false))
    }
}

pub type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            base: div().id(id.clone()),
            id,
            focus_override: None,
            variant: Variant::default(),
            size: Size::default(),
            icon: None,
            label: None,
            accessibility_label: None,
            tooltip: None,
            children: Vec::new(),
            selected: false,
            toggled: None,
            disabled: false,
            loading: false,
            on_chrome: false,
            hover_bg: None,
            hover_fg: None,
            active_bg: None,
            on_click: None,
            leads: None,
            follows: None,
        }
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Drawn before the label, using the button size's default when the icon has no size.
    /// A button with an icon and nothing else is square.
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The words on the button, which are also its accessible name.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The name a screen reader announces in place of the label: an icon-only button needs one.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Shown after the pointer rests on the button, and announced as its description.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes the button a toggle that is on or off for a screen reader, such as Mute.
    pub fn toggled(mut self, on: bool) -> Self {
        self.toggled = Some(on);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// While its work runs: the button ignores presses and turns its icon into a spinner.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub(crate) fn on_chrome(mut self) -> Self {
        self.on_chrome = true;
        self
    }

    /// Overrides the hover fill of a Quiet button when it sits on a tinted or recessed surface.
    pub(crate) fn hover_bg(mut self, bg: Hsla) -> Self {
        self.hover_bg = Some(bg);
        self
    }

    pub(crate) fn hover_fg(mut self, fg: Hsla) -> Self {
        self.hover_fg = Some(fg);
        self
    }

    pub(crate) fn active_bg(mut self, bg: Hsla) -> Self {
        self.active_bg = Some(bg);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Holds this button's press in `link`, for the keys [`Self::pressed_with`] it.
    pub fn presses(mut self, link: &PressLink) -> Self {
        self.leads = Some(link.clone());
        self
    }

    /// Goes down with the button that [`Self::presses`] `link` while its press is held, as under
    /// a press of its own.
    pub fn pressed_with(mut self, link: &PressLink) -> Self {
        self.follows = Some(link.clone());
        self
    }
}

impl Selectable for Button {
    fn is_selected(&self) -> bool {
        self.selected
    }
    fn selected(self, selected: bool) -> Self {
        Button::selected(self, selected)
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }

    fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus_override = Some(focus_handle.clone());
        self.base = self.base.track_focus(focus_handle);
        self
    }
}

impl StatefulInteractiveElement for Button {}

#[derive(Clone, Copy)]
pub(super) struct Paint {
    pub(super) bg: Background,
    pub(super) fg: Hsla,
    pub(super) edge: Option<Hsla>,
}

impl Paint {
    fn new(bg: impl Into<Background>, fg: Hsla) -> Self {
        Self {
            bg: bg.into(),
            fg,
            edge: None,
        }
    }

    fn edge(mut self, color: Hsla) -> Self {
        self.edge = Some(color);
        self
    }

    fn refinement(self) -> StyleRefinement {
        let style = StyleRefinement::default().bg(self.bg).text_color(self.fg);
        match self.edge {
            Some(color) => style.border_color(color),
            None => style,
        }
    }

    /// This paint with what `style` sets laid over it.
    fn under(self, style: &StyleRefinement) -> Self {
        Self {
            bg: style
                .background
                .as_ref()
                .and_then(|fill| fill.color())
                .unwrap_or(self.bg),
            fg: style.text.color.unwrap_or(self.fg),
            edge: style.border_color.or(self.edge),
        }
    }

    /// `t` of the way to `to`.
    fn toward(self, to: Self, t: f32) -> Self {
        Self {
            bg: motion::mix_fill(self.bg, to.bg, t),
            fg: motion::mix(self.fg, to.fg, t),
            edge: match (self.edge, to.edge) {
                (Some(from), Some(to)) => Some(motion::mix(from, to, t)),
                (from, to) => to.or(from),
            },
        }
    }
}

pub(super) struct Look {
    rest: StyleRefinement,
    pub(super) paint: Paint,
    pub(super) hover: Paint,
    pub(super) active: Paint,
    pub(super) selected: Paint,
    pub(super) disabled: Paint,
}

pub(super) fn look(variant: Variant, size: Size, cx: &App) -> Look {
    let theme = cx.theme();
    let clear = theme.transparent;
    let off = theme.muted_foreground;
    let filled = |rest: Hsla, hover: Hsla, active: Hsla, fg, edge: Hsla| {
        let edge = edge.blend(white().opacity(0.58));
        let face = |fill: Hsla| {
            let fill = fill.alpha(1.);
            let ink = contrast::colour(contrast::raised(
                contrast::bytes(fg),
                &[contrast::bytes(fill)],
                contrast::TEXT,
            ));
            Paint::new(fill, ink).edge(edge)
        };
        let disabled_fill = motion::mix(theme.background, rest, 0.25).alpha(1.);
        let disabled_ink = contrast::colour(contrast::raised(
            contrast::bytes(off),
            &[contrast::bytes(disabled_fill)],
            contrast::TEXT,
        ));
        (
            face(rest),
            face(hover),
            face(active),
            face(active),
            Paint::new(disabled_fill, disabled_ink).edge(edge.opacity(0.35)),
        )
    };
    let (rest, hover, active, selected, disabled) = match variant {
        Variant::Main => filled(
            theme.button_primary,
            theme.button_primary_hover,
            theme.button_primary_active,
            theme.button_primary_foreground,
            theme.primary,
        ),
        Variant::Other => {
            let face = |fill, edge_alpha, ink| {
                Paint::new(fill, contrast::key_ink(ink, fill, theme))
                    .edge(white().opacity(edge_alpha))
            };
            let ink = theme.button_foreground;
            (
                face(white().opacity(0.16), 0.38, ink),
                face(white().opacity(0.19), 0.38, ink),
                face(white().opacity(0.13), 0.38, ink),
                face(theme.button_active.alpha(1.), 0.17, ink),
                face(white().opacity(0.07), 0.10, off),
            )
        }
        Variant::Destructive => filled(
            theme.button_danger,
            theme.button_danger_hover,
            theme.button_danger_active,
            theme.button_danger_foreground,
            theme.button_danger,
        ),
        Variant::Quiet => {
            let ink = theme.secondary_foreground;
            (
                Paint::new(clear, ink),
                Paint::new(ink.opacity(0.06), ink),
                Paint::new(ink.opacity(0.10), ink),
                Paint::new(theme.secondary_active, ink),
                Paint::new(clear, off),
            )
        }
    };
    let mut geometry = StyleRefinement::default()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_default()
        .h(size.height())
        .px(size.pad_x())
        .rounded(u(crate::scale::CONTROL_RADIUS))
        .line_height(relative(1.25));
    if let Some(weight) = size.weight() {
        geometry = geometry.font_weight(weight);
    }
    geometry.refine(&rest.refinement());
    Look {
        rest: geometry,
        paint: rest,
        hover,
        active,
        selected,
        disabled,
    }
}

fn press(pressed: &Entity<bool>, on: bool, cx: &mut App) {
    pressed.update(cx, |pressed, cx| {
        if *pressed != on {
            *pressed = on;
            cx.notify();
        }
    });
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Look {
            rest,
            paint,
            mut hover,
            mut active,
            selected,
            disabled,
        } = look(self.variant, self.size, cx);
        let is_selected = self.selected;
        let interactive = !(self.disabled || self.loading);
        let square = self.icon.is_some() && self.label.is_none() && self.children.is_empty();
        let mut base = self.base;
        let instance = base.style().clone();
        if self.variant == Variant::Quiet
            && let Some(ink) = instance.text.color
        {
            hover.fg = ink;
            active.fg = ink;
        }
        if let Some(bg) = self.hover_bg {
            hover.bg = bg.into();
        }
        if let Some(fg) = self.hover_fg {
            hover.fg = fg;
            active.fg = fg;
        }
        if let Some(bg) = self.active_bg {
            active.bg = bg.into();
        }
        let focus = match self.focus_override {
            Some(existing) => existing,
            None => focus_visible::keyed_focus_handle(self.id.clone(), !self.disabled, window, cx),
        };
        let focused = focus_visible::is_handle_focus_visible(&focus, window, cx) && !self.disabled;
        let (loading, on_click) = (self.loading, self.on_click);
        // A menu's trigger has no command of its own: its popover opens on Enter and Space.
        let pressable = on_click.is_some();

        // A press shows at once and blends back on Quick; GPUI styles the hover. A selected or
        // inert button shows neither.
        let state = match self.leads {
            Some(PressLink(link)) => link,
            None => window.use_keyed_state((self.id.clone(), "pressed"), cx, |_, _| false),
        };
        let held = *state.read(cx) || self.follows.is_some_and(|PressLink(link)| *link.read(cx));
        let live = interactive && !is_selected;
        let pressed = live && held;
        let pressed = motion::snap_in((self.id.clone(), "press"), pressed, window, cx);

        base.style().refine(&rest);
        if square {
            base.style()
                .refine(&StyleRefinement::default().w(self.size.height()).px_0());
        }
        base.style().refine(&instance);

        let apply_instance = |paint: Paint| {
            let mut paint = paint.under(&instance);
            if self.variant == Variant::Other
                && instance.text.color.is_some()
                && let Some(wash) = paint.bg.as_solid()
            {
                paint.fg = contrast::key_ink(paint.fg, wash, cx.theme());
            }
            paint
        };
        let at_rest = apply_instance(paint);
        let hovered = live.then(|| hover.toward(active, pressed));
        let shown = if self.disabled {
            apply_instance(disabled)
        } else if self.selected {
            apply_instance(selected)
        } else if loading {
            at_rest
        } else {
            at_rest.toward(active, pressed)
        };
        // A key's face, not the button's box, goes down under a press: the box is the layout and
        // the place a click lands, and stays put.
        let key = (self.variant != Variant::Quiet).then(|| {
            let wall = key::lip(paint.bg, self.on_chrome, cx);
            let flush = is_selected || !interactive;
            let sink = if flush { 0. } else { pressed };
            Key::new(base.style(), self.size, wall, sink, flush, window)
        });
        let clear = cx.theme().transparent;
        let on_hover = match (hovered, key) {
            (Some(hovered), Some(_)) => StyleRefinement::default().text_color(hovered.fg),
            (Some(hovered), None) => hovered.refinement(),
            (None, _) => StyleRefinement::default(),
        };
        match key {
            // The face draws the fill and the edge in every state.
            Some(_) => {
                let quiet = StyleRefinement::default()
                    .bg(clear)
                    .border_color(clear)
                    .text_color(shown.fg);
                base.style().refine(&quiet);
            }
            None => {
                base.style().refine(&shown.refinement());
            }
        }
        let icon_size = self.size.icon();
        let icon = self.icon.map(|icon| {
            if loading {
                Spinner::new().size(icon_size).into_any_element()
            } else if !icon.has_size() {
                icon.size(icon_size).into_any_element()
            } else {
                icon.into_any_element()
            }
        });
        let content = h_flex()
            .id("label")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .justify_center()
            .text_sm()
            .when(matches!(self.size, Size::Page | Size::Step), |content| {
                content
                    .text_size(u(super::BODY_TEXT_SIZE))
                    .line_height(u(super::BODY_LINE_HEIGHT))
            })
            .gap(self.size.gap())
            .children(icon)
            .when_some(self.label.clone(), |this, label| {
                this.child(
                    div()
                        .min_w_0()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                )
            })
            .children(self.children)
            .when_some(
                key.map(Key::sunk).filter(|sunk| *sunk != Pixels::ZERO),
                |content, sunk| content.relative().top(sunk),
            );
        let ring_color = cx.theme().ring;
        let ring = focused.then(|| focus::ring(base.style(), window, cx));
        let face = key.map(|key| {
            let rim = if focused {
                ring_color
            } else {
                shown.edge.unwrap_or(clear)
            };
            let hover = hovered.map(|hovered| hovered.bg);
            key.face(base.style(), shown.bg, hover, rim, window, cx)
        });
        let name = self.accessibility_label.or(self.label);
        let tooltip = self.tooltip;

        let button = base
            // GPUI refreshes the hover state only while a hover style is registered, so a selected
            // or inert button keeps an empty one rather than none.
            .hover(move |mut style| {
                style.refine(&on_hover);
                style
            })
            .when(key.is_some(), |this| this.group(key::GROUP))
            .role(Role::Button)
            .when_some(self.toggled, |this, on| {
                this.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .track_focus(&focus)
            .tab_stop(!self.disabled)
            .when(pressable && !self.disabled, |this| {
                this.key_context(PRESSABLE)
            })
            .when(focused && key.is_none(), |this| {
                this.border_color(ring_color)
            })
            .when_some(name, |this, name| this.aria_label(name))
            .when_some(tooltip.clone(), |this, text| this.aria_description(text))
            .children(face)
            .child(content)
            .when(!self.disabled, |this| {
                let state = state.clone();
                this.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    if loading {
                        cx.stop_propagation();
                        return;
                    }
                    // Focus and any text selection stay where they are: a press of Bold keeps
                    // the composer's caret and selection.
                    window.prevent_default();
                    GlobalState::suppress_text_selection(cx);
                    press(&state, true, cx);
                })
            })
            // A release anywhere ends the press: these two hear it inside and outside the button.
            .capture_any_mouse_up({
                let state = state.clone();
                move |_, _, cx| press(&state, false, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| press(&state, false, cx))
            .when(!self.disabled, |this| match (loading, on_click) {
                (true, _) => this.on_click(|_, _, cx| cx.stop_propagation()),
                (false, Some(on_click)) => this
                    .on_click(move |event, window, cx| {
                        if event.is_keyboard() {
                            cx.stop_propagation();
                        }
                        on_click(event, window, cx);
                    })
                    .on_key_down(|ev: &KeyDownEvent, _, cx| {
                        let mods = ev.keystroke.modifiers;
                        if !mods.control
                            && !mods.alt
                            && !mods.platform
                            && matches!(ev.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                        }
                    }),
                (false, None) => this,
            });
        let button = match tooltip {
            Some(text) => with_tooltip(button, text),
            None => button,
        };
        button
            .children(ring)
            .test_support()
            .test_focus(&focus)
            .test_disabled(self.disabled)
    }
}
