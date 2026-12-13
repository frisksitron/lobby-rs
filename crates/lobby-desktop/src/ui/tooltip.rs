//! Tooltips for Lobby's controls. Each window holds one overlay in a [`RootPlugin`] so a tooltip
//! hangs from its control, rises in on cold open (after a 500 ms hover delay), and slides along a
//! row of neighbours within a 300 ms grace period instead of blinking out and in.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Bounds, Context, DispatchPhase, ElementId, Entity,
    GlobalElementId, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement, Pixels, Render, RenderOnce, Role, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, canvas, div, px,
};

use super::{
    motion::{Easing, Transition, reduced_motion},
    popover::{Align, POPUP_PRIORITY, Placement, Positioner},
    root::{Root, RootPlugin},
    style::{ElementExt as _, StyledExt as _},
    test_probe::TestSupportExt as _,
    theme::ActiveTheme as _,
};
use crate::scale::u;

const SHOW_DELAY: Duration = Duration::from_millis(500);
const GRACE_PERIOD: Duration = Duration::from_millis(300);
const ENTER: Duration = Duration::from_millis(150);
const SLIDE: Duration = Duration::from_millis(200);
const RISE: Pixels = px(4.); // px: vertical entrance travel
const SAME_ROW: Pixels = px(10.); // px: compared with measured bounds
const TOOLTIP_PRIORITY: usize = POPUP_PRIORITY + 10;

/// Registers the tooltip overlay for windows opened after it.
pub(crate) fn init(cx: &mut App) {
    Root::register_plugin::<TooltipHost>(cx, TooltipHost::new);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TooltipTransition {
    Enter {
        epoch: usize,
    },
    Switch {
        epoch: usize,
        previous: Bounds<Pixels>,
        current: Bounds<Pixels>,
    },
}

enum OverlayState {
    Hidden {
        last_hidden_at: Option<Instant>,
        last_anchor: Option<Bounds<Pixels>>,
    },
    Pending {
        generation: u64,
        _timer: Task<()>,
    },
    Visible {
        anchor: Bounds<Pixels>,
        view: AnyView,
        transition: TooltipTransition,
    },
}

/// Window-scoped tooltip overlay managing hover delay, neighbor grace-period handoffs, and
/// `beyond_window()` floating placement.
pub(crate) struct TooltipOverlay {
    show_delay: Duration,
    grace_period: Duration,
    epoch: usize,
    generation: u64,
    state: OverlayState,
}

impl TooltipOverlay {
    fn new() -> Self {
        Self {
            show_delay: SHOW_DELAY,
            grace_period: GRACE_PERIOD,
            epoch: 0,
            generation: 0,
            state: OverlayState::Hidden {
                last_hidden_at: None,
                last_anchor: None,
            },
        }
    }

    fn request_show(
        &mut self,
        anchor: Bounds<Pixels>,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = cx.background_executor().now();
        self.generation = self.generation.wrapping_add(1);

        let immediate_previous = match &self.state {
            OverlayState::Visible { anchor, .. } => Some(Some(*anchor)),
            OverlayState::Hidden {
                last_hidden_at: Some(hidden_at),
                last_anchor,
            } if now.saturating_duration_since(*hidden_at) <= self.grace_period => {
                Some(*last_anchor)
            }
            OverlayState::Hidden { .. } | OverlayState::Pending { .. } => None,
        };

        if let Some(previous) = immediate_previous {
            self.show_now(anchor, text, previous, cx);
            return;
        }

        if self.show_delay.is_zero() {
            self.show_now(anchor, text, None, cx);
            return;
        }

        let generation = self.generation;
        let delay = self.show_delay;
        let timer = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update_in(cx, |overlay, _, cx| {
                if overlay.generation == generation
                    && matches!(overlay.state, OverlayState::Pending { generation: g, .. } if g == generation)
                {
                    overlay.show_now(anchor, text, None, cx);
                }
            });
        });

        self.state = OverlayState::Pending {
            generation,
            _timer: timer,
        };
    }

    fn request_hide(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let now = cx.background_executor().now();
        let next = match &self.state {
            OverlayState::Visible { anchor, .. } => OverlayState::Hidden {
                last_hidden_at: Some(now),
                last_anchor: Some(*anchor),
            },
            OverlayState::Pending { .. } => OverlayState::Hidden {
                last_hidden_at: None,
                last_anchor: None,
            },
            OverlayState::Hidden { .. } => return,
        };
        self.state = next;
        cx.notify();
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let was_active = !matches!(
            self.state,
            OverlayState::Hidden {
                last_hidden_at: None,
                last_anchor: None,
            }
        );
        self.state = OverlayState::Hidden {
            last_hidden_at: None,
            last_anchor: None,
        };
        if was_active {
            cx.notify();
        }
    }

    fn show_now(
        &mut self,
        anchor: Bounds<Pixels>,
        text: SharedString,
        previous: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.epoch = self.epoch.wrapping_add(1);
        let transition = match previous {
            Some(prev) => TooltipTransition::Switch {
                epoch: self.epoch,
                previous: prev,
                current: anchor,
            },
            None => TooltipTransition::Enter { epoch: self.epoch },
        };
        let view = AnyView::from(cx.new(|_| TooltipText(text)));
        self.state = OverlayState::Visible {
            anchor,
            view,
            transition,
        };
        cx.notify();
    }
}

