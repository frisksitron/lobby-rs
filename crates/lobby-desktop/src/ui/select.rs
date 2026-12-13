//! Typed dropdown select built directly on `gpui` with `beyond_window()` popover positioning.
//!
//! Replaces `SearchableListDelegate` boilerplate with a small [`SelectItem`] trait, typed
//! [`SelectState<T>`] entity, and styled [`Select<T>`] element exposing `ComboBox` / `ListBox` /
//! `ListItem` AccessKit semantics.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, RenderOnce, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, div,
    prelude::FluentBuilder as _, svg,
};

use crate::{
    scale::{CONTROL_RADIUS, u},
    ui::{
        focus_visible::is_handle_focus_visible,
        icons::IconName,
        popover::{Align, Placement, Positioner, popover_surface},
        scrollbar::Scrollbar,
        size::{BODY_LINE_HEIGHT, BODY_TEXT_SIZE, ICON_SM, PAGE_CONTROL_H},
        style::{ElementExt as _, h_flex, under, v_flex},
        surface::{nested_radius, overlay_radius},
        test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
        theme::{ActiveTheme as _, Raised},
    },
};

const MENU_PAD: f32 = 4.;
const MENU_RADIUS: f32 = overlay_radius(MENU_PAD);
const OPTION_RADIUS: f32 = nested_radius(MENU_RADIUS, MENU_PAD);
const MENU_GAP: f32 = 4.;
const DEFAULT_MAX_MENU_H: f32 = 240.;
const DEFAULT_MIN_MENU_W: f32 = 120.;
const TRIGGER_PAD_X: f32 = 12.;
const OPTION_PAD_X: f32 = 8.;
const OPTION_PAD_Y: f32 = 6.;
const OPTION_MIN_H: f32 = 30.;

/// An item selectable inside a [`Select<T>`].
pub trait SelectItem: Clone + PartialEq + 'static {
    /// Plain text label shown in the trigger button, AccessKit label, and default option row.
    fn label(&self) -> SharedString;

    /// Optional custom element for the dropdown row. When `None`, [`Self::label`] is rendered.
    fn display(&self) -> Option<AnyElement> {
        None
    }

    /// Context-aware option renderer, defaulting to [`Self::display`].
    fn render_item(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        self.display()
    }
}

impl SelectItem for SharedString {
    fn label(&self) -> SharedString {
        self.clone()
    }
}

impl SelectItem for String {
    fn label(&self) -> SharedString {
        SharedString::from(self.clone())
    }
}

/// Convenience wrapper pairing an arbitrary typed value with a display label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption<T> {
    pub value: T,
    pub label: SharedString,
}

impl<T> SelectOption<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
        }
    }
}

impl<T: Clone + PartialEq + 'static> SelectItem for SelectOption<T> {
    fn label(&self) -> SharedString {
        self.label.clone()
    }
}

/// Events emitted by [`SelectState<T>`] when the user confirms a choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectEvent<T> {
    Confirm(Option<T>),
}

