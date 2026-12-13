//! Right-click ContextMenu wrapper and window-level active menu overlay host.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, AnyWindowHandle, App, Context, DismissEvent, Entity, FocusHandle,
    Focusable as _, Global, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, RenderOnce, StyleRefinement, Styled, Subscription, Window,
    div,
};
use rustc_hash::FxHashMap;

use super::{MenuBuilder, PopupMenu};
use crate::ui::{popover::Positioner, style::under};

/// Extension trait attaching a right-click [`PopupMenu`] to any element.
pub trait ContextMenuExt: IntoElement + Sized + 'static {
    fn context_menu(
        self,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> ContextMenu<Self> {
        ContextMenu {
            child: self,
            build: Rc::new(build),
            occlude: false,
            beyond_window: true,
            style: StyleRefinement::default(),
        }
    }
}

impl<E: IntoElement + 'static> ContextMenuExt for E {}

/// Wrapper element returned by [`ContextMenuExt::context_menu`].
#[derive(IntoElement)]
pub struct ContextMenu<E: IntoElement + 'static> {
    child: E,
    build: MenuBuilder,
    occlude: bool,
    beyond_window: bool,
    style: StyleRefinement,
}

impl<E: IntoElement + 'static> ContextMenu<E> {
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
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let build = self.build;
        let beyond_window = self.beyond_window;
        let occlude = self.occlude;

        let mut wrapper = div()
            .on_mouse_down(
                MouseButton::Right,
                move |ev: &MouseDownEvent, window, cx| {
                    let build = build.clone();
                    let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                        let menu = menu.beyond_window(beyond_window);
                        build(menu, window, cx)
                    });
                    PopupMenu::show_at(menu, ev.position, occlude, window, cx);
                    cx.stop_propagation();
                },
            )
            .child(self.child);
        *wrapper.style() = self.style;
        under(wrapper, StyleRefinement::default().w_full().min_w_0())
    }
}

struct ActiveMenu {
    position: Point<Pixels>,
    menu: Entity<PopupMenu>,
    occlude: bool,
    previous_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

#[derive(Default)]
struct ActiveMenuRegistry {
    by_window: FxHashMap<AnyWindowHandle, ActiveMenu>,
}

impl Global for ActiveMenuRegistry {}

/// Returns the focus handle that was active before any currently open menu took focus.
fn prior_focus_for_menu(window: &Window, cx: &App) -> Option<FocusHandle> {
    if let Some(active) = cx
        .try_global::<ActiveMenuRegistry>()
        .and_then(|reg| reg.by_window.get(&window.window_handle()))
    {
        return active.previous_focus.clone();
    }
    window.focused(cx)
}

impl PopupMenu {
    /// Shows `menu` at `position` in the window's single active menu slot hosted by [`Root`].
    ///
    /// If `menu` has no explicit `action_context`, it inherits the focus handle active before any
    /// open menu took focus so right-clicking from one menu to another keeps action dispatch and
    /// Escape focus restoration intact.
    pub fn show_at(
        menu: Entity<PopupMenu>,
        position: Point<Pixels>,
        occlude: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let previous_focus = prior_focus_for_menu(window, cx);
        if let Some(ctx) = previous_focus.clone() {
            menu.update(cx, |m, _| {
                if m.action_context.is_none() {
                    m.action_context = Some(ctx);
                }
            });
        }
        let menu_focus = menu.focus_handle(cx);
        window.focus(&menu_focus, cx);

        let handle = window.window_handle();
        let subscription = window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
            Self::dismiss_active(window, cx);
        });

