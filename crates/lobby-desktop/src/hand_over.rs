//! The owner's Leave dialog: the Lobby's other Members, one to pick as the next owner. The pick is
//! the dialog's; the hand-over and the Leave are one Intent the Session runs.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, ElementId, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, RenderOnce, Role,
    SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window,
    accesskit::Toggled, div, prelude::FluentBuilder as _, svg,
};
use lobby_client::{LobbyState, copy};
use lobby_protocol::UserId;

use crate::components::{Avatar, AvatarSize, ROW_HEIGHT};
use crate::scale::u;
use crate::ui::{
    self, ActiveTheme as _, DialogFooter, IconName, TestSupportExt as _,
    motion::{Spring, spring},
};

const HEIR_ROW_H: f32 = ROW_HEIGHT;
const RADIO: f32 = 16.;
const TICK: f32 = 12.;

pub struct HandOverView {
    heirs: Vec<(UserId, SharedString)>,
    picked: Option<usize>,
    focus: Vec<FocusHandle>,
}

type KeyHandler = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct HeirRadio {
    id: ElementId,
    checked: bool,
    focus: FocusHandle,
    name: SharedString,
    on_pick: ui::ClickHandler,
    on_key: KeyHandler,
}

impl RenderOnce for HeirRadio {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (primary, input, ring_color) = (
            theme.primary,
            ui::contrast::colours(cx).field_edge,
            theme.ring,
        );
        let (tick_ink, rest_fill) = (theme.primary_foreground, theme.input_background());
        let round = theme.radius_full();
        let spring_control = Spring::from_response(theme.motion.spring_control.duration);
        let tick = spring(
            (self.id.clone(), "tick"),
            if self.checked { 1. } else { 0. },
            spring_control,
            window,
            cx,
        );
        let focused = self.focus.is_focused(window);
        let on_pick = self.on_pick;
        let on_key = self.on_key;
        let circle = div()
            .relative()
            .size(u(RADIO))
            .flex_shrink_0()
            .rounded(round)
            .border_1()
            .border_color(if self.checked { primary } else { input })
            .bg(if self.checked { primary } else { rest_fill })
            .child(
                svg()
                    .absolute()
                    .top_px()
                    .left_px()
                    .size(u(TICK))
                    .text_color(tick_ink)
                    .when(tick > 0., |tick_mark| {
                        tick_mark.path(IconName::Check.path()).opacity(tick)
                    }),
            );
        let circle = if focused {
            let shape = StyleRefinement::default().border_1().rounded(round);
            circle
                .border_color(ring_color)
                .child(ui::focus_ring(&shape, window, cx))
        } else {
            circle
        };
        div()
            .id(self.id)
            .role(Role::RadioButton)
            .aria_label(self.name)
            .aria_toggled(if self.checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |ev, window, cx| on_pick(ev, window, cx))
            .on_key_down(move |ev, window, cx| on_key(ev, window, cx))
            .child(circle)
    }
}

impl HandOverView {
    /// Every other Member of `state`, by name.
    pub fn new(state: &LobbyState) -> Self {
        let mut heirs: Vec<(UserId, SharedString)> = state
            .members
            .values()
            .filter(|m| state.me.as_ref() != Some(&m.id))
            .map(|m| (m.id.clone(), m.username.to_string().into()))
            .collect();
        heirs.sort_by_key(|(_, name)| name.to_lowercase());
        Self {
            heirs,
            picked: None,
            focus: Vec::new(),
        }
    }

    /// Focuses the first heir radio so arrow keys work as soon as the dialog opens.
    pub fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus
            .resize_with(self.heirs.len(), || cx.focus_handle());
        if let Some(first) = self.focus.first() {
            window.focus(first, cx);
        }
    }

    pub fn heir(&self) -> Option<UserId> {
        self.picked.map(|ix| self.heirs[ix].0.clone())
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.picked = Some(ix);
        cx.notify();
    }

    fn handle_radio_key(
        &mut self,
        ix: usize,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = ev.keystroke.modifiers;
        let len = self.heirs.len();
        if mods.control || mods.alt || mods.platform || len == 0 {
            return;
        }
        let next = match ev.keystroke.key.as_str() {
            "down" | "right" => Some((ix + 1) % len),
            "up" | "left" => Some((ix + len - 1) % len),
            "home" => Some(0),
            "end" => Some(len - 1),
            "space" => {
                self.pick(ix, cx);
                cx.stop_propagation();
                return;
            }
            _ => None,
        };
        if let Some(target) = next {
            self.pick(target, cx);
            if let Some(handle) = self.focus.get(target) {
                window.focus(handle, cx);
            }
            cx.stop_propagation();
        }
    }

    /// Cancel, and the Leave that waits for a pick and names it.
    pub fn footer(
        this: &Entity<Self>,
        cancel: impl Fn(&mut Window, &mut App) + 'static,
        leave: impl Fn(UserId, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> DialogFooter {
        let view = this.read(cx);
        let name = view.picked.map(|ix| view.heirs[ix].1.to_string());
        let heir = view.heir();
        DialogFooter::new()
            .child(
                ui::Button::new("hand-over-cancel")
                    .debug_selector(|| "hand-over-cancel".into())
                    .size(ui::Size::Page)
                    .label("Cancel")
                    .on_click(move |_, window, cx| cancel(window, cx)),
            )
            .child(
                ui::Button::new("hand-over-leave")
                    .debug_selector(|| "hand-over-leave".into())
                    .variant(ui::Variant::Destructive)
                    .size(ui::Size::Page)
                    .label(copy::hand_over_and_leave(name.as_deref()))
                    .disabled(heir.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(heir) = heir.clone() {
                            leave(heir, window, cx);
                        }
                    }),
            )
    }
}

impl Render for HandOverView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.secondary_hover);
        let detail = if self.heirs.is_empty() {
            copy::ONLY_MEMBER
        } else {
            copy::HAND_OVER_DETAIL
        };
        let count = self.heirs.len();
        self.focus.resize_with(count, || cx.focus_handle());
        let active_stop = self.picked.unwrap_or(0);
        for (ix, handle) in self.focus.iter_mut().enumerate() {
            *handle = handle.clone().tab_stop(ix == active_stop);
        }
        let rows = self.heirs.iter().enumerate().map(|(ix, (_, name))| {
            let picked = self.picked == Some(ix);
            let (name, label) = (name.clone(), name.clone());
            div()
                .id(SharedString::from(format!("heir-{name}")))
                .h(u(HEIR_ROW_H))
                .px_2()
                .rounded(u(crate::scale::CONTROL_RADIUS))
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |v, _, _, cx| v.pick(ix, cx)))
                .child(Avatar::member(name.clone()).size(AvatarSize::Row))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .child(HeirRadio {
                    id: ("heir-radio", ix).into(),
                    checked: picked,
                    focus: self.focus[ix].clone(),
                    name: label,
                    on_pick: Rc::new(cx.listener(move |v, _: &ClickEvent, _, cx| v.pick(ix, cx))),
                    on_key: Rc::new(cx.listener(move |v, ev: &KeyDownEvent, window, cx| {
                        v.handle_radio_key(ix, ev, window, cx);
                    })),
                })
                .test_support()
        });
        div()
            .id("hand-over")
            .debug_selector(|| "hand-over".into())
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(detail))
            .child(
                div()
                    .id("heirs")
                    .role(Role::RadioGroup)
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(rows),
            )
            .test_support()
    }
}
