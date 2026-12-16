//! Unified emoji and 7TV emote picker popover: anchored above the composer's emoji button (insert
//! into the draft) or near a Message's reaction button (toggle a reaction). Searches both Lobby
//! 7TV emotes and common Unicode emojis in one list, with category tabs and a `+` action to add
//! emotes from 7TV.

use std::{collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _,
};
use lobby_protocol::{Emote, MessageId, seventv_reaction};

use super::{
    emoji::{EmojiCategory, EmojiEntry},
    images::{EmoteImages, EmoteSlot, emote_box, synced_emote_img},
};
use crate::components::{BAR_CONTROL_H, ICON_SM, section_label};
use crate::{
    scale::{CONTROL_RADIUS, design_viewport, u},
    session_entity::SessionEntity,
    ui::{
        self, ActiveTheme as _, Icon, IconName, Scrollbar, ScrollbarAxis,
        input::{InputEvent, InputState},
    },
};

pub const PICKER_WIDTH: f32 = 316.;
pub const PICKER_PAD: f32 = 10.;
pub const PICKER_RADIUS: f32 = ui::overlay_radius(ui::BORDER + PICKER_PAD);
const GRID_MAX_H: f32 = 250.;
const EMOJI_TILE: f32 = 34.;
const EMOTE_TILE_H: f32 = 40.;
const EMOTE_TILE_MIN_W: f32 = 40.;
const EMOTE_H: f32 = 28.;
const TAB_H: f32 = 26.;

/// What the member picked from the unified picker.
#[derive(Clone)]
pub enum EmotePick {
    Emoji(&'static str),
    SevenTv(Emote),
}

pub type OnInsertPick = Rc<dyn Fn(EmotePick, &mut Window, &mut App)>;
pub type OnReactEmote = Rc<dyn Fn(MessageId, String, bool, &mut Window, &mut App)>;

/// What picking an item does.
pub enum EmotePickAction {
    /// Insert an emoji or `:EmoteName: ` into the composer.
    Insert(OnInsertPick),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerTab {
    All,
    SevenTv,
    Category(EmojiCategory),
}

pub struct EmotePickerView {
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    filter: Entity<InputState>,
    scroll: ScrollHandle,
    tab: PickerTab,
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
        let emotes_7tv = session
            .read(cx)
            .state()
            .is_some_and(|s| s.capabilities.emotes_7tv);
        let placeholder = if emotes_7tv {
            "Search emoji & 7TV emotes…"
        } else {
            "Search emoji…"
        };
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let emotes_topic = session.read(cx).emotes_topic();
        let subscriptions = vec![
            cx.observe(&emotes_topic, |_, _, cx| cx.notify()),
            cx.observe(&emotes, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &filter,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Change => {
                        this.scroll.set_offset(Point::default());
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.pick_first_match(window, cx),
                    _ => {}
                },
            ),
        ];
        filter.update(cx, |f, cx| f.focus(window, cx));
        Self {
            session,
            emotes,
            filter,
            scroll: ScrollHandle::new(),
            tab: PickerTab::All,
            action,
            _subscriptions: subscriptions,
        }
    }

    fn select_tab(&mut self, tab: PickerTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.scroll.set_offset(Point::default());
            cx.notify();
        }
    }

    fn pick(&self, item: EmotePick, window: &mut Window, cx: &mut Context<Self>) {
        match &self.action {
            EmotePickAction::Insert(cb) => cb(item, window, cx),
            EmotePickAction::React {
                message_id,
                reacted,
                on_react,
            } => {
                let key = match item {
                    EmotePick::Emoji(glyph) => glyph.to_owned(),
                    EmotePick::SevenTv(emote) => seventv_reaction(&emote.seven_tv_id),
                };
                let active = !reacted.contains(&key);
                on_react(*message_id, key, active, window, cx);
            }
        }
        cx.emit(EmotePickerEvent::Close);
    }

    fn pick_first_match(&self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        if let Some(emote) = self.session.read(cx).state().and_then(|s| {
            s.emotes
                .values()
                .find(|e| e.name.as_str().to_lowercase().contains(&query))
                .cloned()
        }) {
            self.pick(EmotePick::SevenTv(emote), window, cx);
            return;
        }
        for category in EmojiCategory::ALL {
            if let Some(entry) = category.entries().iter().find(|e| e.matches(&query)) {
                self.pick(EmotePick::Emoji(entry.glyph), window, cx);
                return;
            }
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(EmotePickerEvent::Close);
        }
    }