/// Entity holding a [`Select<T>`]'s items, selection, open state, and focus handles.
pub struct SelectState<T: SelectItem> {
    items: Vec<T>,
    selected_index: Option<usize>,
    highlighted_index: Option<usize>,
    open: bool,
    focus_handle: FocusHandle,
    list_focus: FocusHandle,
    scroll: ScrollHandle,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl<T: SelectItem> EventEmitter<SelectEvent<T>> for SelectState<T> {}

impl<T: SelectItem> Focusable for SelectState<T> {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl<T: SelectItem> SelectState<T> {
    pub fn new(
        items: Vec<T>,
        selected: Option<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_index = selected.filter(|&ix| ix < items.len());
        Self {
            items,
            selected_index,
            highlighted_index: selected_index,
            open: false,
            focus_handle: cx.focus_handle().tab_stop(true),
            list_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            trigger_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    pub fn set_items(&mut self, items: Vec<T>, _window: &mut Window, cx: &mut Context<Self>) {
        self.items = items;
        if self.selected_index.is_some_and(|ix| ix >= self.items.len()) {
            self.selected_index = None;
        }
        if self
            .highlighted_index
            .is_some_and(|ix| ix >= self.items.len())
        {
            self.highlighted_index = self.selected_index;
        }
        cx.notify();
    }

    /// Selects the first item equal to `value`, or clears selection if absent. Does not emit
    /// [`SelectEvent::Confirm`].
    pub fn set_selected_value(&mut self, value: &T, _window: &mut Window, cx: &mut Context<Self>) {
        let next = self.items.iter().position(|item| item == value);
        if self.selected_index != next {
            self.selected_index = next;
            if !self.open {
                self.highlighted_index = next;
            }
            cx.notify();
        }
    }

    /// Selects `index` programmatically (clamped out-of-range to `None`). Does not emit
    /// [`SelectEvent::Confirm`].
    pub fn set_selected_index(
        &mut self,
        index: Option<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = index.filter(|&ix| ix < self.items.len());
        if self.selected_index != next {
            self.selected_index = next;
            if !self.open {
                self.highlighted_index = next;
            }
            cx.notify();
        }
    }

    pub fn selected_value(&self) -> Option<&T> {
        self.selected_index.and_then(|ix| self.items.get(ix))
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn highlighted_index(&self) -> Option<usize> {
        self.highlighted_index
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open || self.items.is_empty() {
            return;
        }
        self.open = true;
        self.highlighted_index = self
            .selected_index
            .filter(|&ix| ix < self.items.len())
            .or(Some(0));
        if let Some(ix) = self.highlighted_index {
            self.scroll.scroll_to_item(ix);
        }
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with_focus(true, window, cx);
    }

    fn dismiss_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_with_focus(false, window, cx);
    }

    fn close_with_focus(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        self.open = false;
        if restore_focus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    /// Confirms the option at `index`, closes the popup, restores focus to the trigger, and emits
    /// [`SelectEvent::Confirm`].
    pub fn select_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = self.items.get(index).cloned() else {
            return;
        };
        self.selected_index = Some(index);
        self.highlighted_index = Some(index);
        self.open = false;
        window.focus(&self.focus_handle, cx);
        cx.emit(SelectEvent::Confirm(Some(value)));
        cx.notify();
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.items.len();
        if len == 0 {
            self.highlighted_index = None;
            return;
        }
        let next = match self.highlighted_index {
            Some(current) => (current as isize + delta).clamp(0, (len - 1) as isize) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
        };
        if self.highlighted_index != Some(next) {
            self.highlighted_index = Some(next);
            self.scroll.scroll_to_item(next);
            cx.notify();
        }
    }

    fn highlight_edge(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.highlighted_index != Some(index) {
            self.highlighted_index = Some(index);
            self.scroll.scroll_to_item(index);
            cx.notify();
        }
    }
}

/// Styled dropdown trigger paired with a floating [`SelectState<T>`] option list.
#[derive(IntoElement)]
pub struct Select<T: SelectItem> {
    id: Option<ElementId>,
    state: Entity<SelectState<T>>,
    placeholder: SharedString,
    accessibility_label: Option<SharedString>,
    disabled: bool,
    beyond_window: bool,
    max_menu_height: Option<Pixels>,
    menu_width: Option<gpui::AbsoluteLength>,
    style: StyleRefinement,
}

impl<T: SelectItem> Select<T> {
    pub fn new(state: &Entity<SelectState<T>>) -> Self {
        Self {
            id: None,
            state: state.clone(),
            placeholder: SharedString::new_static("Select…"),
            accessibility_label: None,
            disabled: false,
            beyond_window: true,
            max_menu_height: None,
            menu_width: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }

    pub fn max_menu_height(mut self, height: Pixels) -> Self {
        self.max_menu_height = Some(height);
        self
    }

    pub fn menu_width(mut self, width: impl Into<gpui::AbsoluteLength>) -> Self {
        self.menu_width = Some(width.into());
        self
    }
}

impl<T: SelectItem> Styled for Select<T> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<T: SelectItem> RenderOnce for Select<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let bg = if self.disabled {
            theme.disabled_surface
        } else {
            theme.input_background()
        };
        let fg = if self.disabled {
            theme.disabled_foreground
        } else {
            theme.foreground
        };
        let muted = theme.muted_foreground;
        let border = theme.input;
        let ring = theme.ring;
        let hover_bg = theme.hover_wash;
        let active_bg = theme.accent;
        let popover_fg = theme.popover_foreground;

        let (
            is_open,
            selected_index,
            highlighted_index,
            selected_label,
            focus_handle,
            list_focus,
            scroll,
            trigger_bounds,
            items_snapshot,
        ) = {
            let s = self.state.read(cx);
            (
                s.open,
                s.selected_index,
                s.highlighted_index,
                s.selected_value().map(SelectItem::label),
                s.focus_handle.clone(),
                s.list_focus.clone(),
                s.scroll.clone(),
                s.trigger_bounds.clone(),
                s.items.clone(),
            )
        };

        let trigger_id = self
            .id
            .clone()
            .unwrap_or_else(|| ElementId::from(("ui-select", self.state.entity_id())));
        let label_text = selected_label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let has_value = selected_label.is_some();
        let aria_label = self
            .accessibility_label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());
        let focus_visible = !self.disabled && is_handle_focus_visible(&focus_handle, window, cx);

        let own = StyleRefinement::default()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .min_w_0()
            .w_full()
            .h(u(PAGE_CONTROL_H))
            .px(u(TRIGGER_PAD_X))
            .rounded(u(CONTROL_RADIUS))
            .bg(bg)
            .border_1()
            .border_color(if focus_visible || is_open {
                ring
            } else {
                border
            })
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .text_color(if has_value { fg } else { muted });

        let bounds_sink = trigger_bounds.clone();
        let mut trigger = div()
            .id(trigger_id.clone())
            .track_focus(&focus_handle)
            .role(Role::ComboBox)
            .aria_label(aria_label.clone())
            .aria_expanded(is_open)
            .when_some(selected_label.clone(), |el, value| el.aria_value(value))
            .on_prepaint(move |bounds, _, _| {
                bounds_sink.set(bounds);
            })
            .child(div().flex_1().min_w_0().truncate().child(label_text))
            .child(
                svg()
                    .path(IconName::ChevronsUpDown.path())
                    .size(u(ICON_SM))
                    .flex_shrink_0()
                    .text_color(if self.disabled { fg } else { muted }),
            );

        *trigger.style() = self.style;
        trigger = under(trigger, own).when(!self.disabled, |el| {
            el.cursor_pointer().hover(move |s| s.bg(hover_bg))
        });

        if !self.disabled {
            let state_click = self.state.clone();
            let state_key = self.state.clone();
            trigger = trigger
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    state_click.update(cx, |s, cx| s.toggle(window, cx));
                    cx.stop_propagation();
                })
                .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    match ev.keystroke.key.as_str() {
                        "enter" | "space" | "down" | "up" => {
                            state_key.update(cx, |s, cx| s.open(window, cx));
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                });
        }

