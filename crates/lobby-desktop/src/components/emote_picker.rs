//! Compact Slack/Discord-style emote & reaction picker popover: anchored near the composer's
//! emote button (insert `:name:` into the draft) or near a Message's react button (toggle a
//! Unicode or 7TV reaction). Includes a compact `+` action to add emotes from 7TV.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    base::input::{InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
};
use lobby_protocol::{Emote, MessageId, seventv_reaction};

use super::{
    BAR_CONTROL_H, ICON_SM,
    emote_images::{EmoteImages, EmoteSlot, emote_box, synced_emote_img},
};
use crate::{
    kit::ActiveTheme as _,
    scale::{CONTROL_RADIUS, u},
    session_entity::SessionEntity,
    ui::{self, Icon},
};

pub const PICKER_WIDTH: f32 = 260.;
pub const PICKER_PAD: f32 = 10.;
pub const PICKER_RADIUS: f32 = ui::overlay_radius(ui::BORDER + PICKER_PAD);
const GRID_MAX_H: f32 = 220.;
const TILE_H: f32 = 42.;
const TILE_MIN_W: f32 = 42.;
const EMOTE_H: f32 = 28.;

const QUICK_UNICODE: &[&str] = &["👍", "❤️", "😂", "🔥", "🎉", "👀", "😮", "😢"];

pub type OnInsertEmote = Rc<dyn Fn(Emote, &mut Window, &mut App)>;
pub type OnReactEmote = Rc<dyn Fn(MessageId, String, bool, &mut Window, &mut App)>;

/// What picking an item does.
pub enum EmotePickAction {
    /// Insert `:EmoteName: ` into the composer.
    Insert(OnInsertEmote),
    /// Toggle a Unicode or 7TV reaction on `message_id`.
    React {
        message_id: MessageId,
        reacted: HashSet<String>,
        on_react: OnReactEmote,
    },
}

pub enum EmotePickerEvent {
    Close,
    Manage,
}

pub struct EmotePickerView {
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    filter: Entity<InputState>,
    action: EmotePickAction,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EmotePickerEvent> for EmotePickerView {}

impl EmotePickerView {
    pub fn new(
        session: Entity<SessionEntity>,
        emotes: Entity<EmoteImages>,
        action: EmotePickAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        let subscriptions = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.observe(&emotes, |_, _, cx| cx.notify()),
            cx.subscribe_in(&filter, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        filter.update(cx, |f, cx| f.focus(window, cx));
        Self {
            session,
            emotes,
            filter,
            action,
            _subscriptions: subscriptions,
        }
    }

    fn pick_emote(&self, emote: Emote, window: &mut Window, cx: &mut Context<Self>) {
        match &self.action {
            EmotePickAction::Insert(cb) => cb(emote, window, cx),
            EmotePickAction::React {
                message_id,
                reacted,
                on_react,
            } => {
                let key = seventv_reaction(&emote.seven_tv_id);
                let active = !reacted.contains(&key);
                on_react(*message_id, key, active, window, cx);
            }
        }
        cx.emit(EmotePickerEvent::Close);
    }

    fn pick_unicode(&self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let EmotePickAction::React {
            message_id,
            reacted,
            on_react,
        } = &self.action
        {
            let active = !reacted.contains(emoji);
            on_react(*message_id, emoji.to_owned(), active, window, cx);
            cx.emit(EmotePickerEvent::Close);
        }
    }
}

impl Render for EmotePickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (fg, muted, secondary, accent, border) = {
            let t = cx.theme();
            (
                t.foreground,
                t.muted_foreground,
                t.secondary,
                t.accent,
                t.border,
            )
        };
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let lobby_emotes: Vec<Emote> = self
            .session
            .read(cx)
            .state()
            .map(|s| {
                s.emotes
                    .values()
                    .filter(|e| query.is_empty() || e.name.as_str().to_lowercase().contains(&query))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let total_emotes = self.session.read(cx).state().map_or(0, |s| s.emotes.len());

        let unicode_row = match &self.action {
            EmotePickAction::React { reacted, .. } => {
                let reacted = reacted.clone();
                Some(
                    div()
                        .pb(u(8.))
                        .border_b_1()
                        .border_color(border)
                        .flex()
                        .flex_wrap()
                        .gap(u(2.))
                        .children(QUICK_UNICODE.iter().enumerate().map(|(ix, &emoji)| {
                            let is_active = reacted.contains(emoji);
                            div()
                                .id(SharedString::from(format!("picker-unicode-{ix}")))
                                .size(u(28.))
                                .rounded(u(CONTROL_RADIUS))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .cursor_pointer()
                                .when(is_active, |d| {
                                    d.bg(accent.opacity(0.22))
                                        .border_1()
                                        .border_color(accent.opacity(0.65))
                                })
                                .hover(move |s| s.bg(secondary))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick_unicode(emoji, window, cx);
                                }))
                                .child(emoji)
                        })),
                )
            }
            EmotePickAction::Insert(_) => None,
        };

