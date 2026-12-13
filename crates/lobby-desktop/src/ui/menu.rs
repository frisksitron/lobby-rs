//! Self-owned popup menus, right-click context menus, and imperative native-style menus on `gpui`.
//!
//! All floating menu surfaces wrap their content in [`Raised`] and position via [`Positioner`]
//! with `Deferred::beyond_window()` so menus escape Lobby's `480x400` window cleanly.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, Anchor, AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, ClickEvent, Context,
    DismissEvent, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, RenderOnce, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Subscription, WeakEntity, Window,
    accesskit::Toggled, div, prelude::FluentBuilder as _, px, svg,
};
use rustc_hash::FxHashMap;

use crate::{
    scale::u,
    ui::{
        icons::IconName,
        popover::{Align, POPUP_PRIORITY, Placement, Positioner, popover_surface},
        scrollbar::Scrollbar,
        size::{BODY_LINE_HEIGHT, BODY_TEXT_SIZE, ICON_SM},
        style::{ElementExt as _, h_flex, under, v_flex},
        surface::{nested_radius, overlay_radius},
        test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
        theme::{ActiveTheme as _, Raised},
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

        Raised::new(panel.test_support())
    }
}

/// Extension trait attaching a right-click [`PopupMenu`] to any element.
pub trait ContextMenuExt: IntoElement + Sized + 'static {
    fn context_menu(
        self,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> ContextMenu<Self> {
        ContextMenu {
            id: None,
            child: self,
            build: Rc::new(build),
            occlude: false,
            beyond_window: true,
            style: StyleRefinement::default(),
        }
    }
}

impl<E: IntoElement + 'static> ContextMenuExt for E {}

#[derive(Default)]
struct ContextMenuState {
    position: Point<Pixels>,
    menu: Option<Entity<PopupMenu>>,
    previous_focus: Option<FocusHandle>,
    _subscription: Option<Subscription>,
}

/// Wrapper element returned by [`ContextMenuExt::context_menu`].
#[derive(IntoElement)]
pub struct ContextMenu<E: IntoElement + 'static> {
    id: Option<ElementId>,
    child: E,
    build: MenuBuilder,
    occlude: bool,
    beyond_window: bool,
    style: StyleRefinement,
}

impl<E: IntoElement + 'static> ContextMenu<E> {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Blocks clicks from passing through the wrapped trigger container.
    pub fn occlude(mut self, occlude: bool) -> Self {
        self.occlude = occlude;
        self
    }

    /// Controls whether the right-click menu escapes window bounds via `beyond_window()`.
    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }
}

impl<E: IntoElement + 'static> Styled for ContextMenu<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<E: IntoElement + 'static> RenderOnce for ContextMenu<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let has_root = crate::ui::root::Root::read(window, cx).is_some();
        let build = self.build;
        let beyond_window = self.beyond_window;
        let occlude = self.occlude;

        if has_root {
            let mut wrapper = div()
                .on_mouse_down(
                    MouseButton::Right,
                    move |ev: &MouseDownEvent, window, cx| {
                        let build = build.clone();
                        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                            let menu = menu.beyond_window(beyond_window);
                            build(menu, window, cx)
                        });
                        NativeMenu::show_popup(menu, ev.position, occlude, window, cx);
                        cx.stop_propagation();
                    },
                )
                .child(self.child);
            *wrapper.style() = self.style;
            return under(wrapper, StyleRefinement::default().w_full().min_w_0());
        }

        let key = self
            .id
            .unwrap_or_else(|| ElementId::Name("ui-context-menu".into()));
        let state = window.use_keyed_state(key, cx, |_, _| ContextMenuState::default());
        let state_open = state.clone();

        let active = {
            let s = state.read(cx);
            s.menu.clone().map(|menu| (s.position, menu))
        };

        let popup = active.map(|(position, menu)| {
            let state_out = state.clone();
            let overlay_id = menu.entity_id().as_u64();
            let panel = div()
                .id(("context-menu-overlay", overlay_id))
                .on_mouse_down_out(move |_, window, cx| {
                    state_out.update(cx, |s, cx| {
                        s.menu = None;
                        s._subscription = None;
                        if let Some(prev) = s.previous_focus.take() {
                            window.focus(&prev, cx);
                        }
                        cx.notify();
                    });
                })
                .child(menu);
            let mut pos = Positioner::corner(Anchor::TopLeft, position);
            if occlude {
                pos = pos.occlude();
            }
            pos.child(panel).into_deferred(beyond_window)
        });

        let mut wrapper = div()
            .on_mouse_down(
                MouseButton::Right,
                move |ev: &MouseDownEvent, window, cx| {
                    dismiss_other_context_menus(window, Some(&state_open), cx);
                    NativeMenu::dismiss(window, cx);
                    let previous_focus = window.focused(cx);
                    let build = build.clone();
                    let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                        let menu = menu.beyond_window(beyond_window);
                        build(menu, window, cx)
                    });
                    let menu_focus = menu.focus_handle(cx);
                    window.focus(&menu_focus, cx);

                    let state_weak = state_open.downgrade();
                    let sub_focus = menu_focus.clone();
                    let sub =
                        window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                            let _ = state_weak.update(cx, |s, cx| {
                                s.menu = None;
                                s._subscription = None;
                                let moved_elsewhere = window.focused(cx).is_some()
                                    && !sub_focus.contains_focused(window, cx);
                                if !moved_elsewhere && let Some(prev) = s.previous_focus.take() {
                                    window.focus(&prev, cx);
                                } else {
                                    s.previous_focus = None;
                                }
                                cx.notify();
                            });
                        });

                    state_open.update(cx, |s, cx| {
                        s.position = ev.position;
                        s.menu = Some(menu);
                        s.previous_focus = previous_focus;
                        s._subscription = Some(sub);
                        cx.notify();
                    });
                    register_context_menu(window, &state_open, cx);
                    cx.stop_propagation();
                },
            )
            .child(self.child)
            .children(popup);
        *wrapper.style() = self.style;
        under(wrapper, StyleRefinement::default().w_full().min_w_0())
    }
}

