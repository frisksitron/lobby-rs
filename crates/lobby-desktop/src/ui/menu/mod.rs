//! Self-owned popup menus and right-click context menus on `gpui`.
//!
//! All floating menu surfaces position via [`Positioner`] with `Deferred::beyond_window()` so
//! menus escape Lobby's `480x400` window cleanly.

mod overlay;
pub use overlay::{ContextMenu, ContextMenuExt};

use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DismissEvent, ElementId,
    Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window, accesskit::Toggled, div,
    prelude::FluentBuilder as _, px, svg,
};

use crate::{
    scale::u,
    ui::{
        icons::IconName,
        popover::{Align, POPUP_PRIORITY, Placement, Positioner},
        scrollbar::Scrollbar,
        size::{BODY_LINE_HEIGHT, BODY_TEXT_SIZE, ICON_SM},
        style::{ElementExt as _, h_flex, v_flex},
        surface::{nested_radius, overlay_radius, popover_surface},
        test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
        theme::ActiveTheme as _,
    },
};

pub const MENU_PAD: f32 = 4.;
const MENU_RADIUS: f32 = overlay_radius(MENU_PAD);
pub const ITEM_RADIUS: f32 = nested_radius(MENU_RADIUS, MENU_PAD);
pub const ITEM_PAD_X: f32 = 8.;
pub const ITEM_PAD_Y: f32 = 5.;
const ITEM_MIN_H: f32 = 28.;
const DEFAULT_MIN_W: f32 = 140.;
const SUBMENU_GAP: f32 = 4.;

type ClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type ElementBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

enum ItemKind {
    Standard {
        label: SharedString,
        icon: Option<IconName>,
        secondary: Option<SharedString>,
        checked: bool,
        destructive: bool,
    },
    Element {
        render: ElementBuilder,
    },
    Submenu {
        label: SharedString,
        icon: Option<IconName>,
        build: MenuBuilder,
    },
    Separator,
}

/// One row inside a [`PopupMenu`] or [`NativeMenu`].
pub struct PopupMenuItem {
    id: Option<ElementId>,
    kind: ItemKind,
    disabled: bool,
    keep_open: bool,
    flush: bool,
    accessibility_label: Option<SharedString>,
    action: Option<Box<dyn Action>>,
    on_click: Option<ClickCallback>,
}