    fn render_emote_tiles(
        &mut self,
        emotes: Vec<Emote>,
        reacted_keys: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (secondary, accent) = {
            let t = cx.theme();
            (t.secondary, t.accent)
        };
        let tiles = emotes.into_iter().map(|emote| {
            let (w, h) = emote_box(emote.width, emote.height, EMOTE_H);
            let tile_w = (w + 12.).max(EMOTE_TILE_MIN_W);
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
                .h(u(EMOTE_TILE_H))
                .rounded(u(CONTROL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .when(is_active, |d| {
                    d.bg(accent.opacity(0.22))
                        .border_1()
                        .border_color(accent.opacity(0.65))
                })
                .hover(move |s| s.bg(secondary))
                .tooltip(move |_, cx| ui::tooltip(label.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick(EmotePick::SevenTv(click_emote.clone()), window, cx);
                }))
                .child(preview)
        });
        div()
            .flex()
            .flex_wrap()
            .gap(u(4.))
            .children(tiles)
            .into_any_element()
    }

    fn render_emoji_tiles(
        &self,
        id_prefix: &'static str,
        entries: &[EmojiEntry],
        reacted_keys: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (secondary, accent) = {
            let t = cx.theme();
            (t.secondary, t.accent)
        };
        let tiles = entries.iter().enumerate().map(|(ix, entry)| {
            let glyph = entry.glyph;
            let name = entry.name;
            let is_active = reacted_keys.contains(glyph);
            div()
                .id(SharedString::from(format!("picker-emoji-{id_prefix}-{ix}")))
                .size(u(EMOJI_TILE))
                .rounded(u(CONTROL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .text_lg()
                .when(is_active, |d| {
                    d.bg(accent.opacity(0.22))
                        .border_1()
                        .border_color(accent.opacity(0.65))
                })
                .hover(move |s| s.bg(secondary))
                .tooltip(move |_, cx| ui::tooltip(name, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick(EmotePick::Emoji(glyph), window, cx);
                }))
                .child(glyph)
        });
        div()
            .flex()
            .flex_wrap()
            .gap(u(2.))
            .children(tiles)
            .into_any_element()
    }

    fn render_tabs(
        &self,
        emotes_7tv: bool,
        active_tab: PickerTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (fg, muted, secondary, border) = {
            let t = cx.theme();
            (t.foreground, t.muted_foreground, t.secondary, t.border)
        };
        let tab_button = |id: &'static str,
                          target: PickerTab,
                          tip: &'static str,
                          child: AnyElement,
                          wide: bool| {
            let selected = active_tab == target;
            div()
                .id(id)
                .h(u(TAB_H))
                .when(wide, |d| d.px(u(8.)))
                .when(!wide, |d| d.w(u(30.)))
                .rounded(u(CONTROL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .when(selected, |d| {
                    d.bg(secondary)
                        .text_color(fg)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!selected, |d| {
                    d.text_color(muted)
                        .hover(move |s| s.bg(secondary.opacity(0.55)).text_color(fg))
                })
                .tooltip(move |_, cx| ui::tooltip(tip, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.select_tab(target, cx)))
                .child(child)
        };

        let mut row = div()
            .pb(u(6.))
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap(u(2.))
            .child(tab_button(
                "picker-tab-all",
                PickerTab::All,
                "All",
                div().child("All").into_any_element(),
                true,
            ))
            .children(emotes_7tv.then(|| {
                tab_button(
                    "picker-tab-7tv",
                    PickerTab::SevenTv,
                    "7TV emotes",
                    div().child("7TV").into_any_element(),
                    true,
                )
            }));

        for category in EmojiCategory::ALL {
            row = row.child(tab_button(
                match category {
                    EmojiCategory::Smileys => "picker-tab-smileys",
                    EmojiCategory::Gestures => "picker-tab-gestures",
                    EmojiCategory::Hearts => "picker-tab-hearts",
                    EmojiCategory::Objects => "picker-tab-objects",
                    EmojiCategory::Nature => "picker-tab-nature",
                },
                PickerTab::Category(category),
                category.label(),
                div()
                    .text_sm()
                    .child(category.tab_glyph())
                    .into_any_element(),
                false,
            ));
        }

        row.into_any_element()
    }
}

impl Render for EmotePickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (fg, muted, secondary) = {
            let t = cx.theme();
            (t.foreground, t.muted_foreground, t.secondary)
        };
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let emotes_7tv = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.capabilities.emotes_7tv);
        let active_tab = if !emotes_7tv && self.tab == PickerTab::SevenTv {
            PickerTab::All
        } else {
            self.tab
        };
        let lobby_emotes: Vec<Emote> = if emotes_7tv {
            self.session
                .read(cx)
                .state()
                .map(|s| {
                    s.emotes
                        .values()
                        .filter(|e| {
                            query.is_empty() || e.name.as_str().to_lowercase().contains(&query)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let reacted_keys: HashSet<String> = match &self.action {
            EmotePickAction::React { reacted, .. } => reacted.clone(),
            EmotePickAction::Insert(_) => HashSet::new(),
        };

        let mut sections: Vec<AnyElement> = Vec::new();
        if searching {
            if !lobby_emotes.is_empty() {
                sections.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(4.))
                        .child(section_label("7TV", cx))
                        .child(self.render_emote_tiles(lobby_emotes, &reacted_keys, cx))
                        .into_any_element(),
                );
            }
            let matched_emojis: Vec<EmojiEntry> = EmojiCategory::ALL
                .iter()
                .flat_map(|c| c.entries().iter())
                .filter(|e| e.matches(&query))
                .copied()
                .collect();
            if !matched_emojis.is_empty() {
                sections.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(4.))
                        .child(section_label("Emoji", cx))
                        .child(self.render_emoji_tiles(
                            "search",
                            &matched_emojis,
                            &reacted_keys,
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            if sections.is_empty() {
                let empty_msg = if emotes_7tv {
                    "No matching emoji or emotes"
                } else {
                    "No matching emoji"
                };
                sections.push(
                    div()
                        .py(u(20.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .text_color(muted)
                        .child(empty_msg)
                        .into_any_element(),
                );
            }
        } else {
            match active_tab {
                PickerTab::All => {
                    if !lobby_emotes.is_empty() {
                        sections.push(
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(section_label("7TV", cx))
                                .child(self.render_emote_tiles(lobby_emotes, &reacted_keys, cx))
                                .into_any_element(),
                        );
                    }
                    for category in EmojiCategory::ALL {
                        sections.push(
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(section_label(category.label(), cx))
                                .child(self.render_emoji_tiles(
                                    category.id(),
                                    category.entries(),
                                    &reacted_keys,
                                    cx,
                                ))
                                .into_any_element(),
                        );
                    }
                }
                PickerTab::SevenTv => {
                    if lobby_emotes.is_empty() {
                        sections.push(
                            div()
                                .py(u(20.))
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(u(8.))
                                .child(div().text_xs().text_color(muted).child("No 7TV emotes yet"))
                                .child(
                                    ui::Button::new("picker-empty-add")
                                        .size(ui::Size::Bar)
                                        .icon(IconName::Plus)
                                        .label("Add from 7TV")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            cx.emit(EmotePickerEvent::Manage);
                                        })),
                                )
                                .into_any_element(),
                        );
                    } else {
                        sections.push(self.render_emote_tiles(lobby_emotes, &reacted_keys, cx));
                    }
                }
                PickerTab::Category(category) => {
                    sections.push(self.render_emoji_tiles(
                        category.id(),
                        category.entries(),
                        &reacted_keys,
                        cx,
                    ));
                }
            }
        }

        let grid_max_h = (design_viewport(window).1 - 160.).clamp(140., GRID_MAX_H);
        let grid = div()
            .relative()
            .w_full()
            .child(
                div()
                    .id("emote-picker-grid")
                    .max_h(u(grid_max_h))
                    .pr(u(8.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .children(sections),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::new(&self.scroll).axis(ScrollbarAxis::Vertical)),
            );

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
                                .id("emote-picker-search")
                                .size(ui::Size::Bar)
                                .appearance(false)
                                .focus_ring(false)
                                .text_color(fg),
                        ),
                    ),
            )
            .children(emotes_7tv.then(|| {
                ui::Button::new("picker-manage-emotes")
                    .size(ui::Size::Bar)
                    .icon(IconName::Plus)
                    .accessibility_label("Add from 7TV")
                    .tooltip("Add from 7TV")
                    .text_color(muted)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(EmotePickerEvent::Manage);
                    }))
            }));

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(u(8.))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(search_row)
            .when(!searching, |d| {
                d.child(self.render_tabs(emotes_7tv, active_tab, cx))
            })
            .child(grid)
    }
}