struct ActiveNativeMenu {
    position: Point<Pixels>,
    menu: Entity<PopupMenu>,
    occlude: bool,
    previous_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

#[derive(Default)]
struct NativeMenuRegistry {
    native: FxHashMap<AnyWindowHandle, ActiveNativeMenu>,
    context: FxHashMap<AnyWindowHandle, WeakEntity<ContextMenuState>>,
}

impl Global for NativeMenuRegistry {}

/// Returns the focus handle that was active before any currently open menu took focus.
fn prior_focus_for_menu(window: &Window, cx: &App) -> Option<FocusHandle> {
    if let Some(active) = cx
        .try_global::<NativeMenuRegistry>()
        .and_then(|reg| reg.native.get(&window.window_handle()))
    {
        return active.previous_focus.clone();
    }
    window.focused(cx)
}

fn dismiss_other_context_menus(
    window: &Window,
    except: Option<&Entity<ContextMenuState>>,
    cx: &mut App,
) {
    if !cx.has_global::<NativeMenuRegistry>() {
        return;
    }
    let handle = window.window_handle();
    let prev = cx
        .global_mut::<NativeMenuRegistry>()
        .context
        .remove(&handle);
    if let Some(weak) = prev
        && except.is_none_or(|cur| weak.entity_id() != cur.entity_id())
    {
        let _ = weak.update(cx, |s, cx| {
            s.menu = None;
            s._subscription = None;
            s.previous_focus = None;
            cx.notify();
        });
    }
}

fn register_context_menu(window: &Window, state: &Entity<ContextMenuState>, cx: &mut App) {
    if cx.try_global::<NativeMenuRegistry>().is_none() {
        cx.set_global(NativeMenuRegistry::default());
    }
    cx.global_mut::<NativeMenuRegistry>()
        .context
        .insert(window.window_handle(), state.downgrade());
}

/// Imperative menu builder matching Lobby's text-field edit menu API (`NativeMenu::new()...show`).
///
/// Renders as a themed [`PopupMenu`] anchored at the requested window coordinates via
/// [`NativeMenu::render_active`] so it follows Lobby's palette and escapes small windows.
#[derive(Default)]
pub struct NativeMenu {
    items: Vec<PopupMenuItem>,
    action_context: Option<FocusHandle>,
    beyond_window: bool,
}

impl NativeMenu {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            action_context: None,
            beyond_window: true,
        }
    }

    pub fn menu(self, label: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        self.item(PopupMenuItem::new(label).action(action))
    }

    pub fn menu_with_disabled(
        self,
        label: impl Into<SharedString>,
        disabled: bool,
        action: Box<dyn Action>,
    ) -> Self {
        self.item(PopupMenuItem::new(label).action(action).disabled(disabled))
    }

    pub fn menu_with_check(
        self,
        label: impl Into<SharedString>,
        checked: bool,
        action: Box<dyn Action>,
    ) -> Self {
        self.item(PopupMenuItem::new(label).checked(checked).action(action))
    }

    pub fn item(mut self, item: PopupMenuItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn separator(self) -> Self {
        self.item(PopupMenuItem::separator())
    }

    pub fn action_context(mut self, focus: FocusHandle) -> Self {
        self.action_context = Some(focus);
        self
    }

    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }

    /// Converts this builder into a [`PopupMenu`] entity bound to the pre-menu focused element.
    pub fn into_popup_menu(self, window: &mut Window, cx: &mut App) -> Entity<PopupMenu> {
        let context = self
            .action_context
            .or_else(|| prior_focus_for_menu(window, cx));
        let items = self.items;
        let beyond_window = self.beyond_window;
        PopupMenu::build(window, cx, move |mut menu, _, _| {
            menu = menu.beyond_window(beyond_window);
            if let Some(ctx) = context {
                menu = menu.action_context(ctx);
            }
            for item in items {
                menu = menu.item(item);
            }
            menu
        })
    }

    /// Opens the menu at `position` in `window`. Call [`Self::render_active`] from the window root
    /// to paint the active menu overlay.
    pub fn show(self, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let menu = self.into_popup_menu(window, cx);
        Self::show_popup(menu, position, true, window, cx);
    }

    /// Shows an already-built [`PopupMenu`] in the window's single active menu slot.
    pub(crate) fn show_popup(
        menu: Entity<PopupMenu>,
        position: Point<Pixels>,
        occlude: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let previous_focus = prior_focus_for_menu(window, cx);
        let menu_focus = menu.focus_handle(cx);
        window.focus(&menu_focus, cx);

        let handle = window.window_handle();
        let subscription = window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
            Self::dismiss(window, cx);
        });

        dismiss_other_context_menus(window, None, cx);
        if cx.try_global::<NativeMenuRegistry>().is_none() {
            cx.set_global(NativeMenuRegistry::default());
        }
        cx.global_mut::<NativeMenuRegistry>().native.insert(
            handle,
            ActiveNativeMenu {
                position,
                menu,
                occlude,
                previous_focus,
                _subscription: subscription,
            },
        );
        window.refresh();
    }

    /// Closes any active [`NativeMenu`] in `window` and restores prior keyboard focus.
    pub fn dismiss(window: &mut Window, cx: &mut App) {
        if !cx.has_global::<NativeMenuRegistry>() {
            return;
        }
        let handle = window.window_handle();
        let removed = cx.global_mut::<NativeMenuRegistry>().native.remove(&handle);
        if let Some(active) = removed {
            let menu_focus = active.menu.focus_handle(cx);
            let moved_elsewhere =
                window.focused(cx).is_some() && !menu_focus.contains_focused(window, cx);
            if !moved_elsewhere && let Some(prev) = active.previous_focus {
                window.focus(&prev, cx);
            }
            window.refresh();
        }
    }

    /// Whether a [`NativeMenu`] is currently open in `window`.
    pub fn is_open(window: &Window, cx: &App) -> bool {
        cx.try_global::<NativeMenuRegistry>()
            .is_some_and(|reg| reg.native.contains_key(&window.window_handle()))
    }

    /// Renders the currently open [`NativeMenu`] for `window`, if any.
    pub fn render_active(window: &Window, cx: &App) -> Option<AnyElement> {
        let reg = cx.try_global::<NativeMenuRegistry>()?;
        let active = reg.native.get(&window.window_handle())?;
        let position = active.position;
        let menu = active.menu.clone();
        let occlude = active.occlude;
        let overlay_id = menu.entity_id().as_u64();
        let beyond_window = menu.read(cx).beyond_window;

        let panel = div()
            .id(("native-menu-overlay", overlay_id))
            .on_mouse_down_out(move |_, window, cx| {
                Self::dismiss(window, cx);
            })
            .child(menu);

        let mut pos = Positioner::corner(Anchor::TopLeft, position);
        if occlude {
            pos = pos.occlude();
        }
        Some(
            pos.child(panel)
                .into_deferred(beyond_window)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Render, TestAppContext, Window, actions, div, point, px};

    use super::*;
    use crate::ui::{
        test_probe::{Probe, TestWindowExt as _},
        theme::Theme,
    };

    actions!(menu_test, [TestCopyAction]);

    struct MenuFixture {
        menu: Entity<PopupMenu>,
    }

    impl Render for MenuFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p(px(16.)).child(self.menu.clone())
        }
    }

    #[gpui::test]
    fn popup_menu_keyboard_nav_skips_disabled_triggers_enter_and_closes_on_escape(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let dismissed = Rc::new(Cell::new(0));
        let triggered = Rc::new(RefCell::new(Vec::new()));

        let (view, mut visual, _) = Probe::render(cx, {
            let dismissed = dismissed.clone();
            let triggered = triggered.clone();
            move |window, cx| {
                let t1 = triggered.clone();
                let t2 = triggered.clone();
                let t3 = triggered.clone();
                let menu = PopupMenu::build(window, cx, move |menu, _, _| {
                    menu.accessibility_label("Message actions")
                        .item(
                            PopupMenuItem::new("Reply")
                                .id("item-reply")
                                .on_click(move |_, _, _| t1.borrow_mut().push("reply")),
                        )
                        .item(
                            PopupMenuItem::new("Locked")
                                .id("item-locked")
                                .disabled(true)
                                .on_click(move |_, _, _| t2.borrow_mut().push("locked")),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("Delete")
                                .id("item-delete")
                                .destructive(true)
                                .shortcut("Del")
                                .on_click(move |_, _, _| t3.borrow_mut().push("delete")),
                        )
                });
                let d = dismissed.clone();
                cx.subscribe(&menu, move |_, _, _: &DismissEvent, _| {
                    d.set(d.get() + 1);
                })
                .detach();
                let focus = menu.focus_handle(cx);
                window.focus(&focus, cx);
                MenuFixture { menu }
            }
        });

        let menu = view.read_with(&visual, |v, _| v.menu.clone());
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("Menu", "Message actions");
        probe.assert_role_label("MenuItem", "Reply");
        probe.assert_role_label("MenuItem", "Delete");
        assert!(probe.snapshot("item-locked").unwrap().disabled());

        // Down selects first interactive item ("Reply", index 0).
        visual.update(|window, cx| window.press("down", cx));
        assert_eq!(menu.read_with(&visual, |m, _| m.selected_index()), Some(0));

        // Next Down skips disabled index 1 and separator index 2, landing on "Delete" (index 3).
        visual.update(|window, cx| window.press("down", cx));
        assert_eq!(menu.read_with(&visual, |m, _| m.selected_index()), Some(3));

        // Up moves back over separator and disabled item to index 0.
        visual.update(|window, cx| window.press("up", cx));
        assert_eq!(menu.read_with(&visual, |m, _| m.selected_index()), Some(0));

        // End jumps to last enabled item ("Delete"), Home returns to first ("Reply").
        visual.update(|window, cx| window.press("end", cx));
        assert_eq!(menu.read_with(&visual, |m, _| m.selected_index()), Some(3));
        visual.update(|window, cx| window.press("home", cx));
        assert_eq!(menu.read_with(&visual, |m, _| m.selected_index()), Some(0));

        // Enter activates the active item and emits DismissEvent.
        visual.update(|window, cx| window.press("enter", cx));
        assert_eq!(*triggered.borrow(), vec!["reply"]);
        assert_eq!(dismissed.get(), 1);

        // Escape emits DismissEvent cleanly.
        visual.update(|window, cx| window.press("escape", cx));
        assert_eq!(dismissed.get(), 2);
    }

    struct ContextMenuFixture {
        picked: Rc<Cell<usize>>,
    }

    impl Render for ContextMenuFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let picked = self.picked.clone();
            div().size_full().p(px(12.)).child(
                div()
                    .id("ctx-target")
                    .w(px(180.))
                    .h(px(60.))
                    .test_support()
                    .context_menu(move |menu, _, _| {
                        let picked = picked.clone();
                        menu.item(
                            PopupMenuItem::new("Copy")
                                .id("ctx-copy")
                                .on_click(move |_, _, _| picked.set(picked.get() + 1)),
                        )
                    }),
            )
        }
    }

    #[gpui::test]
    fn context_menu_opens_on_right_click_and_activates_item(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let picked = Rc::new(Cell::new(0));
        let (_view, mut visual, probe) = Probe::render(cx, {
            let picked = picked.clone();
            move |_, _| ContextMenuFixture { picked }
        });

        assert!(probe.snapshot("ctx-copy").is_none());

        // Right-click inside ctx-target opens the context menu.
        let target = probe.snapshot("ctx-target").unwrap().bounds().center();
        visual.update(|window, cx| {
            let modifiers = window.modifiers();
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position: target,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.render_frame(cx);
        });

        let probe = Probe::capture(&mut visual);
        assert!(probe.snapshot("ctx-copy").is_some());

        // Clicking the item fires its handler and dismisses the menu.
        visual.update(|window, cx| window.click("ctx-copy", cx));
        let probe = Probe::capture(&mut visual);
        assert_eq!(picked.get(), 1);
        assert!(probe.snapshot("ctx-copy").is_none());
    }

    struct NativeMenuHostFixture {
        focus: FocusHandle,
        copied: Rc<Cell<usize>>,
    }

    impl Render for NativeMenuHostFixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let copied = self.copied.clone();
            div()
                .size_full()
                .track_focus(&self.focus)
                .on_action(move |_: &TestCopyAction, _, _| {
                    copied.set(copied.get() + 1);
                })
                .children(NativeMenu::render_active(window, cx))
        }
    }

    #[gpui::test]
    fn native_menu_dispatches_action_to_focused_context(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let copied = Rc::new(Cell::new(0));
        let (view, mut visual, _) = Probe::render(cx, {
            let copied = copied.clone();
            move |_, cx| NativeMenuHostFixture {
                focus: cx.focus_handle(),
                copied,
            }
        });
        let focus = view.read_with(&visual, |v, _| v.focus.clone());

        visual.update(|window, cx| {
            window.focus(&focus, cx);
            window.render_frame(cx);
            NativeMenu::new()
                .menu_with_disabled("Cut", true, Box::new(TestCopyAction))
                .menu("Copy", Box::new(TestCopyAction))
                .separator()
                .show(point(px(20.), px(20.)), window, cx);
            window.render_frame(cx);
            assert!(NativeMenu::is_open(window, cx));
        });

        // Down skips disabled "Cut" and lands on "Copy", Enter dispatches TestCopyAction.
        visual.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        });
        assert!(!visual.update(|window, cx| NativeMenu::is_open(window, cx)));
        assert_eq!(copied.get(), 1);
    }

    #[gpui::test]
    fn sibling_context_menus_in_root_render_once_without_duplicate_a11y_ids(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        struct SiblingRows;
        impl Render for SiblingRows {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                v_flex().size_full().children((0..3usize).map(|ix| {
                    div()
                        .id(SharedString::from(format!("ctx-row-{ix}")))
                        .w(px(200.))
                        .h(px(32.))
                        .test_support()
                        .context_menu(move |menu, _, _| {
                            menu.item(PopupMenuItem::new(format!("Action {ix}")))
                        })
                }))
            }
        }

        let (_root, mut visual, probe) = Probe::render(cx, |window, cx| {
            let inner = cx.new(|_| SiblingRows);
            crate::ui::root::Root::new(inner, window, cx)
        });
        let row0 = probe.snapshot("ctx-row-0").unwrap().bounds().center();
        visual.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position: row0,
                    modifiers: gpui::Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("MenuItem", "Action 0");
    }

    #[gpui::test]
    fn submenu_left_and_escape_close_only_submenu_and_refocus_parent(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        struct Host;
        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .children(NativeMenu::render_active(window, cx))
            }
        }
        let (_, visual) = cx.add_window_view(|_, _| Host);
        let menu = visual.update(|window, cx| {
            let menu = PopupMenu::build(window, cx, |m, _, _| {
                m.submenu("More", |sub, _, _| sub.item(PopupMenuItem::new("Nested")))
            });
            NativeMenu::show_popup(menu.clone(), point(px(20.), px(20.)), true, window, cx);
            window.render_frame(cx);
            menu
        });

        visual.update(|window, cx| {
            window.press("down", cx);
            window.press("right", cx);
        });
        assert!(
            menu.read_with(visual, |m, _| m.open_submenu.is_some()),
            "right arrow should open submenu"
        );

        // Left closes only the submenu, keeping parent open and refocused.
        visual.update(|window, cx| window.press("left", cx));
        assert!(visual.update(|window, cx| NativeMenu::is_open(window, cx)));
        assert!(
            menu.read_with(visual, |m, _| m.open_submenu.is_none()),
            "left arrow should close submenu"
        );

        // Re-open submenu and press Escape: still keeps parent open.
        visual.update(|window, cx| window.press("right", cx));
        assert!(menu.read_with(visual, |m, _| m.open_submenu.is_some()));
        visual.update(|window, cx| window.press("escape", cx));
        assert!(visual.update(|window, cx| NativeMenu::is_open(window, cx)));
        assert!(
            menu.read_with(visual, |m, _| m.open_submenu.is_none()),
            "first escape should close only the submenu"
        );

        // Second Escape closes the parent menu.
        visual.update(|window, cx| window.press("escape", cx));
        assert!(
            !visual.update(|window, cx| NativeMenu::is_open(window, cx)),
            "second escape should close the parent menu"
        );
    }
}
