//! Self-owned tooltip overlay state machine, hover delay, neighbor grace period, and effect
//! transitions built directly on `gpui` and `crate::ui::motion_core`.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, ElementId, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Refineable as _, Render, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Task, Window, div,
    prelude::FluentBuilder as _,
};

use crate::ui::{
    motion_core::{Easing, Transition, reduced_motion},
    popover::{Align, POPUP_PRIORITY, Placement, Positioner},
    test_probe::TestSupportExt as _,
};

/// Default delay before a cold tooltip appears on hover.
pub const DEFAULT_SHOW_DELAY: Duration = Duration::from_millis(500);
/// Default window after hiding in which hovering a neighboring control opens immediately.
pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_millis(300);
/// Priority for tooltips so they paint above popovers and menus.
const TOOLTIP_PRIORITY: usize = POPUP_PRIORITY + 10;

/// Timing policy shared by [`TooltipOverlay`] instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooltipDefaults {
    pub show_delay: Duration,
    pub grace_period: Duration,
}

impl Default for TooltipDefaults {
    fn default() -> Self {
        Self {
            show_delay: DEFAULT_SHOW_DELAY,
            grace_period: DEFAULT_GRACE_PERIOD,
        }
    }
}

impl TooltipDefaults {
    pub const fn new(show_delay: Duration, grace_period: Duration) -> Self {
        Self {
            show_delay,
            grace_period,
        }
    }

    pub const fn show_delay(mut self, delay: Duration) -> Self {
        self.show_delay = delay;
        self
    }

    pub const fn grace_period(mut self, grace: Duration) -> Self {
        self.grace_period = grace;
        self
    }
}

/// Accessible tooltip container exposing AccessKit `Role::Tooltip`.
#[derive(IntoElement)]
pub struct Tooltip {
    id: ElementId,
    aria_label: Option<SharedString>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl Tooltip {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            aria_label: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }
}

impl Styled for Tooltip {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for Tooltip {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Tooltip {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut el = div()
            .id(self.id)
            .role(Role::Tooltip)
            .when_some(self.aria_label, |el, label| el.aria_label(label))
            .children(self.children);
        el.style().refine(&self.style);
        el.test_support()
    }
}

type TooltipViewBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyView>;
type TooltipRenderer = Rc<dyn Fn(AnyView, TooltipTransition, &mut Window, &mut App) -> AnyElement>;

/// Request describing where and how to construct a tooltip view.
#[derive(Clone)]
pub struct TooltipRequest {
    pub anchor: Bounds<Pixels>,
    pub placement: Placement,
    pub offset: Pixels,
    build: TooltipViewBuilder,
}

impl TooltipRequest {
    pub fn new(
        anchor: Bounds<Pixels>,
        build: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
    ) -> Self {
        Self {
            anchor,
            placement: Placement::Bottom,
            offset: Pixels::ZERO,
            build: Rc::new(build),
        }
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn offset(mut self, offset: Pixels) -> Self {
        self.offset = offset;
        self
    }
}

/// Transition metadata handed to [`TooltipOverlay::render_with`] so tooltips can rise in on cold
/// open and slide horizontally between neighboring toolbar buttons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TooltipTransition {
    Enter {
        epoch: usize,
    },
    Switch {
        epoch: usize,
        previous: Bounds<Pixels>,
        current: Bounds<Pixels>,
    },
}

/// Timed slide/fade effect driven by `crate::ui::motion_core` and keyed by transition epoch.
#[derive(Clone, Debug)]
pub struct EffectTransition {
    transition: Transition,
    slide_x: Option<(Pixels, Pixels)>,
    slide_y: Option<(Pixels, Pixels)>,
    fade: Option<(f32, f32)>,
}

impl EffectTransition {
    pub fn new(duration: Duration) -> Self {
        Self {
            transition: Transition::new(duration),
            slide_x: None,
            slide_y: None,
            fade: None,
        }
    }

    pub fn easing(mut self, easing: Easing) -> Self {
        self.transition = self.transition.easing(easing);
        self
    }

