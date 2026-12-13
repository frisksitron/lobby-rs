//! Self-owned toast notifications and overlay stack with non-interactive [`Leaving`] exit ghosts.
//!
//! Built directly on `gpui` and Lobby's `ui::theme` / `ui::motion_core`. Toasts sit in the
//! top-right corner according to `cx.theme().notification` (`margins`, `width`, `max_items`),
//! support type- and key-scoped deduplication and removal, autohide timers, custom content,
//! AccessKit `Role::Alert` / `Role::Status`, and 120 ms non-interactive exit ghosts.

use std::{
    any::TypeId,
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher as _},
    rc::Rc,
    time::Duration,
};

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Task, WeakEntity, Window, div, hsla,
    prelude::FluentBuilder as _, px, svg,
};

use crate::scale::u;
use crate::ui::icons::IconName;
use crate::ui::motion_core::{Leaving, reduced_motion};
use crate::ui::root::Root;
use crate::ui::style::under;
use crate::ui::surface::{BORDER, overlay_radius};
use crate::ui::test_probe::TestSupportExt as _;
use crate::ui::theme::{Raised, Theme};
use crate::ui::title_bar::window_paddings;

/// Default auto-dismiss delay for autohiding toasts.
pub const DEFAULT_AUTOHIDE_DURATION: Duration = Duration::from_secs(5);

const DEFAULT_TOAST_RADIUS: f32 = overlay_radius(BORDER + 12.);
const TOAST_GAP: f32 = 8.;
const CLOSE_SIZE: f32 = 22.;
const CLOSE_ICON: f32 = 12.;
const LEVEL_ICON: f32 = 16.;

type ContentBuilder = Rc<dyn Fn(&NotificationContext, &mut Window, &mut App) -> AnyElement>;
type ClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Semantic severity of a [`Notification`], determining its icon tint and AccessKit role.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NotificationType {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl NotificationType {
    fn role(self) -> Role {
        match self {
            Self::Error | Self::Warning => Role::Alert,
            Self::Info | Self::Success => Role::Status,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Info => IconName::Info,
            Self::Success => IconName::CircleCheck,
            Self::Warning => IconName::TriangleAlert,
            Self::Error => IconName::CircleAlert,
        }
    }

    fn color(self, theme: &Theme) -> Hsla {
        match self {
            Self::Info => theme.info,
            Self::Success => theme.success,
            Self::Warning => theme.warning,
            Self::Error => theme.danger,
        }
    }
}

/// Type- and optional key-scoped identifier used to deduplicate or remove toasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NotificationId {
    type_id: TypeId,
    key_hash: Option<u64>,
}

impl NotificationId {
    pub fn of<T: 'static>() -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            key_hash: None,
        }
    }

    pub fn of1<T: 'static>(key: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        Self {
            type_id: TypeId::of::<T>(),
            key_hash: Some(hasher.finish()),
        }
    }

    pub fn matches_type<T: 'static>(self) -> bool {
        self.type_id == TypeId::of::<T>()
    }
}

/// Handle passed to custom [`Notification::content`] builders.
#[derive(Debug, Clone, Copy)]
pub struct NotificationContext {
    pub seq: u64,
    pub notification_type: NotificationType,
}

/// Toast notification specification pushed via [`crate::ui::root::WindowExt::push_notification`].
pub struct Notification {
    id: Option<NotificationId>,
    kind: NotificationType,
    title: Option<SharedString>,
    message: Option<SharedString>,
    content: Option<ContentBuilder>,
    autohide: bool,
    autohide_duration: Duration,
    closeable: bool,
    is_system: bool,
    on_click: Option<ClickCallback>,
    on_close: Option<ClickCallback>,
    style: StyleRefinement,
}

impl Default for Notification {
    fn default() -> Self {
        Self::new()
    }
}