#[derive(IntoElement)]
struct TooltipReveal {
    id: ElementId,
    policy: Transition,
    slide_x: Option<(Pixels, Pixels)>,
    slide_y: Option<(Pixels, Pixels)>,
    fade: bool,
    child: AnyElement,
}

impl RenderOnce for TooltipReveal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let started = *window
            .use_keyed_state((self.id, "tooltip-reveal"), cx, |_, _| now)
            .read(cx);
        let progress = if reduced_motion(cx) {
            1.0
        } else {
            let elapsed = now.saturating_duration_since(started);
            if elapsed < self.policy.duration {
                window.request_animation_frame();
            }
            self.policy.sample(elapsed)
        };
        let mut wrapper = div().relative();
        if let Some((from, to)) = self.slide_x {
            wrapper = wrapper.left(from + (to - from) * progress);
        }
        if let Some((from, to)) = self.slide_y {
            wrapper = wrapper.top(from + (to - from) * progress);
        }
        if self.fade {
            wrapper = wrapper.opacity(progress.clamp(0.0, 1.0));
        }
        wrapper.child(self.child)
    }
}

impl Render for TooltipOverlay {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let OverlayState::Visible {
            anchor,
            view,
            transition,
        } = &self.state
        else {
            return div().into_any_element();
        };

        let el = div().child(view.clone()).into_any_element();
        let content = match *transition {
            TooltipTransition::Enter { epoch } => TooltipReveal {
                id: ("tooltip-enter", epoch).into(),
                policy: Transition::new(ENTER).easing(Easing::EaseOut),
                slide_x: None,
                slide_y: Some((RISE, Pixels::ZERO)),
                fade: true,
                child: el,
            }
            .into_any_element(),
            TooltipTransition::Switch {
                epoch,
                previous,
                current,
            } if (current.origin.y - previous.origin.y).abs() < SAME_ROW => TooltipReveal {
                id: ("tooltip-slide", epoch).into(),
                policy: Transition::new(SLIDE).easing(Easing::EaseInOut),
                slide_x: Some((previous.center().x - current.center().x, Pixels::ZERO)),
                slide_y: None,
                fade: false,
                child: el,
            }
            .into_any_element(),
            TooltipTransition::Switch { .. } => el,
        };

        Positioner::side(*anchor)
            .placement(Placement::Bottom)
            .align(Align::Center)
            .priority(TOOLTIP_PRIORITY)
            .child(content)
            .into_deferred(true)
            .into_any_element()
    }
}

pub(crate) struct TooltipHost {
    overlay: Entity<TooltipOverlay>,
    hovered: Option<(GlobalElementId, Weak<()>)>,
    pressed: Option<Bounds<Pixels>>,
}

