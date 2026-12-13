//! Lobby's segmented radio switch: single roving tab stop, arrow/Home/End/Space/Enter keyboard
//! navigation, AccessKit `Role::RadioGroup` / `Role::RadioButton`, and one connected silhouette
//! with shared dividers and concentric end corners.
//!
//! ```ignore
//! RadioSwitch::new("input-mode", current)
//!     .accessibility_label("Input mode")
//!     .option("input-mode-voice", "Voice activity", InputMode::VoiceActivity)
//!     .option("input-mode-ptt", "Push to talk", InputMode::PushToTalk)
//!     .on_change(|mode, window, cx| ..)
//! ```

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Refineable as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window, accesskit::Toggled, div,
    prelude::FluentBuilder as _,
};

use super::{
    BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, PAGE_CONTROL_H, PRESSABLE, contrast, focus,
    focus_visible, nested_radius,
    style::GlobalState,
    test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
    theme::ActiveTheme as _,
};
use crate::scale::{CONTROL_RADIUS, u};

const OPTION_PAD_X: f32 = 12.;
const INNER_RADIUS: f32 = nested_radius(CONTROL_RADIUS, BORDER);

type Change<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

struct RadioOption<T> {
    id: ElementId,
    label: SharedString,
    value: T,
}

#[derive(IntoElement)]
pub struct RadioSwitch<T: PartialEq + Clone + 'static> {
    id: ElementId,
    style: StyleRefinement,
    options: Vec<RadioOption<T>>,
    selected: T,
    accessibility_label: Option<SharedString>,
    on_change: Option<Change<T>>,
}