    pub fn ease(mut self, f: impl Fn(f32) -> f32 + 'static) -> Self {
        self.transition = self.transition.ease(f);
        self
    }

    pub fn slide_x(mut self, from: Pixels, to: Pixels) -> Self {
        self.slide_x = Some((from, to));
        self
    }

    pub fn slide_y(mut self, from: Pixels, to: Pixels) -> Self {
        self.slide_y = Some((from, to));
        self
    }

    pub fn fade(mut self, from: f32, to: f32) -> Self {
        self.fade = Some((from, to));
        self
    }

    /// Applies this effect to `element`, starting once when `id` first appears.
    pub fn apply(
        self,
        element: impl IntoElement,
        id: impl Into<ElementId>,
    ) -> EffectTransitionElement {
        EffectTransitionElement {
            id: id.into(),
            effect: self,
            child: element.into_any_element(),
        }
    }
}

/// Element produced by [`EffectTransition::apply`].
#[derive(IntoElement)]
pub struct EffectTransitionElement {
    id: ElementId,
    effect: EffectTransition,
    child: AnyElement,
}

impl RenderOnce for EffectTransitionElement {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let started = *window
            .use_keyed_state((self.id, "effect-start"), cx, |_, _| now)
            .read(cx);

        let progress = if reduced_motion(cx) {
            1.0
        } else {
            let elapsed = now.saturating_duration_since(started);
            let sample = self.effect.transition.sample(elapsed);
            if elapsed < self.effect.transition.duration {
                window.request_animation_frame();
            }
            sample
        };

        let mut wrapper = div().relative();
        if let Some((from, to)) = self.effect.slide_x {
            let dx = from + (to - from) * progress;
            wrapper = wrapper.left(dx);
        }
        if let Some((from, to)) = self.effect.slide_y {
            let dy = from + (to - from) * progress;
            wrapper = wrapper.top(dy);
        }
        if let Some((from, to)) = self.effect.fade {
            let alpha = (from + (to - from) * progress).clamp(0.0, 1.0);
            wrapper = wrapper.opacity(alpha);
        }
        wrapper.child(self.child)
    }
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
        placement: Placement,
        offset: Pixels,
        view: AnyView,
        transition: TooltipTransition,
    },
}

/// Window-scoped tooltip overlay managing hover delay, neighbor grace-period handoffs, and
/// `beyond_window()` floating placement.
pub struct TooltipOverlay {
    defaults: TooltipDefaults,
    beyond_window: bool,
    epoch: usize,
    generation: u64,
    state: OverlayState,
    renderer: Option<TooltipRenderer>,
}

impl Default for TooltipOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl TooltipOverlay {
    pub fn new() -> Self {
        Self::with_defaults(TooltipDefaults::default())
    }

    pub fn with_defaults(defaults: TooltipDefaults) -> Self {
        Self {
            defaults,
            beyond_window: true,
            epoch: 0,
            generation: 0,
            state: OverlayState::Hidden {
                last_hidden_at: None,
                last_anchor: None,
            },
            renderer: None,
        }
    }

    pub fn defaults(mut self, defaults: TooltipDefaults) -> Self {
        self.defaults = defaults;
        self
    }

    pub fn beyond_window(mut self, beyond_window: bool) -> Self {
        self.beyond_window = beyond_window;
        self
    }

    /// Customizes how a visible tooltip view is wrapped and animated for its [`TooltipTransition`].
    pub fn render_with(
        mut self,
        renderer: impl Fn(AnyView, TooltipTransition, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.renderer = Some(Rc::new(renderer));
        self
    }

    pub fn is_visible(&self) -> bool {
        matches!(self.state, OverlayState::Visible { .. })
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.state, OverlayState::Pending { .. })
    }

    pub fn active_anchor(&self) -> Option<Bounds<Pixels>> {
        match &self.state {
            OverlayState::Visible { anchor, .. } => Some(*anchor),
            _ => None,
        }
    }