        let popup = if is_open && !self.disabled {
            let max_h = self
                .max_menu_height
                .unwrap_or_else(|| u(DEFAULT_MAX_MENU_H).to_pixels(window.rem_size()));
            let min_w = u(DEFAULT_MIN_MENU_W).to_pixels(window.rem_size());
            let menu_w = self
                .menu_width
                .map(|w| w.to_pixels(window.rem_size()))
                .unwrap_or_else(|| trigger_bounds.get().size.width.max(min_w));
            let gap = u(MENU_GAP).to_pixels(window.rem_size());

            let mut rows = Vec::with_capacity(items_snapshot.len());
            for (ix, item) in items_snapshot.iter().enumerate() {
                let is_selected = selected_index == Some(ix);
                let is_highlighted = highlighted_index == Some(ix);
                let item_label = item.label();
                let custom = item.render_item(window, cx);
                let state_pick = self.state.clone();
                let state_hover = self.state.clone();

                let content = custom.unwrap_or_else(|| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(item_label.clone())
                        .into_any_element()
                });

                let row = h_flex()
                    .id((trigger_id.clone(), format!("opt-{ix}")))
                    .w_full()
                    .min_h(u(OPTION_MIN_H))
                    .px(u(OPTION_PAD_X))
                    .py(u(OPTION_PAD_Y))
                    .gap_2()
                    .rounded(u(OPTION_RADIUS))
                    .text_size(u(BODY_TEXT_SIZE))
                    .line_height(u(BODY_LINE_HEIGHT))
                    .text_color(popover_fg)
                    .cursor_pointer()
                    .role(Role::ListItem)
                    .aria_label(item_label)
                    .aria_selected(is_selected)
                    .when(is_highlighted, |el| {
                        el.bg(active_bg).aria_active_descendant()
                    })
                    .on_hover(move |entered: &bool, _, cx| {
                        if *entered {
                            state_hover.update(cx, |s, cx| {
                                if s.highlighted_index != Some(ix) {
                                    s.highlighted_index = Some(ix);
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .on_click(move |_, window, cx| {
                        state_pick.update(cx, |s, cx| s.select_index(ix, window, cx));
                        cx.stop_propagation();
                    })
                    .child(div().flex_1().min_w_0().child(content))
                    .child(if is_selected {
                        svg()
                            .path(IconName::Check.path())
                            .size(u(ICON_SM))
                            .flex_shrink_0()
                            .text_color(popover_fg)
                            .into_any_element()
                    } else {
                        div().size(u(ICON_SM)).flex_shrink_0().into_any_element()
                    })
                    .test_support();

                rows.push(row);
            }

            let state_key = self.state.clone();
            let state_out = self.state.clone();
            let trigger_box = trigger_bounds.clone();

            let list_body = div()
                .relative()
                .w_full()
                .child(
                    v_flex()
                        .id((trigger_id.clone(), "scroll"))
                        .w_full()
                        .max_h(max_h)
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .children(rows),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&scroll)),
                );

            let panel = popover_surface(
                v_flex()
                    .id((trigger_id.clone(), "listbox"))
                    .w(menu_w)
                    .p(u(MENU_PAD))
                    .track_focus(&list_focus)
                    .occlude()
                    .role(Role::ListBox)
                    .aria_label(aria_label)
                    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                        match ev.keystroke.key.as_str() {
                            "down" => {
                                state_key.update(cx, |s, cx| s.move_highlight(1, cx));
                                cx.stop_propagation();
                            }
                            "up" => {
                                state_key.update(cx, |s, cx| s.move_highlight(-1, cx));
                                cx.stop_propagation();
                            }
                            "home" => {
                                state_key.update(cx, |s, cx| {
                                    if !s.items.is_empty() {
                                        s.highlight_edge(0, cx);
                                    }
                                });
                                cx.stop_propagation();
                            }
                            "end" => {
                                state_key.update(cx, |s, cx| {
                                    if !s.items.is_empty() {
                                        s.highlight_edge(s.items.len() - 1, cx);
                                    }
                                });
                                cx.stop_propagation();
                            }
                            "enter" | "space" => {
                                state_key.update(cx, |s, cx| {
                                    if let Some(ix) = s.highlighted_index {
                                        s.select_index(ix, window, cx);
                                    }
                                });
                                cx.stop_propagation();
                            }
                            "escape" => {
                                state_key.update(cx, |s, cx| s.close(window, cx));
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    })
                    .on_mouse_down_out(move |ev: &MouseDownEvent, window, cx| {
                        if trigger_box.get().contains(&ev.position) {
                            return;
                        }
                        state_out.update(cx, |s, cx| s.dismiss_outside(window, cx));
                    })
                    .child(list_body),
                MENU_RADIUS,
                cx,
            )
            .test_support()
            .test_focus(&list_focus);

            Some(
                Positioner::side(trigger_bounds.get())
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(gap)
                    .occlude()
                    .child(Raised::new(panel))
                    .into_deferred(self.beyond_window),
            )
        } else {
            None
        };

        div()
            .w_full()
            .child(
                trigger
                    .test_support()
                    .test_disabled(self.disabled)
                    .test_focus(&focus_handle),
            )
            .children(popup)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, Context, Render, TestAppContext, Window, div, px};

    use super::*;
    use crate::ui::{
        test_probe::{Probe, TestWindowExt as _},
        theme::Theme,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Quality {
        Low,
        Medium,
        High,
    }

    impl SelectItem for Quality {
        fn label(&self) -> SharedString {
            match self {
                Self::Low => "720p 30fps",
                Self::Medium => "1080p 30fps",
                Self::High => "1080p 60fps",
            }
            .into()
        }
    }

    struct SelectFixture {
        state: Entity<SelectState<Quality>>,
    }

    impl Render for SelectFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(16.)).child(
                Select::new(&self.state)
                    .id("quality-select")
                    .w(px(200.))
                    .accessibility_label("Quality"),
            )
        }
    }

