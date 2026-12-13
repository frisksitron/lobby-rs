//! Self-owned window root overlay host, [`RootPlugin`] extension mechanism, and [`WindowExt`].
//!
//! [`Root`] wraps the application's primary view and paints overlays in an explicit, deterministic
//! layer stack:
//! 1. Focus-visible capture tracker
//! 2. Application view
//! 3. Active modal dialogs and non-interactive [`Leaving`] dialog exit ghosts
//! 4. Toast notifications and non-interactive [`Leaving`] toast exit ghosts
//! 5. Registered [`RootPlugin`] entities (`CommandKeys`, `HeldButtons`, `TooltipHost`)
//!
//! Closing the last active dialog restores keyboard focus through
//! [`crate::ui::focus::restore_window_focus`] so focus is never stranded in a dropped overlay.

use std::{any::TypeId, hash::Hash, rc::Rc};

use gpui::{
    AnyElement, AnyEntity, AnyView, App, AppContext as _, ClickEvent, Context, Div, Entity,
    FocusHandle, Global, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    Render, Stateful, StyleRefinement, Styled as _, Window, actions, div,
};

use crate::ui::dialog::{
    ActiveDialog, AlertDialog, Dialog, DialogGhost, DialogId, render_active_dialog,
    render_leaving_dialog,
};
use crate::ui::focus::{restore_window_focus, set_window_root};
use crate::ui::focus_trap;
use crate::ui::focus_visible::FocusVisible;
use crate::ui::motion_core::{Leaving, reduced_motion};
use crate::ui::style::under;
use crate::ui::theme::Theme;
use crate::ui::toast::{Notification, NotificationId, ToastLayer};

actions!(ui_root, [Tab, TabPrev]);

struct RootKeyBindings;

impl Global for RootKeyBindings {}

fn ensure_root_keybindings(cx: &mut App) {
    if cx.try_global::<RootKeyBindings>().is_some() {
        return;
    }
    cx.set_global(RootKeyBindings);
    cx.bind_keys([
        KeyBinding::new("tab", Tab, Some("Root")),
        KeyBinding::new("shift-tab", TabPrev, Some("Root")),
    ]);
}

/// Window-scoped plugin hosted by [`Root`] (for example `CommandKeys`, `HeldButtons`, and
/// `TooltipHost`).
pub trait RootPlugin: Render + Sized + 'static {
    /// Called at the start of every [`Root`] render before building the window tree.
    fn prepare(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Optionally adjusts the [`Root`] surface container before children are attached.
    fn style(&self, _surface: &mut Stateful<Div>, _window: &mut Window, _cx: &mut App) {}

    /// Optionally wraps the rendered [`Root`] surface (for example to capture window key-downs).
    fn decorate(
        &self,
        surface: AnyElement,
        _root: &Root,
        _window: &mut Window,
        _cx: &mut App,
    ) -> impl IntoElement {
        surface
    }
}

#[derive(Clone)]
struct PluginSlot {
    type_id: TypeId,
    entity: AnyEntity,
    view: AnyView,
    prepare_fn: fn(&AnyEntity, &mut Window, &mut App),
    style_fn: fn(&AnyEntity, &mut Stateful<Div>, &mut Window, &mut App),
    decorate_fn: fn(&AnyEntity, AnyElement, &Root, &mut Window, &mut App) -> AnyElement,
}

impl PluginSlot {
    fn from_entity<T: RootPlugin + Render + 'static>(entity: Entity<T>) -> Self {
        let view = AnyView::from(entity.clone());
        Self {
            type_id: TypeId::of::<T>(),
            entity: entity.into_any(),
            view,
            prepare_fn: |any, window, cx| {
                if let Ok(entity) = any.clone().downcast::<T>() {
                    entity.update(cx, |plugin, cx| plugin.prepare(window, cx));
                }
            },
            style_fn: |any, surface, window, cx| {
                if let Ok(entity) = any.clone().downcast::<T>() {
                    entity.update(cx, |plugin, cx| plugin.style(surface, window, cx));
                }
            },
            decorate_fn: |any, surface, root, window, cx| {
                if let Ok(entity) = any.clone().downcast::<T>() {
                    let built = entity.update(cx, |plugin, cx| {
                        plugin
                            .decorate(surface, root, window, cx)
                            .into_any_element()
                    });
                    return built;
                }
                surface
            },
        }
    }
}

type PluginFactory = Rc<dyn Fn(&mut Window, &mut App) -> PluginSlot>;