    pub fn last_transition(&self) -> Option<TooltipTransition> {
        match &self.state {
            OverlayState::Visible { transition, .. } => Some(*transition),
            _ => None,
        }
    }

    /// Requests showing `request`: opens immediately if another tooltip is already visible or
    /// within the neighbor grace period, otherwise waits [`TooltipDefaults::show_delay`].
    pub fn request_show(
        &mut self,
        request: TooltipRequest,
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
            } if now.saturating_duration_since(*hidden_at) <= self.defaults.grace_period => {
                Some(*last_anchor)
            }
            OverlayState::Hidden { .. } | OverlayState::Pending { .. } => None,
        };

        if let Some(previous) = immediate_previous {
            self.show_now(request, previous, window, cx);
            return;
        }

        if self.defaults.show_delay.is_zero() {
            self.show_now(request, None, window, cx);
            return;
        }

        let generation = self.generation;
        let delay = self.defaults.show_delay;
        let timer = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update_in(cx, |overlay, window, cx| {
                if overlay.generation == generation
                    && matches!(overlay.state, OverlayState::Pending { generation: g, .. } if g == generation)
                {
                    overlay.show_now(request, None, window, cx);
                }
            });
        });

        self.state = OverlayState::Pending {
            generation,
            _timer: timer,
        };
    }

    /// Hides the active tooltip while opening the neighbor grace period so adjacent controls can
    /// hand off immediately without waiting for `show_delay`.
    pub fn request_hide(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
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

    /// Immediately hides any visible or pending tooltip and ends the grace period (for pointer
    /// clicks or orphaned controls leaving the window).
    pub fn hide(&mut self, cx: &mut Context<Self>) {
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
        request: TooltipRequest,
        previous: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.epoch = self.epoch.wrapping_add(1);
        let transition = match previous {
            Some(prev) => TooltipTransition::Switch {
                epoch: self.epoch,
                previous: prev,
                current: request.anchor,
            },
            None => TooltipTransition::Enter { epoch: self.epoch },
        };
        let view = (request.build)(window, cx);
        self.state = OverlayState::Visible {
            anchor: request.anchor,
            placement: request.placement,
            offset: request.offset,
            view,
            transition,
        };
        cx.notify();
    }
}