impl Notification {
    pub fn new() -> Self {
        Self {
            id: None,
            kind: NotificationType::Info,
            title: None,
            message: None,
            content: None,
            autohide: true,
            autohide_duration: DEFAULT_AUTOHIDE_DURATION,
            closeable: true,
            is_system: false,
            on_click: None,
            on_close: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new()
            .notification_type(NotificationType::Info)
            .message(message)
    }

    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new()
            .notification_type(NotificationType::Success)
            .message(message)
    }

    pub fn warning(message: impl Into<SharedString>) -> Self {
        Self::new()
            .notification_type(NotificationType::Warning)
            .message(message)
    }

    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new()
            .notification_type(NotificationType::Error)
            .message(message)
    }

    /// Keys this toast by marker type `T`, replacing any active toast with the same key.
    pub fn id<T: 'static>(mut self) -> Self {
        self.id = Some(NotificationId::of::<T>());
        self
    }

    /// Keys this toast by marker type `T` and subkey `key`, replacing any active match.
    pub fn id1<T: 'static>(mut self, key: impl Hash) -> Self {
        self.id = Some(NotificationId::of1::<T>(key));
        self
    }

    pub fn notification_type(mut self, kind: NotificationType) -> Self {
        self.kind = kind;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn autohide(mut self, autohide: bool) -> Self {
        self.autohide = autohide;
        self
    }

    pub fn autohide_duration(mut self, duration: Duration) -> Self {
        self.autohide_duration = duration;
        self
    }

    pub fn closeable(mut self, closeable: bool) -> Self {
        self.closeable = closeable;
        self
    }

    /// Marks this toast as a desktop/system notification fallback.
    pub fn system(mut self) -> Self {
        self.is_system = true;
        self
    }

    /// Replaces the default title/message body with a custom content builder.
    pub fn content<E: IntoElement>(
        mut self,
        build: impl Fn(&NotificationContext, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Rc::new(move |ctx, window, cx| {
            build(ctx, window, cx).into_any_element()
        }));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    pub fn on_close(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl Styled for Notification {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl From<SharedString> for Notification {
    fn from(message: SharedString) -> Self {
        Self::new().message(message)
    }
}

impl From<String> for Notification {
    fn from(message: String) -> Self {
        Self::new().message(message)
    }
}

impl From<&'static str> for Notification {
    fn from(message: &'static str) -> Self {
        Self::new().message(message)
    }
}

struct ActiveToast {
    seq: u64,
    notification: Notification,
    _autohide: Option<Task<()>>,
}

#[derive(Clone)]
struct ToastGhost {
    seq: u64,
    title: Option<SharedString>,
    message: Option<SharedString>,
    kind: NotificationType,
    style: StyleRefinement,
}

impl ToastGhost {
    fn from_active(active: &ActiveToast) -> Self {
        Self {
            seq: active.seq,
            title: active.notification.title.clone(),
            message: active.notification.message.clone(),
            kind: active.notification.kind,
            style: active.notification.style.clone(),
        }
    }
}

/// Per-window toast stack owned by [`Root`].
#[derive(Default)]
pub(crate) struct ToastLayer {
    next_seq: u64,
    active: Vec<ActiveToast>,
    leaving: Vec<Leaving<ToastGhost>>,
}

impl ToastLayer {
    pub(crate) fn active_count(&self) -> usize {
        self.active.len()
    }

    pub(crate) fn leaving_count(&self) -> usize {
        self.leaving.len()
    }

    pub(crate) fn push(
        &mut self,
        notification: Notification,
        window: &mut Window,
        cx: &mut Context<Root>,
    ) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);

        let autohide_task = if notification.autohide && !notification.autohide_duration.is_zero() {
            let duration = notification.autohide_duration;
            Some(cx.spawn_in(window, async move |root, cx| {
                cx.background_executor().timer(duration).await;
                let _ = root.update_in(cx, |root, window, cx| {
                    root.dismiss_toast(seq, window, cx);
                });
            }))
        } else {
            None
        };

        let entry = ActiveToast {
            seq,
            notification,
            _autohide: autohide_task,
        };

        if let Some(id) = entry.notification.id
            && let Some(slot) = self
                .active
                .iter_mut()
                .find(|t| t.notification.id == Some(id))
        {
            *slot = entry;
            cx.notify();
            return;
        }

        self.active.push(entry);

        let max_items = cx
            .try_global::<Theme>()
            .map(|t| t.notification.max_items)
            .unwrap_or(3)
            .max(1);
        while self.active.len() > max_items {
            let evicted = self.active.remove(0);
            if let Some(ghost) = Leaving::start(ToastGhost::from_active(&evicted), cx) {
                self.leaving.push(ghost);
            }
        }
        cx.notify();
    }

    pub(crate) fn remove_by_type<T: 'static>(&mut self, cx: &mut App) -> Vec<ClickCallback> {
        self.retain_active(
            |t| {
                !t.notification
                    .id
                    .is_some_and(NotificationId::matches_type::<T>)
            },
            cx,
        )
    }

    pub(crate) fn remove_by_id(&mut self, id: NotificationId, cx: &mut App) -> Vec<ClickCallback> {
        self.retain_active(|t| t.notification.id != Some(id), cx)
    }

    pub(crate) fn dismiss_seq(&mut self, seq: u64, cx: &mut App) -> Option<ClickCallback> {
        let pos = self.active.iter().position(|t| t.seq == seq)?;
        let removed = self.active.remove(pos);
        if let Some(ghost) = Leaving::start(ToastGhost::from_active(&removed), cx) {
            self.leaving.push(ghost);
        }
        removed.notification.on_close
    }

    pub(crate) fn clear(&mut self, _cx: &mut App) -> Vec<ClickCallback> {
        let mut callbacks = Vec::new();
        for removed in self.active.drain(..) {
            if let Some(cb) = removed.notification.on_close {
                callbacks.push(cb);
            }
        }
        self.leaving.clear();
        callbacks
    }

    fn retain_active(
        &mut self,
        mut keep: impl FnMut(&ActiveToast) -> bool,
        cx: &mut App,
    ) -> Vec<ClickCallback> {
        let mut callbacks = Vec::new();
        let mut kept = Vec::with_capacity(self.active.len());
        for item in self.active.drain(..) {
            if keep(&item) {
                kept.push(item);
            } else {
                if let Some(ghost) = Leaving::start(ToastGhost::from_active(&item), cx) {
                    self.leaving.push(ghost);
                }
                if let Some(cb) = item.notification.on_close {
                    callbacks.push(cb);
                }
            }
        }
        self.active = kept;
        callbacks
    }

    pub(crate) fn render(
        &mut self,
        root: WeakEntity<Root>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let reduce = reduced_motion(cx);
        self.leaving
            .retain(|ghost| ghost.progress_in(now, reduce).is_some());

        if self.active.is_empty() && self.leaving.is_empty() {
            return None;
        }
        if !self.leaving.is_empty() {
            window.request_animation_frame();
        }

        let theme = cx.try_global::<Theme>().cloned().unwrap_or_default();
        let pad = window_paddings(window);
        let margins = theme.notification.margins;
        let available_w =
            (window.viewport_size().width - pad.left - pad.right - margins.left - margins.right)
                .max(Pixels::ZERO);
        let width = theme.notification.width.min(available_w);
        let shadow = toast_shadow(&theme);

        let mut items: Vec<AnyElement> = Vec::with_capacity(self.active.len() + self.leaving.len());

        for ghost in &self.leaving {
            let Some(alpha) = ghost.opacity(now) else {
                continue;
            };
            items.push(render_ghost(ghost.value(), alpha, width, &theme, &shadow));
        }

        for active in &self.active {
            items.push(render_active(
                active,
                root.clone(),
                width,
                &theme,
                &shadow,
                window,
                cx,
            ));
        }

        let stack = div()
            .id(("notification-list", 0usize))
            .absolute()
            .top(pad.top + margins.top)
            .right(pad.right + margins.right)
            .flex()
            .flex_col()
            .gap(u(TOAST_GAP))
            .children(items);

        Some(Raised::new(stack).into_any_element())
    }
}