impl TooltipHost {
    fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            overlay: cx.new(|_| TooltipOverlay::new()),
            hovered: None,
            pressed: None,
        }
    }

    fn of(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>()??.read(cx).plugin::<Self>()
    }

    /// A tooltip whose control left the window goes with it: the control never sees the pointer
    /// leave. Checked after the frame drops the state of the elements it no longer draws.
    fn drop_orphan(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, _)) = self.hovered.clone() else {
            return;
        };
        let host = cx.weak_entity();
        window.defer(cx, move |_, cx| {
            let _ = host.update(cx, |host, cx| {
                let orphaned = host
                    .hovered
                    .as_ref()
                    .is_some_and(|(hovered, alive)| *hovered == id && alive.upgrade().is_none());
                if orphaned {
                    host.hovered = None;
                    host.overlay.update(cx, |overlay, cx| overlay.hide(cx));
                }
            });
        });
    }

    /// Ends a press on the first move outside the pressed control. It listens on the window, as a
    /// control that a press removed or moved never reports the pointer leaving.
    fn press_listener(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let bounds = self.pressed?;
        let host = cx.weak_entity();
        Some(canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || bounds.contains(&event.position) {
                        return;
                    }
                    let _ = host.update(cx, |host, cx| {
                        if host.pressed == Some(bounds) {
                            host.pressed = None;
                            cx.notify();
                        }
                    });
                });
            },
        ))
    }
}

impl RootPlugin for TooltipHost {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_orphan(window, cx);
    }
}

impl Render for TooltipHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(self.overlay.clone())
            .children(self.press_listener(cx))
    }
}

#[derive(Default)]
struct Trigger {
    id: Option<GlobalElementId>,
    alive: Weak<()>,
    bounds: Bounds<Pixels>,
}

#[derive(Default)]
struct Alive(Rc<()>);

/// A window without the host draws no tooltip.
pub(crate) fn with_tooltip<E>(control: E, text: SharedString) -> E
where
    E: StatefulInteractiveElement + ParentElement,
{
    let trigger = Rc::new(RefCell::new(Trigger::default()));
    let seen = trigger.clone();
    let hovered = trigger.clone();
    control
        .on_prepaint(move |bounds, window, _| {
            let id = window.with_global_id("tooltip-trigger".into(), |id, _| id.clone());
            // Element state lives while the element is drawn, so this token dies with it.
            let alive = window.with_element_state(&id, |state: Option<Alive>, _| {
                let state = state.unwrap_or_default();
                (Rc::downgrade(&state.0), state)
            });
            *seen.borrow_mut() = Trigger {
                id: Some(id),
                alive,
                bounds,
            };
        })
        .on_hover(move |entered, window, cx| {
            let trigger = hovered.borrow();
            let (Some(id), Some(host)) = (trigger.id.clone(), TooltipHost::of(window, cx)) else {
                return;
            };
            let bounds = trigger.bounds;
            let alive = trigger.alive.clone();
            let overlay = host.update(cx, |host, _| {
                if *entered {
                    if host.pressed == Some(bounds) {
                        return None;
                    }
                    host.hovered = Some((id, alive));
                } else if host.hovered.as_ref().is_some_and(|(h, _)| *h == id) {
                    host.hovered = None;
                } else {
                    // Hover events run in reverse paint order: the next control may have taken
                    // the tooltip before this one hears that the pointer left.
                    return None;
                }
                Some(host.overlay.clone())
            });
            let Some(overlay) = overlay else {
                return;
            };
            let text = text.clone();
            overlay.update(cx, |overlay, cx| {
                if *entered {
                    overlay.request_show(bounds, text, window, cx);
                } else {
                    overlay.request_hide(cx);
                }
            });
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let Some(host) = TooltipHost::of(window, cx) else {
                return;
            };
            let bounds = trigger.borrow().bounds;
            host.update(cx, |host, cx| {
                host.pressed = Some(bounds);
                host.overlay.update(cx, |overlay, cx| overlay.hide(cx));
                cx.notify();
            });
        })
}