        let reacted_keys: HashSet<String> = match &self.action {
            EmotePickAction::React { reacted, .. } => reacted.clone(),
            EmotePickAction::Insert(_) => HashSet::new(),
        };

        let tiles: Vec<_> = lobby_emotes
            .into_iter()
            .map(|emote| {
                let (w, h) = emote_box(emote.width, emote.height, EMOTE_H);
                let tile_w = (w + 12.).max(TILE_MIN_W);
                let slot = self
                    .emotes
                    .update(cx, |m, cx| m.slot(&emote.seven_tv_id, cx));
                let is_active = reacted_keys.contains(&seventv_reaction(&emote.seven_tv_id));
                let label = SharedString::from(format!(":{}:", emote.name));
                let click_emote = emote.clone();
                let preview = match slot {
                    EmoteSlot::Ready(texture) => div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(u(w))
                        .h(u(h))
                        .child(synced_emote_img(texture))
                        .into_any_element(),
                    EmoteSlot::Loading | EmoteSlot::Failed => div()
                        .w(u(w))
                        .h(u(h))
                        .rounded(u(CONTROL_RADIUS))
                        .bg(secondary.opacity(0.5))
                        .into_any_element(),
                };
                div()
                    .id(SharedString::from(format!("picker-emote-{}", emote.name)))
                    .w(u(tile_w))
                    .h(u(TILE_H))
                    .rounded(u(CONTROL_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(is_active, |d| {
                        d.bg(accent.opacity(0.22))
                            .border_1()
                            .border_color(accent.opacity(0.65))
                    })
                    .hover(move |s| s.bg(secondary))
                    .tooltip(move |_, cx| ui::tooltip(label.clone(), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_emote(click_emote.clone(), window, cx);
                    }))
                    .child(preview)
            })
            .collect();

        let grid = if tiles.is_empty() {
            let empty_copy = if total_emotes == 0 {
                "No 7TV emotes yet"
            } else {
                "No matching emotes"
            };
            div()
                .py(u(16.))
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(u(8.))
                .child(div().text_xs().text_color(muted).child(empty_copy))
                .when(total_emotes == 0, |d| {
                    d.child(
                        ui::Button::new("picker-empty-add")
                            .size(ui::Size::Bar)
                            .icon(IconName::Plus)
                            .label("Add from 7TV")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(EmotePickerEvent::Manage);
                            })),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("emote-picker-grid")
                .max_h(u(GRID_MAX_H))
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap(u(4.))
                .children(tiles)
                .into_any_element()
        };

        let search_row = div()
            .flex()
            .items_center()
            .gap(u(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(u(BAR_CONTROL_H))
                    .px(u(8.))
                    .rounded(u(CONTROL_RADIUS))
                    .border_1()
                    .border_color(ui::contrast::colours(cx).field_edge)
                    .bg(secondary.opacity(0.45))
                    .flex()
                    .items_center()
                    .gap(u(6.))
                    .child(
                        Icon::new(IconName::Search)
                            .size(u(ICON_SM))
                            .flex_shrink_0()
                            .text_color(muted),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            ui::Field::new(&self.filter)
                                .size(ui::Size::Bar)
                                .appearance(false)
                                .focus_ring(false)
                                .text_color(fg),
                        ),
                    ),
            )
            .child(
                ui::Button::new("picker-manage-emotes")
                    .size(ui::Size::Bar)
                    .icon(IconName::Plus)
                    .accessibility_label("Add from 7TV")
                    .tooltip("Add from 7TV")
                    .text_color(muted)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(EmotePickerEvent::Manage);
                    })),
            );

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(u(8.))
            .child(search_row)
            .children(unicode_row)
            .child(grid)
    }
}