impl PopupMenuItem {
    /// Creates a standard text menu item.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            kind: ItemKind::Standard {
                label: label.into(),
                icon: None,
                secondary: None,
                checked: false,
                destructive: false,
            },
            disabled: false,
            keep_open: false,
            flush: false,
            accessibility_label: None,
            action: None,
            on_click: None,
        }
    }

    /// Creates a non-interactive horizontal separator between menu sections.
    pub fn separator() -> Self {
        Self {
            id: None,
            kind: ItemKind::Separator,
            disabled: true,
            keep_open: true,
            flush: false,
            accessibility_label: None,
            action: None,
            on_click: None,
        }
    }

    /// Creates a custom-rendered menu item whose inner element owns its visual layout.
    pub fn element<E: IntoElement>(render: impl Fn(&mut Window, &mut App) -> E + 'static) -> Self {
        Self {
            id: None,
            kind: ItemKind::Element {
                render: Rc::new(move |window, cx| render(window, cx).into_any_element()),
            },
            disabled: false,
            keep_open: false,
            flush: false,
            accessibility_label: None,
            action: None,
            on_click: None,
        }
    }

    /// Creates a menu item that opens a nested [`PopupMenu`] beside its row.
    pub fn submenu(
        label: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        Self {
            id: None,
            kind: ItemKind::Submenu {
                label: label.into(),
                icon: None,
                build: Rc::new(build),
            },
            disabled: false,
            keep_open: true,
            flush: false,
            accessibility_label: None,
            action: None,
            on_click: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        match &mut self.kind {
            ItemKind::Standard { icon: slot, .. } | ItemKind::Submenu { icon: slot, .. } => {
                *slot = Some(icon);
            }
            ItemKind::Element { .. } | ItemKind::Separator => {}
        }
        self
    }

    /// Displays a right-aligned keyboard shortcut or secondary hint on this item.
    pub fn shortcut(self, shortcut: impl Into<SharedString>) -> Self {
        self.secondary(shortcut)
    }

    /// Displays right-aligned secondary text (for example a shortcut or status hint).
    pub fn secondary(mut self, text: impl Into<SharedString>) -> Self {
        if let ItemKind::Standard { secondary, .. } = &mut self.kind {
            *secondary = Some(text.into());
        }
        self
    }

    /// Marks this item with a leading check icon.
    pub fn checked(mut self, checked: bool) -> Self {
        if let ItemKind::Standard { checked: slot, .. } = &mut self.kind {
            *slot = checked;
        }
        self
    }

    /// Alias for [`Self::checked`].
    pub fn selected(self, selected: bool) -> Self {
        self.checked(selected)
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Styles this item in the theme's destructive ink (`theme.danger`).
    pub fn destructive(mut self, destructive: bool) -> Self {
        if let ItemKind::Standard {
            destructive: slot, ..
        } = &mut self.kind
        {
            *slot = destructive;
        }
        self
    }

    /// Keeps the menu open after activating this item (default is to dismiss).
    pub fn keep_open(mut self, keep_open: bool) -> Self {
        self.keep_open = keep_open;
        self
    }

    /// Omits the default item padding and minimum height so a custom element fills the row's
    /// hover highlight bounds edge to edge.
    pub fn flush(mut self, flush: bool) -> Self {
        self.flush = flush;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Dispatches `action` on the menu's `action_context` (or window) when activated.
    pub fn action(mut self, action: Box<dyn Action>) -> Self {
        self.action = Some(action);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    fn is_interactive(&self) -> bool {
        !self.disabled && !matches!(self.kind, ItemKind::Separator)
    }

    fn is_submenu(&self) -> bool {
        matches!(self.kind, ItemKind::Submenu { .. })
    }

    fn resolved_label(&self) -> Option<SharedString> {
        if let Some(label) = &self.accessibility_label {
            return Some(label.clone());
        }
        match &self.kind {
            ItemKind::Standard { label, .. } | ItemKind::Submenu { label, .. } => {
                Some(label.clone())
            }
            ItemKind::Element { .. } | ItemKind::Separator => None,
        }
    }
}

struct CloseSubmenuEvent;

struct OpenSubmenu {
    index: usize,
    menu: Entity<PopupMenu>,
    _subscriptions: [Subscription; 2],
}

/// Keyboard-navigable menu entity emitting [`DismissEvent`] when closed or an item activates.
pub struct PopupMenu {
    focus_handle: FocusHandle,
    action_context: Option<FocusHandle>,
    accessibility_label: SharedString,
    items: Vec<PopupMenuItem>,
    row_bounds: Vec<Rc<Cell<Bounds<Pixels>>>>,
    active_index: Option<usize>,
    min_w: Option<Pixels>,
    max_w: Option<Pixels>,
    max_h: Option<Pixels>,
    beyond_window: bool,
    is_submenu: bool,
    open_submenu: Option<OpenSubmenu>,
    scroll: ScrollHandle,
}

impl EventEmitter<DismissEvent> for PopupMenu {}
impl EventEmitter<CloseSubmenuEvent> for PopupMenu {}

impl Focusable for PopupMenu {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PopupMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            action_context: None,
            accessibility_label: SharedString::new_static("Menu"),
            items: Vec::new(),
            row_bounds: Vec::new(),
            active_index: None,
            min_w: None,
            max_w: None,
            max_h: None,
            beyond_window: true,
            is_submenu: false,
            open_submenu: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// Builds a [`PopupMenu`] entity inside `cx` and seeds its initial keyboard selection.
    pub fn build(
        window: &mut Window,
        cx: &mut App,
        build: impl FnOnce(Self, &mut Window, &mut Context<Self>) -> Self,
    ) -> Entity<Self> {
        cx.new(|cx| build(Self::new(cx), window, cx))
    }

    pub fn min_w(mut self, width: Pixels) -> Self {
        self.min_w = Some(width);
        self
    }

    pub fn max_w(mut self, width: Pixels) -> Self {
        self.max_w = Some(width);
        self
    }

    pub fn max_h(mut self, height: Pixels) -> Self {
        self.max_h = Some(height);
        self
    }

    /// Focus handle restored before dispatching item actions (such as `Cut`/`Copy`/`Paste`).
    pub fn action_context(mut self, focus: FocusHandle) -> Self {
        self.action_context = Some(focus);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = label.into();
        self
    }

    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }

    pub fn item(mut self, item: PopupMenuItem) -> Self {
        self.items.push(item);
        self.row_bounds.push(Rc::new(Cell::new(Bounds::default())));
        self
    }

    pub fn separator(self) -> Self {
        self.item(PopupMenuItem::separator())
    }

    pub fn menu(self, label: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        self.item(PopupMenuItem::new(label).action(action))
    }

    pub fn menu_with_icon(
        self,
        label: impl Into<SharedString>,
        icon: IconName,
        action: Box<dyn Action>,
    ) -> Self {
        self.item(PopupMenuItem::new(label).icon(icon).action(action))
    }

    pub fn menu_with_check(
        self,
        label: impl Into<SharedString>,
        checked: bool,
        action: Box<dyn Action>,
    ) -> Self {
        self.item(PopupMenuItem::new(label).checked(checked).action(action))
    }

    pub fn menu_with_disabled(
        self,
        label: impl Into<SharedString>,
        action: Box<dyn Action>,
        disabled: bool,
    ) -> Self {
        self.item(PopupMenuItem::new(label).action(action).disabled(disabled))
    }

    pub fn submenu(
        self,
        label: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.item(PopupMenuItem::submenu(label, build))
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.active_index
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    fn first_interactive(&self) -> Option<usize> {
        self.items.iter().position(PopupMenuItem::is_interactive)
    }

    fn last_interactive(&self) -> Option<usize> {
        self.items.iter().rposition(PopupMenuItem::is_interactive)
    }

    fn next_interactive(&self) -> Option<usize> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        let start = self.active_index.map(|i| (i + 1) % len).unwrap_or(0);
        for offset in 0..len {
            let idx = (start + offset) % len;
            if self.items[idx].is_interactive() {
                return Some(idx);
            }
        }
        None
    }

    fn prev_interactive(&self) -> Option<usize> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        let start = self
            .active_index
            .map(|i| (i + len - 1) % len)
            .unwrap_or(len - 1);
        for offset in 0..len {
            let idx = (start + len - offset) % len;
            if self.items[idx].is_interactive() {
                return Some(idx);
            }
        }
        None
    }

    fn open_submenu_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open_submenu
            .as_ref()
            .is_some_and(|sub| sub.index == index)
        {
            return;
        }
        let Some(ItemKind::Submenu { build, .. }) = self.items.get(index).map(|i| &i.kind) else {
            return;
        };
        let build = build.clone();
        let action_context = self.action_context.clone();
        let beyond_window = self.beyond_window;

        let child = cx.new(|cx| {
            let mut sub = Self::new(cx).beyond_window(beyond_window);
            sub.is_submenu = true;
            if let Some(ctx) = action_context {
                sub = sub.action_context(ctx);
            }
            build(sub, window, cx)
        });
        let sub_focus = child.focus_handle(cx);
        window.focus(&sub_focus, cx);

        let dismiss_sub = cx.subscribe_in(&child, window, |this, _, _: &DismissEvent, _, cx| {
            this.open_submenu = None;
            cx.emit(DismissEvent);
            cx.notify();
        });
        let back_sub = cx.subscribe_in(
            &child,
            window,
            |this, _, _: &CloseSubmenuEvent, window, cx| {
                this.close_submenu(window, cx);
            },
        );
        self.open_submenu = Some(OpenSubmenu {
            index,
            menu: child,
            _subscriptions: [dismiss_sub, back_sub],
        });
        cx.notify();
    }

    fn close_submenu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_submenu.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn activate_item(
        &mut self,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.items.get(index) else {
            return;
        };
        if !item.is_interactive() {
            return;
        }
        if item.is_submenu() {
            self.active_index = Some(index);
            self.open_submenu_at(index, window, cx);
            return;
        }

        let on_click = item.on_click.clone();
        let action = item.action.as_ref().map(|a| a.boxed_clone());
        let keep_open = item.keep_open;
        let action_context = self.action_context.clone();

        if !keep_open {
            self.open_submenu = None;
            cx.emit(DismissEvent);
        }

        if let Some(cb) = on_click {
            cb(event, window, cx);
        }
        if let Some(action) = action {
            if let Some(focus) = action_context {
                focus.dispatch_action(action.as_ref(), window, cx);
            } else {
                window.dispatch_action(action, cx);
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => {
                self.active_index = self.next_interactive();
                cx.stop_propagation();
                cx.notify();
            }
            "up" => {
                self.active_index = self.prev_interactive();
                cx.stop_propagation();
                cx.notify();
            }
            "home" => {
                self.active_index = self.first_interactive();
                cx.stop_propagation();
                cx.notify();
            }
            "end" => {
                self.active_index = self.last_interactive();
                cx.stop_propagation();
                cx.notify();
            }
            "enter" | "space" => {
                if let Some(index) = self.active_index {
                    let click = ClickEvent::default();
                    self.activate_item(index, &click, window, cx);
                }
                cx.stop_propagation();
            }
            "right" => {
                if let Some(index) = self.active_index
                    && self.items.get(index).is_some_and(PopupMenuItem::is_submenu)
                {
                    self.open_submenu_at(index, window, cx);
                    cx.stop_propagation();
                }
            }
            "left" => {
                if self.open_submenu.is_some() {
                    self.close_submenu(window, cx);
                    cx.stop_propagation();
                } else if self.is_submenu {
                    cx.emit(CloseSubmenuEvent);
                    cx.stop_propagation();
                }
            }
            "escape" => {
                if self.open_submenu.is_some() {
                    self.close_submenu(window, cx);
                } else if self.is_submenu {
                    cx.emit(CloseSubmenuEvent);
                } else {
                    cx.emit(DismissEvent);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Render for PopupMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let fg = theme.popover_foreground;
        let muted = theme.muted_foreground;
        let disabled_fg = theme.disabled_foreground;
        let danger = theme.danger;
        let active_bg = theme.accent;
        let border = theme.border;
        let has_check_column = self.items.iter().any(|item| {
            matches!(
                item.kind,
                ItemKind::Standard { checked: true, .. } | ItemKind::Standard { icon: Some(_), .. }
            )
        });
        let min_w = self
            .min_w
            .unwrap_or_else(|| u(DEFAULT_MIN_W).to_pixels(window.rem_size()));

        let menu_id = cx.entity_id().as_u64();
        let mut rows = Vec::with_capacity(self.items.len());
        for (ix, item) in self.items.iter().enumerate() {
            if matches!(item.kind, ItemKind::Separator) {
                rows.push(
                    div()
                        .id(SharedString::from(format!("popup-menu-{menu_id}-sep-{ix}")))
                        .w_full()
                        .my(u(MENU_PAD))
                        .h(px(1.)) // px: 1px hairline menu divider
                        .bg(border)
                        .into_any_element(),
                );
                continue;
            }

            let is_active = self.active_index == Some(ix);
            let disabled = item.disabled;
            let row_id = item.id.clone().unwrap_or_else(|| {
                ElementId::from(SharedString::from(format!(
                    "popup-menu-{menu_id}-item-{ix}"
                )))
            });
            let aria_label = item.resolved_label();
            let bounds_slot = self.row_bounds[ix].clone();

            let (checked, shortcut, inner): (bool, Option<SharedString>, AnyElement) =
                match &item.kind {
                    ItemKind::Standard {
                        label,
                        icon,
                        secondary,
                        checked,
                        destructive,
                    } => {
                        let ink = if disabled {
                            disabled_fg
                        } else if *destructive {
                            danger
                        } else {
                            fg
                        };
                        let leading = if *checked {
                            Some(
                                svg()
                                    .path(IconName::Check.path())
                                    .size(u(ICON_SM))
                                    .flex_shrink_0()
                                    .text_color(ink)
                                    .into_any_element(),
                            )
                        } else if let Some(icon) = icon {
                            Some(
                                svg()
                                    .path(icon.path())
                                    .size(u(ICON_SM))
                                    .flex_shrink_0()
                                    .text_color(ink)
                                    .into_any_element(),
                            )
                        } else if has_check_column {
                            Some(div().size(u(ICON_SM)).flex_shrink_0().into_any_element())
                        } else {
                            None
                        };

                        let body = h_flex()
                            .w_full()
                            .gap_2()
                            .text_color(ink)
                            .children(leading)
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .when_some(secondary.clone(), |row, hint| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(if disabled { disabled_fg } else { muted })
                                        .child(hint),
                                )
                            })
                            .into_any_element();
                        (*checked, secondary.clone(), body)
                    }
                    ItemKind::Element { render } => (false, None, render(window, cx)),
                    ItemKind::Submenu { label, icon, .. } => {
                        let ink = if disabled { disabled_fg } else { fg };
                        let body = h_flex()
                            .w_full()
                            .gap_2()
                            .text_color(ink)
                            .when_some(*icon, |row, icon| {
                                row.child(
                                    svg()
                                        .path(icon.path())
                                        .size(u(ICON_SM))
                                        .flex_shrink_0()
                                        .text_color(ink),
                                )
                            })
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .child(
                                svg()
                                    .path(IconName::ChevronRight.path())
                                    .size(u(ICON_SM))
                                    .flex_shrink_0()
                                    .text_color(if disabled { disabled_fg } else { muted }),
                            )
                            .into_any_element();
                        (false, None, body)
                    }
                    ItemKind::Separator => unreachable!(),
                };

            let is_submenu = item.is_submenu();
            let mut row = h_flex()
                .id(row_id)
                .w_full()
                .when(!item.flush, |el| {
                    el.min_h(u(ITEM_MIN_H)).px(u(ITEM_PAD_X)).py(u(ITEM_PAD_Y))
                })
                .rounded(u(ITEM_RADIUS))
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .role(Role::MenuItem)
                .when_some(aria_label, |el, label| el.aria_label(label))
                .when_some(shortcut, |el, key| el.aria_keyshortcuts(key))
                .when(checked, |el| el.aria_toggled(Toggled::True))
                .when(is_active, |el| el.bg(active_bg).aria_active_descendant())
                .when(!disabled, |el| el.cursor_pointer())
                .on_prepaint(move |bounds, _, _| {
                    bounds_slot.set(bounds);
                });

            if !disabled {
                row = row
                    .on_hover(cx.listener(move |this, entered: &bool, window, cx| {
                        if *entered {
                            if this.active_index != Some(ix) {
                                this.active_index = Some(ix);
                                if !is_submenu {
                                    this.open_submenu = None;
                                }
                                cx.notify();
                            }
                            if is_submenu {
                                this.open_submenu_at(ix, window, cx);
                            }
                        }
                    }))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.activate_item(ix, ev, window, cx);
                        cx.stop_propagation();
                    }));
            }

            rows.push(
                row.child(inner)
                    .test_support()
                    .test_disabled(disabled)
                    .into_any_element(),
            );
        }

        let submenu_layer = self.open_submenu.as_ref().map(|sub| {
            let anchor_bounds = self.row_bounds[sub.index].get();
            let gap = u(SUBMENU_GAP).to_pixels(window.rem_size());
            Positioner::side(anchor_bounds)
                .placement(Placement::Right)
                .align(Align::Start)
                .offset(gap)
                .priority(POPUP_PRIORITY + 1)
                .occlude()
                .child(sub.menu.clone())
                .into_deferred(self.beyond_window)
        });

        let list = if let Some(max_h) = self.max_h {
            div()
                .relative()
                .w_full()
                .child(
                    v_flex()
                        .id(("popup-menu-scroll", menu_id))
                        .w_full()
                        .max_h(max_h)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(rows),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&self.scroll)),
                )
                .into_any_element()
        } else {
            v_flex().w_full().children(rows).into_any_element()
        };

        let mut panel = popover_surface(
            v_flex()
                .id(("popup-menu", menu_id))
                .track_focus(&self.focus_handle)
                .occlude()
                .p(u(MENU_PAD))
                .min_w(min_w)
                .role(Role::Menu)
                .aria_label(self.accessibility_label.clone())
                .on_key_down(cx.listener(Self::on_key_down))
                .child(list)
                .children(submenu_layer),
            MENU_RADIUS,
            cx,
        );
        if let Some(max_w) = self.max_w {
            panel = panel.max_w(max_w);
        }

        panel.test_support()
    }
}