/// The tooltip of an element that is not one of Lobby's controls, for gpui's own `.tooltip(..)`:
/// the same view as the controls' tooltips, placed where gpui places it.
pub fn tooltip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    cx.new(|_| TooltipText(text.into())).into()
}

struct TooltipText(SharedString);

impl Render for TooltipText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // The outer box holds the margin, so the gap to the control is the same on every side.
        div().child(
            div()
                .id("tooltip-popup")
                .role(Role::Tooltip)
                .aria_label(self.0.clone())
                .h_flex()
                .font_family(theme.font_family.clone())
                .m_3()
                .py_0p5()
                .px_2()
                .gap_3()
                .justify_between()
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .border_1()
                .border_color(theme.border)
                .rounded(u(crate::scale::CONTROL_RADIUS))
                .shadow_md()
                .child(div().child(self.0.clone()))
                .test_support(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, Window, div, point, px, size};

    use super::*;
    use crate::ui::{
        test_probe::{Probe, TestWindowExt as _},
        theme::Theme,
    };

    struct OverlayFixture {
        overlay: Entity<TooltipOverlay>,
    }

    impl Render for OverlayFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.overlay.clone())
        }
    }

    #[gpui::test]
    fn tooltip_overlay_waits_for_show_delay_hands_off_within_grace_and_exposes_role(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let (view, mut visual, probe) = Probe::render(cx, |_, cx| OverlayFixture {
            overlay: cx.new(|_| TooltipOverlay::new()),
        });
        let overlay = view.read_with(&visual, |v, _| v.overlay.clone());
        assert!(probe.snapshot("tooltip-popup").is_none());

        let anchor_a = Bounds::new(point(px(40.), px(20.)), size(px(32.), px(32.)));
        let anchor_b = Bounds::new(point(px(80.), px(20.)), size(px(32.), px(32.)));

        visual.update(|window, cx| {
            overlay.update(cx, |ov, cx| {
                ov.request_show(anchor_a, "Mute".into(), window, cx);
            });
            window.render_frame(cx);
        });
        assert!(overlay.read_with(&visual, |ov, _| matches!(
            ov.state,
            OverlayState::Pending { .. }
        )));

        visual
            .executor()
            .advance_clock(SHOW_DELAY - Duration::from_millis(50));
        visual.run_until_parked();
        assert!(overlay.read_with(&visual, |ov, _| matches!(
            ov.state,
            OverlayState::Pending { .. }
        )));

        visual.executor().advance_clock(Duration::from_millis(60));
        visual.run_until_parked();
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("Tooltip", "Mute");

        // Hide and re-request within grace period: opens immediately with Switch transition.
        visual.update(|window, cx| {
            overlay.update(cx, |ov, cx| ov.request_hide(cx));
            window.render_frame(cx);
        });
        assert!(
            Probe::capture(&mut visual)
                .snapshot("tooltip-popup")
                .is_none()
        );

        visual.executor().advance_clock(Duration::from_millis(100));
        visual.update(|window, cx| {
            overlay.update(cx, |ov, cx| {
                ov.request_show(anchor_b, "Deafen".into(), window, cx);
            });
            window.render_frame(cx);
        });
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("Tooltip", "Deafen");
        assert!(matches!(
            overlay.read_with(&visual, |ov, _| match &ov.state {
                OverlayState::Visible { transition, .. } => Some(*transition),
                _ => None,
            }),
            Some(TooltipTransition::Switch { previous, current, .. })
                if previous == anchor_a && current == anchor_b
        ));

        // Immediate hide cancels grace period so the next hover waits full SHOW_DELAY again.
        visual.update(|window, cx| {
            overlay.update(cx, |ov, cx| ov.hide(cx));
            window.render_frame(cx);
        });
        visual.update(|window, cx| {
            overlay.update(cx, |ov, cx| {
                ov.request_show(anchor_a, "Mute".into(), window, cx);
            });
            window.render_frame(cx);
        });
        assert!(overlay.read_with(&visual, |ov, _| matches!(
            ov.state,
            OverlayState::Pending { .. }
        )));
    }
}