impl Render for TooltipOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let OverlayState::Visible {
            anchor,
            placement,
            offset,
            view,
            transition,
        } = &self.state
        else {
            return div().into_any_element();
        };

        let content = match &self.renderer {
            Some(render) => render(view.clone(), *transition, window, cx),
            None => div().child(view.clone()).into_any_element(),
        };

        Positioner::side(*anchor)
            .placement(*placement)
            .align(Align::Center)
            .offset(*offset)
            .priority(TOOLTIP_PRIORITY)
            .child(content)
            .into_deferred(self.beyond_window)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Context, Render, TestAppContext, Window, div, point, px, size};

    use super::*;
    use crate::ui::{
        motion_core::{ease_in_out_cubic, ease_out_cubic},
        test_probe::{Probe, TestWindowExt as _},
        theme::Theme,
    };

    struct SampleTooltip(SharedString);

    impl Render for SampleTooltip {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            Tooltip::new("sample-tip")
                .aria_label(self.0.clone())
                .px_2()
                .py_1()
                .child(self.0.clone())
        }
    }

    struct OverlayFixture {
        overlay: gpui::Entity<TooltipOverlay>,
    }

    impl Render for OverlayFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.overlay.clone())
        }
    }

    fn req(bounds: Bounds<Pixels>, label: &'static str) -> TooltipRequest {
        TooltipRequest::new(bounds, move |_, cx| {
            AnyView::from(cx.new(|_| SampleTooltip(SharedString::new_static(label))))
        })
    }

    #[gpui::test]
    fn tooltip_overlay_delays_cold_show_hands_off_in_grace_and_hides_on_orphan(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let defaults = TooltipDefaults::new(Duration::from_millis(400), Duration::from_millis(250));

        let (view, mut visual, _) = Probe::render(cx, move |_, cx| {
            let overlay = cx.new(|_| {
                TooltipOverlay::with_defaults(defaults).render_with(|view, transition, _, _| {
                    let el = div().child(view);
                    match transition {
                        TooltipTransition::Enter { epoch } => {
                            EffectTransition::new(Duration::from_millis(150))
                                .ease(ease_out_cubic)
                                .slide_y(px(4.), Pixels::ZERO)
                                .fade(0., 1.)
                                .apply(el, ("tip-enter", epoch))
                                .into_any_element()
                        }
                        TooltipTransition::Switch {
                            epoch,
                            previous,
                            current,
                        } => EffectTransition::new(Duration::from_millis(200))
                            .ease(ease_in_out_cubic)
                            .slide_x(previous.center().x - current.center().x, Pixels::ZERO)
                            .apply(el, ("tip-slide", epoch))
                            .into_any_element(),
                    }
                })
            });
            OverlayFixture { overlay }
        });

        let overlay = view.read_with(&visual, |v, _| v.overlay.clone());
        let btn_a = Bounds::new(point(px(20.), px(20.)), size(px(32.), px(28.)));
        let btn_b = Bounds::new(point(px(60.), px(20.)), size(px(32.), px(28.)));
        let btn_c = Bounds::new(point(px(100.), px(20.)), size(px(32.), px(28.)));

        // Cold hover starts Pending and does not show before show_delay elapses.
        visual.update(|window, cx| {
            overlay.update(cx, |o, cx| o.request_show(req(btn_a, "Mute"), window, cx));
        });
        assert!(overlay.read_with(&visual, |o, _| o.is_pending()));
        assert!(!overlay.read_with(&visual, |o, _| o.is_visible()));

        visual.executor().advance_clock(Duration::from_millis(200));
        assert!(!overlay.read_with(&visual, |o, _| o.is_visible()));

        // Completing show_delay displays the tooltip with Enter transition and Role::Tooltip.
        visual.executor().advance_clock(Duration::from_millis(200));
        assert!(overlay.read_with(&visual, |o, _| o.is_visible()));
        assert_eq!(
            overlay.read_with(&visual, |o, _| o.last_transition()),
            Some(TooltipTransition::Enter { epoch: 1 })
        );
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("Tooltip", "Mute");

        // Leaving button A opens the grace window; hovering button B within 250ms hands off
        // immediately with a Switch transition (no delay).
        visual.update(|window, cx| {
            overlay.update(cx, |o, cx| o.request_hide(window, cx));
        });
        assert!(!overlay.read_with(&visual, |o, _| o.is_visible()));

        visual.executor().advance_clock(Duration::from_millis(100));
        visual.update(|window, cx| {
            overlay.update(cx, |o, cx| o.request_show(req(btn_b, "Deafen"), window, cx));
        });
        assert!(overlay.read_with(&visual, |o, _| o.is_visible()));
        assert_eq!(
            overlay.read_with(&visual, |o, _| o.last_transition()),
            Some(TooltipTransition::Switch {
                epoch: 2,
                previous: btn_a,
                current: btn_b,
            })
        );
        let probe = Probe::capture(&mut visual);
        probe.assert_role_label("Tooltip", "Deafen");

        // Immediate hide (as on orphan unmount or click) dismisses the tooltip and ends the grace
        // window, so hovering button C right afterward waits for show_delay again.
        visual.update(|window, cx| {
            overlay.update(cx, |o, cx| o.hide(cx));
            window.render_frame(cx);
        });
        assert!(!overlay.read_with(&visual, |o, _| o.is_visible()));
        let probe = Probe::capture(&mut visual);
        assert!(probe.by_role("Tooltip").is_empty());

        visual.update(|window, cx| {
            overlay.update(cx, |o, cx| {
                o.request_show(req(btn_c, "Settings"), window, cx)
            });
        });
        assert!(overlay.read_with(&visual, |o, _| o.is_pending()));
        assert!(!overlay.read_with(&visual, |o, _| o.is_visible()));
    }
}