fn toast_shadow(theme: &Theme) -> Vec<BoxShadow> {
    let ring = theme.foreground.opacity(0.10);
    let ink = hsla(0., 0., 0., 0.14);
    vec![
        BoxShadow::new(px(0.), px(0.), ring) // px: crisp 1px outer ring
            .blur_radius(px(0.)) // px: crisp 1px outer ring
            .spread_radius(px(1.)), // px: crisp 1px outer ring
        BoxShadow::new(px(0.), px(4.), ink) // px: toast drop shadow
            .blur_radius(px(6.)) // px: toast drop shadow
            .spread_radius(px(-1.)), // px: toast drop shadow
    ]
}

fn render_active(
    active: &ActiveToast,
    root: WeakEntity<Root>,
    width: Pixels,
    theme: &Theme,
    shadow: &[BoxShadow],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let n = &active.notification;
    let seq = active.seq;
    let ctx = NotificationContext {
        seq,
        notification_type: n.kind,
    };

    let body = if let Some(build) = &n.content {
        build(&ctx, window, cx)
    } else {
        default_toast_body(n.kind, n.title.as_ref(), n.message.as_ref(), theme)
    };

    let role = n.kind.role();
    let aria_label = n
        .title
        .clone()
        .or_else(|| n.message.clone())
        .unwrap_or_else(|| SharedString::new_static("Notification"));

    let on_click = n.on_click.clone();
    let defaults = StyleRefinement::default()
        .relative()
        .w(width)
        .max_w_full()
        .p_3()
        .rounded(u(DEFAULT_TOAST_RADIUS))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(shadow.to_vec());

    let close_btn = n.closeable.then(|| {
        let close_root = root.clone();
        let hover_bg = theme.hover_wash;
        let icon_color = theme.muted_foreground;
        div()
            .id(("notification-close", seq))
            .test_support()
            .occlude()
            .role(Role::Button)
            .aria_label("Dismiss notification")
            .absolute()
            .top(u(6.))
            .right(u(6.))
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
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = close_root.update(cx, |root, cx| {
                    root.dismiss_toast(seq, window, cx);
                });
            })
            .child(
                svg()
                    .path(IconName::Close.path())
                    .size(u(CLOSE_ICON))
                    .text_color(icon_color),
            )
    });

    let has_click = on_click.is_some();
    let mut card = div()
        .id(("notification-item", seq))
        .test_support()
        .occlude()
        .role(role)
        .aria_label(aria_label)
        .when_some(on_click, |d, on_click| {
            d.on_click(move |ev, window, cx| {
                on_click(ev, window, cx);
            })
        })
        .child(body)
        .children(close_btn);
    *card.style() = n.style.clone();
    under(card, defaults)
        .when(has_click, |d| d.cursor_pointer())
        .into_any_element()
}