        if cx.try_global::<ActiveMenuRegistry>().is_none() {
            cx.set_global(ActiveMenuRegistry::default());
        }
        cx.global_mut::<ActiveMenuRegistry>().by_window.insert(
            handle,
            ActiveMenu {
                position,
                menu,
                occlude,
                previous_focus,
                _subscription: subscription,
            },
        );
        window.refresh();
    }

    /// Closes the active overlay menu in `window`, if any, and restores prior keyboard focus.
    pub fn dismiss_active(window: &mut Window, cx: &mut App) {
        if !cx.has_global::<ActiveMenuRegistry>() {
            return;
        }
        let handle = window.window_handle();
        let removed = cx
            .global_mut::<ActiveMenuRegistry>()
            .by_window
            .remove(&handle);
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

    /// Whether an overlay menu is currently open in `window`.
    pub fn is_active_open(window: &Window, cx: &App) -> bool {
        cx.try_global::<ActiveMenuRegistry>()
            .is_some_and(|reg| reg.by_window.contains_key(&window.window_handle()))
    }

    /// Renders the currently open overlay menu for `window`, if any. Called by [`Root`].
    pub fn render_active(window: &Window, cx: &App) -> Option<AnyElement> {
        let reg = cx.try_global::<ActiveMenuRegistry>()?;
        let active = reg.by_window.get(&window.window_handle())?;
        let position = active.position;
        let menu = active.menu.clone();
        let occlude = active.occlude;
        let overlay_id = menu.entity_id().as_u64();
        let beyond_window = menu.read(cx).beyond_window;

        let panel = div()
            .id(("active-menu-overlay", overlay_id))
            .on_mouse_down_out(move |_, window, cx| {
                Self::dismiss_active(window, cx);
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
    use std::cell::{Cell, RefCell};

    use gpui::{
        AppContext as _, Context, Render, SharedString, TestAppContext, Window, actions, div,
        point, px,
    };

    use super::super::PopupMenuItem;
    use super::*;
    use crate::ui::{
        style::v_flex,
        test_probe::{Probe, TestSupportExt as _, TestWindowExt as _},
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
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let picked = self.picked.clone();
            div()
                .size_full()
                .p(px(12.))
                .child(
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
                .children(PopupMenu::render_active(window, cx))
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
                .children(PopupMenu::render_active(window, cx))
        }
    }

    #[gpui::test]
    fn active_menu_dispatches_action_to_focused_context(cx: &mut TestAppContext) {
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
            let menu = PopupMenu::build(window, cx, |m, _, _| {
                m.menu_with_disabled("Cut", Box::new(TestCopyAction), true)
                    .menu("Copy", Box::new(TestCopyAction))
                    .separator()
            });
            PopupMenu::show_at(menu, point(px(20.), px(20.)), true, window, cx);
            window.render_frame(cx);
            assert!(PopupMenu::is_active_open(window, cx));
        });

        // Down skips disabled "Cut" and lands on "Copy", Enter dispatches TestCopyAction.
        visual.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        });
        assert!(!visual.update(|window, cx| PopupMenu::is_active_open(window, cx)));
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
                    .children(PopupMenu::render_active(window, cx))
            }
        }
        let (_, visual) = cx.add_window_view(|_, _| Host);
        let menu = visual.update(|window, cx| {
            let menu = PopupMenu::build(window, cx, |m, _, _| {
                m.submenu("More", |sub, _, _| sub.item(PopupMenuItem::new("Nested")))
            });
            PopupMenu::show_at(menu.clone(), point(px(20.), px(20.)), true, window, cx);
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
        assert!(visual.update(|window, cx| PopupMenu::is_active_open(window, cx)));
        assert!(
            menu.read_with(visual, |m, _| m.open_submenu.is_none()),
            "left arrow should close submenu"
        );

        // Re-open submenu and press Escape: still keeps parent open.
        visual.update(|window, cx| window.press("right", cx));
        assert!(menu.read_with(visual, |m, _| m.open_submenu.is_some()));
        visual.update(|window, cx| window.press("escape", cx));
        assert!(visual.update(|window, cx| PopupMenu::is_active_open(window, cx)));
        assert!(
            menu.read_with(visual, |m, _| m.open_submenu.is_none()),
            "first escape should close only the submenu"
        );

        // Second Escape closes the parent menu.
        visual.update(|window, cx| window.press("escape", cx));
        assert!(
            !visual.update(|window, cx| PopupMenu::is_active_open(window, cx)),
            "second escape should close the parent menu"
        );
    }
}