#[derive(Default)]
struct PluginRegistry {
    factories: Vec<(TypeId, PluginFactory)>,
}

impl Global for PluginRegistry {}

type CloseCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct ClosedDialogs {
    callbacks: Vec<CloseCallback>,
    restore_focus: Option<Option<FocusHandle>>,
}

/// Top-level GPUI window root owning the app view, modal dialogs, toasts, and plugins.
pub struct Root {
    view: AnyView,
    style: StyleRefinement,
    root_focus: FocusHandle,
    plugins: Vec<PluginSlot>,
    next_dialog_id: u64,
    dialogs: Vec<ActiveDialog>,
    leaving_dialogs: Vec<Leaving<DialogGhost>>,
    prior_focus: Option<FocusHandle>,
    toasts: ToastLayer,
}

impl Root {
    /// Wraps `view` as the window's root view, registers the window-root focus floor, and
    /// instantiates all registered [`RootPlugin`]s.
    pub fn new(view: impl Into<AnyView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Theme::init(cx);
        FocusVisible::init(cx);
        focus_trap::init(cx);
        ensure_root_keybindings(cx);

        let root_focus = cx.focus_handle();
        set_window_root(&root_focus, window, cx);

        let factories: Vec<PluginFactory> = cx
            .try_global::<PluginRegistry>()
            .map(|reg| reg.factories.iter().map(|(_, f)| Rc::clone(f)).collect())
            .unwrap_or_default();
        let plugins = factories
            .into_iter()
            .map(|factory| factory(window, cx))
            .collect();

        Self {
            view: view.into(),
            style: StyleRefinement::default(),
            root_focus,
            plugins,
            next_dialog_id: 1,
            dialogs: Vec::new(),
            leaving_dialogs: Vec::new(),
            prior_focus: None,
            toasts: ToastLayer::default(),
        }
    }