fn render_ghost(
    ghost: &ToastGhost,
    opacity: f32,
    width: Pixels,
    theme: &Theme,
    shadow: &[BoxShadow],
) -> AnyElement {
    let body = default_toast_body(
        ghost.kind,
        ghost.title.as_ref(),
        ghost.message.as_ref(),
        theme,
    );
    let defaults = StyleRefinement::default()
        .relative()
        .w(width)
        .max_w_full()
        .p_3()
        .rounded(u(DEFAULT_TOAST_RADIUS))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(shadow.to_vec());
    let mut card = div().id(("notification-leaving", ghost.seq)).child(body);
    *card.style() = ghost.style.clone();
    under(card, defaults).opacity(opacity).into_any_element()
}

fn default_toast_body(
    kind: NotificationType,
    title: Option<&SharedString>,
    message: Option<&SharedString>,
    theme: &Theme,
) -> AnyElement {
    let icon = svg()
        .path(kind.icon().path())
        .size(u(LEVEL_ICON))
        .flex_shrink_0()
        .mt(u(2.))
        .text_color(kind.color(theme));
    let text = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .pr(u(20.))
        .gap(u(2.))
        .when_some(title.cloned(), |d, t| {
            d.child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.popover_foreground)
                    .child(t),
            )
        })
        .when_some(message.cloned(), |d, m| {
            d.child(div().text_sm().text_color(theme.muted_foreground).child(m))
        });

    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(u(10.))
        .w_full()
        .child(icon)
        .child(text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{
        AppContext as _, Context, IntoElement, Render, TestAppContext, VisualTestContext, div,
    };

    use super::*;
    use crate::ui::motion_core::LEAVING_DURATION;
    use crate::ui::root::{Root, WindowExt as _};
    use crate::ui::test_probe::{Probe, TestWindowExt as _};

    struct MarkerA;
    struct MarkerB;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    fn open_root(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|cx| {
            Theme::init(cx);
            cx.set_reduce_motion(false);
        });
        let win = cx.add_window(|window, cx| {
            let view = cx.new(|_| Blank);
            Root::new(view, window, cx)
        });
        VisualTestContext::from_window(win.into(), cx)
    }

    #[test]
    fn notification_id1_matches_across_str_and_string() {
        assert_eq!(
            NotificationId::of1::<MarkerA>("same-key"),
            NotificationId::of1::<MarkerA>(String::from("same-key"))
        );
        assert_ne!(
            NotificationId::of1::<MarkerA>("same-key"),
            NotificationId::of1::<MarkerB>("same-key")
        );
    }

    #[gpui::test]
    fn toast_push_max_items_cap_dedup_and_clear(cx: &mut TestAppContext) {
        let mut visual = open_root(cx);

        // Push 4 toasts when default max_items is 3: oldest is evicted into a Leaving ghost.
        visual.update(|window, cx| {
            window.push_notification(Notification::info("one").autohide(false), cx);
            window.push_notification(Notification::success("two").autohide(false), cx);
            window.push_notification(Notification::warning("three").autohide(false), cx);
            window.push_notification(Notification::error("four").autohide(false), cx);
        });

        let probe = Probe::capture(&mut visual);
        let active_count =
            visual.update(|window, cx| Root::read(window, cx).unwrap().toast_count());
        assert_eq!(active_count, 3, "toasts capped at max_items");
        assert!(probe.by_label("one").is_none());
        probe.assert_role_label("Status", "two");
        probe.assert_role_label("Alert", "three");
        probe.assert_role_label("Alert", "four");

        // Keyed toast replaces in place without growing the stack.
        visual.update(|window, cx| {
            window.clear_notifications(cx);
            window.push_notification(
                Notification::info("first")
                    .id1::<MarkerA>("conn")
                    .autohide(false),
                cx,
            );
            window.push_notification(
                Notification::warning("updated")
                    .id1::<MarkerA>(String::from("conn"))
                    .autohide(false),
                cx,
            );
        });
        let probe = Probe::capture(&mut visual);
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().toast_count()),
            1
        );
        probe.assert_role_label("Alert", "updated");

        // remove_notification1 removes it and enters Leaving ghost until 120 ms elapses.
        visual.update(|window, cx| {
            window.remove_notification1::<MarkerA>("conn", cx);
        });
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().toast_count()),
            0
        );
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().leaving_toast_count()),
            1
        );
        visual
            .executor()
            .advance_clock(LEAVING_DURATION + Duration::from_millis(1));
        visual.update(|window, cx| window.render_frame(cx));
        assert_eq!(
            visual.update(|window, cx| Root::read(window, cx).unwrap().leaving_toast_count()),
            0
        );
    }
}
