//! Lobby's segmented radio switch. `base::RadioGroup` and `base::Radio` own the single tab stop,
//! arrow-key navigation, Space activation and radio-group accessibility; this draws one connected
//! silhouette with shared dividers and concentric end corners.
//!
//! ```ignore
//! RadioSwitch::new("input-mode", current)
//!     .accessibility_label("Input mode")
//!     .option("input-mode-voice", "Voice activity", InputMode::VoiceActivity)
//!     .option("input-mode-ptt", "Push to talk", InputMode::PushToTalk)
//!     .on_change(|mode, window, cx| ..)
//! ```

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Axis, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Refineable as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Window,
    base::{self, GlobalState},
    div,
    prelude::FluentBuilder as _,
};

use super::{
    BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, PAGE_CONTROL_H, PRESSABLE, contrast, focus,
    nested_radius,
};
use crate::{
    kit::ActiveTheme as _,
    scale::{CONTROL_RADIUS, u},
};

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
            let checked = opt.value == self.selected;
            let first = ix == 0;
            let last = ix + 1 == len;
            let handle = window
                .use_keyed_state(opt.id.clone(), cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone();
            let focused = handle.is_focused(window);
            let selector = opt.id.to_string();
            let value = opt.value;
            let on_change = self.on_change.clone();

            let mut radio = base::Radio::new(opt.id)
                .checked(checked)
                .set_position(ix + 1, len)
                .accessibility_label(opt.label.clone())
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
                .when(first, |r| {
                    r.rounded_tl(u(INNER_RADIUS)).rounded_bl(u(INNER_RADIUS))
                })
                .when(last, |r| {
                    r.rounded_tr(u(INNER_RADIUS)).rounded_br(u(INNER_RADIUS))
                })
                .when(checked, |r| {
                    r.bg(selected_bg)
                        .text_color(selected_fg)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!checked, |r| {
                    r.bg(clear)
                        .text_color(unselected_fg)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                })
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    GlobalState::suppress_text_selection(cx);
                })
                .when_some(on_change, |r, on_change| {
                    r.on_change(move |is_checked, _, window, cx| {
                        if is_checked {
                            on_change(value.clone(), window, cx);
                        }
                    })
                });
            let ring = focused.then(|| focus::ring(radio.style(), window, cx));
            radio = radio
                .child(div().min_w_0().truncate().child(opt.label))
                .children(ring);
            children.push(radio.into_any_element());
        }

        let mut group = base::RadioGroup::new(self.id)
            .axis(Axis::Horizontal)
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
        group.children(children)
    }
}