    /// Registers a [`RootPlugin`] factory instantiated for every [`Root`] opened afterward.
    ///
    /// Re-registering the same plugin type replaces its previous factory instead of duplicating it.
    pub fn register_plugin<T: RootPlugin + Render + 'static>(
        cx: &mut App,
        build: impl Fn(&mut Window, &mut Context<T>) -> T + 'static,
    ) {
        if cx.try_global::<PluginRegistry>().is_none() {
            cx.set_global(PluginRegistry::default());
        }
        let type_id = TypeId::of::<T>();
        let build = Rc::new(build);
        let factory: PluginFactory = Rc::new(move |window, cx| {
            let build = Rc::clone(&build);
            let entity = cx.new(|cx| build(window, cx));
            PluginSlot::from_entity(entity)
        });
        let registry = cx.global_mut::<PluginRegistry>();
        if let Some((_, existing)) = registry.factories.iter_mut().find(|(id, _)| *id == type_id) {
            *existing = factory;
        } else {
            registry.factories.push((type_id, factory));
        }
    }

    /// Reads the [`Root`] entity mounted in `window`, if any.
    pub fn read<'a>(window: &Window, cx: &'a App) -> Option<&'a Root> {
        window.root::<Root>()?.map(|entity| entity.read(cx))
    }

    /// Mutably updates the [`Root`] entity mounted in `window`, if any.
    pub fn update<R>(
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut Root, &mut Window, &mut Context<Root>) -> R,
    ) -> Option<R> {
        let entity = window.root::<Root>()??;
        Some(entity.update(cx, |root, cx| f(root, window, cx)))
    }

    /// Returns the primary application view hosted inside this [`Root`].
    pub fn view(&self) -> &AnyView {
        &self.view
    }

    /// Returns the mounted [`Entity`] for plugin `T`, if registered before this window opened.
    pub fn plugin<T: 'static>(&self) -> Option<Entity<T>> {
        let target = TypeId::of::<T>();
        self.plugins
            .iter()
            .find(|slot| slot.type_id == target)
            .and_then(|slot| slot.entity.clone().downcast::<T>().ok())
    }

    /// Mutable style overrides for the root surface container.
    pub fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }

    /// Returns `true` while at least one interactive dialog is open (returns `false` immediately
    /// once the dialog enters its non-interactive [`Leaving`] exit ghost).
    pub fn has_active_dialog(&self) -> bool {
        !self.dialogs.is_empty()
    }

    /// Number of currently active toast notifications.
    pub fn toast_count(&self) -> usize {
        self.toasts.active_count()
    }

    /// Number of toast [`Leaving`] exit ghosts currently fading out.
    pub fn leaving_toast_count(&self) -> usize {
        self.toasts.leaving_count()
    }

    /// Number of dialog [`Leaving`] exit ghosts currently fading out.
    pub fn leaving_dialog_count(&self) -> usize {
        self.leaving_dialogs.len()
    }

    /// Fallback window-root [`FocusHandle`] registered with [`crate::ui::focus::set_window_root`].
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.root_focus
    }

    fn push_dialog(
        &mut self,
        is_alert: bool,
        builder: crate::ui::dialog::DialogBuilder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (DialogId, FocusHandle) {
        if self.dialogs.is_empty() {
            self.prior_focus = window.focused(cx);
        }
        let id = DialogId(self.next_dialog_id);
        self.next_dialog_id = self.next_dialog_id.wrapping_add(1);
        let focus_handle = cx.focus_handle();
        let opened_at = cx.background_executor().now();
        self.dialogs.push(ActiveDialog::new(
            id,
            focus_handle.clone(),
            opened_at,
            is_alert,
            builder,
        ));
        cx.notify();
        (id, focus_handle)
    }

    fn pop_top_dialog(&mut self, cx: &mut Context<Self>) -> ClosedDialogs {
        let Some(active) = self.dialogs.pop() else {
            return ClosedDialogs {
                callbacks: Vec::new(),
                restore_focus: None,
            };
        };
        self.retire_dialog(active, cx)
    }

    fn remove_dialog_by_id(&mut self, id: DialogId, cx: &mut Context<Self>) -> ClosedDialogs {
        let Some(pos) = self.dialogs.iter().position(|d| d.id == id) else {
            return ClosedDialogs {
                callbacks: Vec::new(),
                restore_focus: None,
            };
        };
        let active = self.dialogs.remove(pos);
        self.retire_dialog(active, cx)
    }

    fn remove_all_dialogs(&mut self, cx: &mut Context<Self>) -> ClosedDialogs {
        if self.dialogs.is_empty() {
            return ClosedDialogs {
                callbacks: Vec::new(),
                restore_focus: None,
            };
        }
        let mut callbacks = Vec::new();
        for active in self.dialogs.drain(..) {
            if let Some(ghost) = Leaving::start(active.snapshot_ghost(), cx) {
                self.leaving_dialogs.push(ghost);
            }
            if let Some(cb) = active.take_close_callback() {
                callbacks.push(cb);
            }
        }
        let restore_focus = Some(self.prior_focus.take());
        cx.notify();
        ClosedDialogs {
            callbacks,
            restore_focus,
        }
    }

    fn retire_dialog(&mut self, active: ActiveDialog, cx: &mut Context<Self>) -> ClosedDialogs {
        if let Some(ghost) = Leaving::start(active.snapshot_ghost(), cx) {
            self.leaving_dialogs.push(ghost);
        }
        let callbacks = active.take_close_callback().into_iter().collect();
        let restore_focus = if let Some(top) = self.dialogs.last() {
            Some(Some(top.focus_handle.clone()))
        } else {
            Some(self.prior_focus.take())
        };
        cx.notify();
        ClosedDialogs {
            callbacks,
            restore_focus,
        }
    }

    pub(crate) fn dismiss_toast(&mut self, seq: u64, window: &mut Window, cx: &mut Context<Self>) {
        let cb = self.toasts.dismiss_seq(seq, cx);
        cx.notify();
        if let Some(cb) = cb {
            window.defer(cx, move |window, cx| {
                cb(&ClickEvent::default(), window, cx);
            });
        }
    }
}

fn finish_dialog_close(closed: ClosedDialogs, window: &mut Window, cx: &mut App) {
    if let Some(prior) = closed.restore_focus {
        window.defer(cx, move |window, cx| {
            restore_window_focus(prior.as_ref(), window, cx);
        });
    }
    if !closed.callbacks.is_empty() {
        let callbacks = closed.callbacks;
        window.defer(cx, move |window, cx| {
            for cb in callbacks {
                cb(&ClickEvent::default(), window, cx);
            }
        });
    }
}

