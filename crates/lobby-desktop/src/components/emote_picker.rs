//! Compact emote & reaction picker dialog: used both from the message hover bar / context menu
//! (Unicode quick reactions + Lobby 7TV emotes) and from the composer's emote button (insert
//! `:name:` into the draft). Includes a one-click jump to the 7TV Emotes manager.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    base::input::{InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
};
use lobby_protocol::{Emote, MessageId, seventv_reaction};

use super::{
    DIALOG_PAD_X, DIALOG_PAD_Y, ICON_SM,
    controls::dialog_header,
    emote_images::{EmoteImages, EmoteSlot, emote_box, synced_emote_img},
};
use crate::{
    kit::{ActiveTheme as _, WindowExt as _, dialog},
    scale::{CONTROL_RADIUS, design_viewport, device, u},
    session_entity::SessionEntity,
    ui::{self, Icon},
};

const DIALOG_W: f32 = 340.;
const DIALOG_MARGIN: f32 = 24.;
const GRID_MAX_H: f32 = 220.;
const TILE_H: f32 = 44.;
const TILE_MIN_W: f32 = 44.;
const EMOTE_H: f32 = 28.;

const QUICK_UNICODE: &[&str] = &["👍", "❤️", "😂", "🔥", "🎉", "👀", "😮", "😢", "🙏", "💯"];

pub type OnInsertEmote = Rc<dyn Fn(Emote, &mut Window, &mut App)>;
pub type OnReactEmote = Rc<dyn Fn(MessageId, String, bool, &mut Window, &mut App)>;
pub type OnManageEmotes = Rc<dyn Fn(&mut Window, &mut App)>;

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

pub struct EmotePickerView {
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    filter: Entity<InputState>,
    action: EmotePickAction,
    on_manage: OnManageEmotes,
    _subscriptions: Vec<Subscription>,
}

impl EmotePickerView {
    fn new(
        session: Entity<SessionEntity>,
        emotes: Entity<EmoteImages>,
        action: EmotePickAction,
        on_manage: OnManageEmotes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter Lobby emotes…"));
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
            on_manage,
            _subscriptions: subscriptions,
        }
    }

    fn title(&self) -> &'static str {
        match self.action {
            EmotePickAction::Insert(_) => "Emotes",
            EmotePickAction::React { .. } => "Add reaction",
        }
    }

    fn pick_emote(&self, emote: Emote, window: &mut Window, cx: &mut Context<Self>) {
        match &self.action {
            EmotePickAction::Insert(cb) => {
                cb(emote, window, cx);
                window.close_dialog(cx);
            }
            EmotePickAction::React {
                message_id,
                reacted,
                on_react,
            } => {
                let key = seventv_reaction(&emote.seven_tv_id);
                let active = !reacted.contains(&key);
                on_react(*message_id, key, active, window, cx);
                window.close_dialog(cx);
            }
        }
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
            window.close_dialog(cx);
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

        let header = dialog_header(self.title(), "emote-picker-close", cx);

        let unicode_row = match &self.action {
            EmotePickAction::React { reacted, .. } => {
                let reacted = reacted.clone();
                Some(div().flex().flex_wrap().gap(u(4.)).children(
                    QUICK_UNICODE.iter().enumerate().map(|(ix, &emoji)| {
                        let is_active = reacted.contains(emoji);
                        div()
                            .id(SharedString::from(format!("picker-unicode-{ix}")))
                            .size(u(30.))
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
                    }),
                ))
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
                let tile_w = (w + 14.).max(TILE_MIN_W);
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
                "No 7TV emotes in this Lobby yet."
            } else {
                "No emotes match your filter."
            };
            div()
                .py(u(24.))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(muted)
                .child(empty_copy)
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

        let on_manage = self.on_manage.clone();
        let footer = div()
            .w_full()
            .pt(u(8.))
            .border_t_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{total_emotes} Lobby emotes")),
            )
            .child(
                ui::Button::new("picker-manage-emotes")
                    .size(ui::Size::Bar)
                    .icon(IconName::Sparkles)
                    .label("Add from 7TV")
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        on_manage(window, cx);
                    }),
            );

        div().w_full().flex().flex_col().child(header).child(
            div()
                .px(u(DIALOG_PAD_X))
                .pt(u(10.))
                .pb(u(DIALOG_PAD_Y))
                .flex()
                .flex_col()
                .gap(u(10.))
                .children(unicode_row)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .child(
                            Icon::new(IconName::Search)
                                .size(u(ICON_SM))
                                .text_color(muted),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                ui::Field::new(&self.filter)
                                    .size(ui::Size::Bar)
                                    .text_color(fg),
                            ),
                        ),
                )
                .when(total_emotes > 0, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("7TV Emotes"),
                    )
                })
                .child(grid)
                .child(footer),
        )
    }
}

pub fn open_emote_picker(
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    action: EmotePickAction,
    on_manage: OnManageEmotes,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| EmotePickerView::new(session, emotes, action, on_manage, window, cx));
    let width = DIALOG_W.min((design_viewport(window).0 - DIALOG_MARGIN).max(260.));
    dialog::open(window, cx, move |dialog, window, _| {
        dialog
            .w(device(width, window))
            .p_0()
            .close_button(false)
            .child(view.clone())
    });
}