impl<T: PartialEq + Clone + 'static> RadioSwitch<T> {
    pub fn new(id: impl Into<ElementId>, selected: T) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            options: Vec::new(),
            selected,
            accessibility_label: None,
            on_change: None,
        }
    }

    pub fn option(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        value: T,
    ) -> Self {
        self.options.push(RadioOption {
            id: id.into(),
            label: label.into(),
            value,
        });
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn on_change(mut self, handler: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: PartialEq + Clone + 'static> Styled for RadioSwitch<T> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<T: PartialEq + Clone + 'static> RenderOnce for RadioSwitch<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let track_bg = theme.muted;
        let selected_bg = theme.primary;
        let selected_fg = theme.primary_foreground;
        let unselected_fg = theme.muted_foreground;
        let hover_bg = theme.foreground.opacity(0.06);
        let hover_fg = theme.foreground;
        let clear = theme.transparent;
        let edge = contrast::colours(cx).field_edge;

        let len = self.options.len();
        let selected_ix = self
            .options
            .iter()
            .position(|opt| opt.value == self.selected);
        let handles: Rc<Vec<FocusHandle>> = Rc::new(
            self.options
                .iter()
                .enumerate()
                .map(|(ix, opt)| {
                    let is_tab_stop = selected_ix.map_or(ix == 0, |sel| sel == ix);
                    focus_visible::keyed_focus_handle(opt.id.clone(), is_tab_stop, window, cx)
                })
                .collect(),
        );
        let values: Rc<Vec<T>> =
            Rc::new(self.options.iter().map(|opt| opt.value.clone()).collect());

        let mut children: Vec<AnyElement> = Vec::with_capacity(len.saturating_mul(2));
        for (ix, opt) in self.options.into_iter().enumerate() {
            if ix > 0 {
                children.push(
                    div()
                        .w_px()
                        .h_full()
                        .flex_shrink_0()
                        .bg(edge)
                        .into_any_element(),
                );
            }
            let checked = selected_ix == Some(ix);
            let first = ix == 0;
            let last = ix + 1 == len;
            let handle = handles[ix].clone();
            let focused = focus_visible::is_handle_focus_visible(&handle, window, cx);
            let selector = opt.id.to_string();
            let value = opt.value;
            let on_click_change = self.on_change.clone();
            let on_key_change = self.on_change.clone();
            let nav_handles = Rc::clone(&handles);
            let nav_values = Rc::clone(&values);

            let mut radio = div()
                .id(opt.id)
                .role(Role::RadioButton)
                .aria_label(opt.label.clone())
                .aria_toggled(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .track_focus(&handle)
                .key_context(PRESSABLE)
                .debug_selector(move || selector.clone())
                .relative()
                .h_full()
                .min_w_0()
                .px(u(OPTION_PAD_X))
                .flex()
                .items_center()
                .justify_center()
                .cursor_default()
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .font_weight(FontWeight::MEDIUM)
                .when(first, |r| {
                    r.rounded_tl(u(INNER_RADIUS)).rounded_bl(u(INNER_RADIUS))
                })
                .when(last, |r| {
                    r.rounded_tr(u(INNER_RADIUS)).rounded_br(u(INNER_RADIUS))
                })
                .when(checked, |r| r.bg(selected_bg).text_color(selected_fg))
                .when(!checked, |r| {
                    r.bg(clear)
                        .text_color(unselected_fg)
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                })
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    GlobalState::suppress_text_selection(cx);
                })
                .on_click(move |_, window, cx| {
                    if !checked && let Some(on_change) = &on_click_change {
                        on_change(value.clone(), window, cx);
                    }
                })
                .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    let mods = ev.keystroke.modifiers;
                    if mods.control || mods.alt || mods.platform || len == 0 {
                        return;
                    }
                    let next = match ev.keystroke.key.as_str() {
                        "right" | "down" => Some((ix + 1) % len),
                        "left" | "up" => Some((ix + len - 1) % len),
                        "home" => Some(0),
                        "end" => Some(len - 1),
                        "space" | "enter" => {
                            if !checked && let Some(on_change) = &on_key_change {
                                on_change(nav_values[ix].clone(), window, cx);
                            }
                            cx.stop_propagation();
                            return;
                        }
                        _ => None,
                    };
                    if let Some(target) = next {
                        window.focus(&nav_handles[target], cx);
                        if target != ix
                            && let Some(on_change) = &on_key_change
                        {
                            on_change(nav_values[target].clone(), window, cx);
                        }
                        cx.stop_propagation();
                    }
                });

            let ring = focused.then(|| focus::ring(radio.style(), window, cx));
            radio = radio
                .child(div().min_w_0().truncate().child(opt.label))
                .children(ring);
            children.push(radio.test_support().test_focus(&handle).into_any_element());
        }

        let mut group = div()
            .id(self.id)
            .role(Role::RadioGroup)
            .when_some(self.accessibility_label, |g, label| g.aria_label(label))
            .max_w_full()
            .h(u(PAGE_CONTROL_H))
            .flex()
            .items_center()
            .bg(track_bg)
            .border_1()
            .border_color(edge)
            .rounded(u(CONTROL_RADIUS));
        group.style().refine(&self.style);
        group.children(children).test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, Window, div, px};

    use super::*;
    use crate::ui::{
        self,
        test_probe::{Probe, TestWindowExt as _},
    };

    struct SwitchFixture {
        selected: usize,
    }

    impl Render for SwitchFixture {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let weak = cx.weak_entity();
            div().size_full().p(px(16.)).child(
                RadioSwitch::new("input-mode", self.selected)
                    .accessibility_label("Input mode")
                    .option("mode-voice", "Voice activity", 0)
                    .option("mode-ptt", "Push to talk", 1)
                    .option("mode-off", "Muted", 2)
                    .on_change(move |val, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.selected = val;
                            cx.notify();
                        });
                    }),
            )
        }
    }

    #[gpui::test]
    fn radio_switch_supports_arrow_keys_wraparound_and_a11y(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let (view, mut visual, probe) = Probe::render(cx, |_, _| SwitchFixture { selected: 0 });
        probe.assert_role_label("RadioGroup", "Input mode");
        probe.assert_role_label("RadioButton", "Voice activity");
        probe.assert_role_label("RadioButton", "Push to talk");

        // Tab lands on the checked option (single roving tab stop), Right wraps around.
        visual.update(|window, cx| {
            window.focus_next(cx);
            window.render_frame(cx);
            window.press("right", cx);
        });
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 1);

        visual.update(|window, cx| window.press("end", cx));
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 2);

        visual.update(|window, cx| window.press("right", cx));
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 0);

        visual.update(|window, cx| window.press("left", cx));
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 2);

        // Clicking an option selects it.
        visual.update(|window, cx| window.click("mode-ptt", cx));
        assert_eq!(view.read_with(&visual, |v, _| v.selected), 1);
    }
}