fn finish_toast_close(callbacks: Vec<CloseCallback>, window: &mut Window, cx: &mut App) {
    for cb in callbacks {
        cb(&ClickEvent::default(), window, cx);
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plugins = self.plugins.clone();
        for slot in &plugins {
            (slot.prepare_fn)(&slot.entity, window, cx);
        }

        let now = cx.background_executor().now();
        let reduce = reduced_motion(cx);
        self.leaving_dialogs
            .retain(|ghost| ghost.progress_in(now, reduce).is_some());
        if !self.leaving_dialogs.is_empty() {
            window.request_animation_frame();
        }

        let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
        window.set_rem_size(theme.font_size);
        let defaults = StyleRefinement::default()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground);

        let mut surface = div().id("root");
        *surface.style() = self.style.clone();
        let mut surface = under(surface, defaults);

        for slot in &plugins {
            (slot.style_fn)(&slot.entity, &mut surface, window, cx);
        }

        let weak_root = cx.weak_entity();
        let mut dialog_layers: Vec<AnyElement> =
            Vec::with_capacity(self.leaving_dialogs.len() + self.dialogs.len());

        // Non-interactive Leaving ghosts paint behind active dialogs and never intercept input.
        for ghost in &self.leaving_dialogs {
            if let Some(el) = render_leaving_dialog(ghost, now, window, cx) {
                dialog_layers.push(el);
            }
        }
        for active in &self.dialogs {
            dialog_layers.push(render_active_dialog(active, window, cx));
        }

        let toast_layer = self.toasts.render(weak_root, window, cx);
        let native_menu_layer = crate::ui::menu::NativeMenu::render_active(window, cx);

        // Keep `root_focus` mounted above `surface` so plugin `style()` hooks (which may attach
        // their own focus handle to `surface`) never unmount the restoration floor.
        let composed = div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("Root")
            .track_focus(&self.root_focus)
            .on_action(|_: &Tab, window, cx| {
                window.focus_next(cx);
            })
            .on_action(|_: &TabPrev, window, cx| {
                window.focus_prev(cx);
            })
            .child(
                surface
                    .child(FocusVisible::tracker())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .size_full()
                            .child(self.view.clone()),
                    )
                    .children(dialog_layers)
                    .children(toast_layer)
                    .children(native_menu_layer)
                    .children(
                        plugins
                            .iter()
                            .map(|slot| div().absolute().size_0().child(slot.view.clone())),
                    ),
            )
            .into_any_element();

        let mut decorated = composed;
        for slot in &plugins {
            decorated = (slot.decorate_fn)(&slot.entity, decorated, self, window, cx);
        }
        decorated
    }
}

/// Overlay helpers on [`gpui::Window`] backed by the window's [`Root`].
pub trait WindowExt {
    fn open_dialog(
        &mut self,
        cx: &mut App,
        build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    ) -> DialogId;

    fn open_alert_dialog(
        &mut self,
        cx: &mut App,
        build: impl Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
    ) -> DialogId;

    fn has_active_dialog(&self, cx: &App) -> bool;

    fn close_dialog(&mut self, cx: &mut App);

    fn close_dialog_by_id(&mut self, id: DialogId, cx: &mut App);

    fn close_all_dialogs(&mut self, cx: &mut App);

    fn push_notification(&mut self, notification: impl Into<Notification>, cx: &mut App);

    fn remove_notification<T: 'static>(&mut self, cx: &mut App);

    fn remove_notification1<T: 'static>(&mut self, key: impl Hash, cx: &mut App);

    fn clear_notifications(&mut self, cx: &mut App);
}

impl WindowExt for Window {
    fn open_dialog(
        &mut self,
        cx: &mut App,
        build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    ) -> DialogId {
        let builder: crate::ui::dialog::DialogBuilder =
            Rc::new(move |window, cx| build(Dialog::new(), window, cx).into_built());
        let Some((id, focus)) = Root::update(self, cx, |root, window, cx| {
            root.push_dialog(false, builder, window, cx)
        }) else {
            return DialogId(0);
        };
        self.focus(&focus, cx);
        id
    }

    fn open_alert_dialog(
        &mut self,
        cx: &mut App,
        build: impl Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
    ) -> DialogId {
        let builder: crate::ui::dialog::DialogBuilder =
            Rc::new(move |window, cx| build(AlertDialog::new(), window, cx).into_built());
        let Some((id, focus)) = Root::update(self, cx, |root, window, cx| {
            root.push_dialog(true, builder, window, cx)
        }) else {
            return DialogId(0);
        };
        self.focus(&focus, cx);
        id
    }

    fn has_active_dialog(&self, cx: &App) -> bool {
        Root::read(self, cx).is_some_and(Root::has_active_dialog)
    }

    fn close_dialog(&mut self, cx: &mut App) {
        if let Some(closed) = Root::update(self, cx, |root, _, cx| root.pop_top_dialog(cx)) {
            finish_dialog_close(closed, self, cx);
        }
    }