    #[gpui::test]
    fn select_opens_picks_by_click_and_keyboard_emits_confirm_and_exposes_a11y(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let confirmed = Rc::new(RefCell::new(Vec::new()));

        let (view, mut visual, probe) = Probe::render(cx, {
            let confirmed = confirmed.clone();
            move |window, cx| {
                let state = cx.new(|cx| {
                    SelectState::new(
                        vec![Quality::Low, Quality::Medium, Quality::High],
                        Some(0),
                        window,
                        cx,
                    )
                });
                let log = confirmed.clone();
                cx.subscribe(&state, move |_, _, ev: &SelectEvent<Quality>, _| {
                    let SelectEvent::Confirm(value) = ev;
                    log.borrow_mut().push(*value);
                })
                .detach();
                SelectFixture { state }
            }
        });

        let state = view.read_with(&visual, |v, _| v.state.clone());
        let combo = probe.assert_role_label("ComboBox", "Quality");
        assert_eq!(combo.expanded, Some(false));
        assert_eq!(combo.value.as_deref(), Some("720p 30fps"));

        // Click trigger to open popup and verify ListBox + ListItem roles.
        visual.update(|window, cx| window.click("quality-select", cx));
        let probe = Probe::capture(&mut visual);
        assert!(state.read_with(&visual, |s, _| s.is_open()));
        assert_eq!(
            probe.assert_role_label("ComboBox", "Quality").expanded,
            Some(true)
        );
        probe.assert_role_label("ListBox", "Quality");
        let low = probe.assert_role_label("ListItem", "720p 30fps");
        assert_eq!(low.selected, Some(true));
        probe.assert_role_label("ListItem", "1080p 60fps");

        // Navigate with Down -> Down -> Enter to select High (index 2).
        visual.update(|window, cx| {
            window.press("down", cx);
            window.press("down", cx);
            window.press("enter", cx);
        });
        assert!(!state.read_with(&visual, |s, _| s.is_open()));
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().copied()),
            Some(Quality::High)
        );
        assert_eq!(*confirmed.borrow(), vec![Some(Quality::High)]);