    fn close_dialog_by_id(&mut self, id: DialogId, cx: &mut App) {
        if let Some(closed) = Root::update(self, cx, |root, _, cx| root.remove_dialog_by_id(id, cx))
        {
            finish_dialog_close(closed, self, cx);
        }
    }

    fn close_all_dialogs(&mut self, cx: &mut App) {
        if let Some(closed) = Root::update(self, cx, |root, _, cx| root.remove_all_dialogs(cx)) {
            finish_dialog_close(closed, self, cx);
        }
    }

    fn push_notification(&mut self, notification: impl Into<Notification>, cx: &mut App) {
        let notification = notification.into();
        Root::update(self, cx, |root, window, cx| {
            root.toasts.push(notification, window, cx);
        });
    }

    fn remove_notification<T: 'static>(&mut self, cx: &mut App) {
        if let Some(callbacks) = Root::update(self, cx, |root, _, cx| {
            let cbs = root.toasts.remove_by_type::<T>(cx);
            cx.notify();
            cbs
        }) {
            finish_toast_close(callbacks, self, cx);
        }
    }

    fn remove_notification1<T: 'static>(&mut self, key: impl Hash, cx: &mut App) {
        let id = NotificationId::of1::<T>(key);
        if let Some(callbacks) = Root::update(self, cx, |root, _, cx| {
            let cbs = root.toasts.remove_by_id(id, cx);
            cx.notify();
            cbs
        }) {
            finish_toast_close(callbacks, self, cx);
        }
    }

    fn clear_notifications(&mut self, cx: &mut App) {
        if let Some(callbacks) = Root::update(self, cx, |root, _, cx| {
            let cbs = root.toasts.clear(cx);
            cx.notify();
            cbs
        }) {
            finish_toast_close(callbacks, self, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, div};

    use super::*;
    use crate::ui::test_probe::TestWindowExt as _;

    struct SampleView;

    impl Render for SampleView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("sample-view").size_full()
        }
    }

    struct CounterPlugin {
        prepares: Rc<Cell<usize>>,
        decorated: Rc<Cell<usize>>,
    }

    impl Render for CounterPlugin {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::Empty
        }
    }

    impl RootPlugin for CounterPlugin {
        fn prepare(&mut self, _: &mut Window, _: &mut Context<Self>) {
            self.prepares.set(self.prepares.get() + 1);
        }

        fn decorate(
            &self,
            surface: AnyElement,
            _: &Root,
            _: &mut Window,
            _: &mut App,
        ) -> impl IntoElement {
            self.decorated.set(self.decorated.get() + 1);
            surface
        }
    }

    #[gpui::test]
    fn root_hosts_plugins_view_and_dialog_stack(cx: &mut TestAppContext) {
        let prepares = Rc::new(Cell::new(0));
        let decorated = Rc::new(Cell::new(0));
        let p = Rc::clone(&prepares);
        let d = Rc::clone(&decorated);

        cx.update(|cx| {
            Theme::init(cx);
            Root::register_plugin(cx, move |_, _| CounterPlugin {
                prepares: Rc::clone(&p),
                decorated: Rc::clone(&d),
            });
        });

        let win = cx.add_window(|window, cx| {
            let view = cx.new(|_| SampleView);
            Root::new(view, window, cx)
        });
        let mut visual = VisualTestContext::from_window(win.into(), cx);

        visual.update(|window, cx| {
            window.render_frame(cx);
            let root = Root::read(window, cx).expect("root mounted");
            assert!(root.view().clone().downcast::<SampleView>().is_ok());
            assert!(root.plugin::<CounterPlugin>().is_some());
            assert!(!window.has_active_dialog(cx));
        });
        assert!(prepares.get() >= 1);
        assert!(decorated.get() >= 1);

        // Open two stacked dialogs, close one by ID, then close all.
        let (first, second) = visual.update(|window, cx| {
            let a = window.open_dialog(cx, |d, _, _| d.title("First"));
            let b = window.open_dialog(cx, |d, _, _| d.title("Second"));
            assert!(window.has_active_dialog(cx));
            (a, b)
        });
        assert_ne!(first, second);

        visual.update(|window, cx| {
            window.close_dialog_by_id(first, cx);
            assert!(window.has_active_dialog(cx));
            window.close_all_dialogs(cx);
            assert!(!window.has_active_dialog(cx));
        });
    }
}