        // Re-open with keyboard Down from focused trigger, then click Medium (index 1).
        visual.update(|window, cx| window.press("down", cx));
        assert!(state.read_with(&visual, |s, _| s.is_open()));

        let probe = Probe::capture(&mut visual);
        let medium_snap = probe
            .snapshots()
            .iter()
            .find(|s| s.label() == Some("1080p 30fps"))
            .expect("medium option snapshot");
        let center = medium_snap.bounds().center();
        visual.update(|window, cx| {
            let modifiers = window.modifiers();
            for ev in [
                gpui::PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: center,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position: center,
                    modifiers,
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(ev, cx);
                window.render_frame(cx);
            }
        });
        assert!(!state.read_with(&visual, |s, _| s.is_open()));
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().copied()),
            Some(Quality::Medium)
        );
        assert_eq!(
            *confirmed.borrow(),
            vec![Some(Quality::High), Some(Quality::Medium)]
        );

        // Escape closes without emitting Confirm.
        visual.update(|window, cx| {
            window.click("quality-select", cx);
            window.press("escape", cx);
        });
        assert!(!state.read_with(&visual, |s, _| s.is_open()));
        assert_eq!(confirmed.borrow().len(), 2);

        // Programmatic set_selected_value updates selection without emitting Confirm.
        visual.update(|window, cx| {
            state.update(cx, |s, cx| {
                s.set_selected_value(&Quality::Low, window, cx);
            });
        });
        assert_eq!(
            state.read_with(&visual, |s, _| s.selected_value().copied()),
            Some(Quality::Low)
        );
        assert_eq!(confirmed.borrow().len(), 2);
    }
}
