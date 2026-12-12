//! 7TV Emotes Manager dialog: browse/search 7TV, paste a 7TV emote or emote-set link, and manage
//! the emotes currently in the Lobby. Any Member can add or remove emotes.

use std::{collections::HashSet, time::Duration};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window,
    assets::IconName,
    base::input::{InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
};
use lobby_client::{
    Intent, SevenTvClient, SevenTvEmote, SevenTvError, SevenTvLookup, looks_like_url_or_id,
    sanitize_emote_name,
};
use lobby_protocol::{Emote, EmoteName, SevenTvId};

use super::images::{EmoteImages, EmoteSlot, emote_box, synced_emote_img};
use crate::components::{DIALOG_PAD_X, DIALOG_PAD_Y, ICON_SM, ICON_XS, controls::dialog_header};
use crate::{
    kit::{ActiveTheme as _, dialog},
    scale::{CONTROL_RADIUS, design_viewport, device, u},
    session_entity::SessionEntity,
    ui::{self, Icon, Spinner},
};

const DIALOG_W: f32 = 520.;
const DIALOG_MARGIN: f32 = 24.;
const LIST_H: f32 = 300.;
const CARD_W: f32 = 112.;
const CARD_H: f32 = 104.;
const PREVIEW_H: f32 = 36.;
const SEARCH_LIMIT: u32 = 28;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(260);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Browse,
    Lobby,
}

enum BrowseState {
    Loading,
    Results {
        heading: Option<String>,
        emotes: Vec<SevenTvEmote>,
    },
    Error(String),
}

pub struct EmoteManagerView {
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    seventv: SevenTvClient,
    tab: Tab,
    query: Entity<InputState>,
    lobby_filter: Entity<InputState>,
    browse: BrowseState,
    search_task: Option<Task<()>>,
    pending_add: HashSet<SevenTvId>,
    _subscriptions: Vec<Subscription>,
}

impl EmoteManagerView {
    fn new(
        session: Entity<SessionEntity>,
        emotes: Entity<EmoteImages>,
        seventv: SevenTvClient,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search 7TV or paste a 7TV emote / set link…")
        });
        let lobby_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter Lobby emotes…"));
        let emotes_topic = session.read(cx).emotes_topic();
        let subscriptions = vec![
            cx.observe(&emotes_topic, |this, _, cx| {
                // Drop optimistic pending markers once the Lobby snapshot includes them.
                if let Some(state) = this.session.read(cx).state() {
                    this.pending_add
                        .retain(|id| state.emote_by_id(id).is_none());
                }
                cx.notify();
            }),
            cx.observe(&emotes, |_, _, cx| cx.notify()),
            cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => this.schedule_search(cx),
                InputEvent::PressEnter { .. } => this.run_search_now(cx),
                _ => {}
            }),
            cx.subscribe_in(&lobby_filter, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        query.update(cx, |q, cx| q.focus(window, cx));
        let mut this = Self {
            session,
            emotes,
            seventv,
            tab: Tab::Browse,
            query,
            lobby_filter,
            browse: BrowseState::Loading,
            search_task: None,
            pending_add: HashSet::new(),
            _subscriptions: subscriptions,
        };
        this.run_search_now(cx);
        this
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        let input = self.query.read(cx).value().to_string();
        let seventv = self.seventv.clone();
        self.browse = BrowseState::Loading;
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let outcome = fetch_browse(seventv, input).await;
            let _ = this.update(cx, |v, cx| {
                v.browse = outcome;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn run_search_now(&mut self, cx: &mut Context<Self>) {
        let input = self.query.read(cx).value().to_string();
        let seventv = self.seventv.clone();
        self.browse = BrowseState::Loading;
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let outcome = fetch_browse(seventv, input).await;
            let _ = this.update(cx, |v, cx| {
                v.browse = outcome;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_emote(&mut self, emote: SevenTvEmote, cx: &mut Context<Self>) {
        let taken: HashSet<String> = self
            .session
            .read(cx)
            .state()
            .map(|s| s.emotes.keys().cloned().collect())
            .unwrap_or_default();
        let Some(name) = unique_name(&emote.name, &taken) else {
            return;
        };
        let id = emote.id.clone();
        let Some(add) = emote.into_add(Some(name)) else {
            return;
        };
        self.pending_add.insert(id);
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::AddEmote(add), cx));
        cx.notify();
    }

    fn add_all_in_set(&mut self, emotes: &[SevenTvEmote], cx: &mut Context<Self>) {
        let mut taken: HashSet<String> = self
            .session
            .read(cx)
            .state()
            .map(|s| s.emotes.keys().cloned().collect())
            .unwrap_or_default();
        let existing_ids: HashSet<SevenTvId> = self
            .session
            .read(cx)
            .state()
            .map(|s| s.emotes.values().map(|e| e.seven_tv_id.clone()).collect())
            .unwrap_or_default();
        for emote in emotes {
            if existing_ids.contains(&emote.id) || self.pending_add.contains(&emote.id) {
                continue;
            }
            let Some(name) = unique_name(&emote.name, &taken) else {
                continue;
            };
            taken.insert(name.as_str().to_lowercase());
            let id = emote.id.clone();
            if let Some(add) = emote.clone().into_add(Some(name)) {
                self.pending_add.insert(id);
                self.session
                    .update(cx, |s, cx| s.dispatch(Intent::AddEmote(add), cx));
            }
        }
        cx.notify();
    }

    fn remove_emote(&mut self, name: EmoteName, cx: &mut Context<Self>) {
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::RemoveEmote(name), cx));
        cx.notify();
    }
}

async fn fetch_browse(seventv: SevenTvClient, input: String) -> BrowseState {
    let trimmed = input.trim();
    if looks_like_url_or_id(trimmed) {
        let res = seventv
            .lookup(trimmed)
            .await
            .unwrap_or(Err(SevenTvError::Network));
        match res {
            Ok(SevenTvLookup::Emote(emote)) => BrowseState::Results {
                heading: None,
                emotes: vec![emote],
            },
            Ok(SevenTvLookup::Set { name, emotes }) => BrowseState::Results {
                heading: Some(name),
                emotes,
            },
            Err(e) => BrowseState::Error(e.to_string()),
        }
    } else {
        let res = seventv
            .search(trimmed, SEARCH_LIMIT)
            .await
            .unwrap_or(Err(SevenTvError::Network));
        match res {
            Ok(emotes) => BrowseState::Results {
                heading: if trimmed.is_empty() {
                    Some("Popular on 7TV".to_owned())
                } else {
                    None
                },
                emotes,
            },
            Err(e) => BrowseState::Error(e.to_string()),
        }
    }
}

/// Picks a valid Lobby [`EmoteName`] that does not collide with `taken` (appending `_2`, `_3`, …
/// if needed).
fn unique_name(raw: &str, taken: &HashSet<String>) -> Option<EmoteName> {
    let base = sanitize_emote_name(raw)?;
    if !taken.contains(&base.as_str().to_lowercase()) {
        return Some(base);
    }
    let stem = base.as_str();
    for n in 2..=99 {
        let suffix = format!("_{n}");
        let max_stem = 32usize.saturating_sub(suffix.len());
        let cut: String = stem.chars().take(max_stem).collect();
        let candidate = format!("{cut}{suffix}");
        if !taken.contains(&candidate.to_lowercase())
            && let Ok(parsed) = EmoteName::parse(&candidate)
        {
            return Some(parsed);
        }
    }
    None
}

impl Render for EmoteManagerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (fg, muted, secondary, border, accent, primary, danger) = {
            let t = cx.theme();
            (
                t.foreground,
                t.muted_foreground,
                t.secondary,
                t.border,
                t.accent,
                t.primary,
                t.danger,
            )
        };
        let lobby_emotes: Vec<Emote> = self
            .session
            .read(cx)
            .state()
            .map(|s| s.emotes.values().cloned().collect())
            .unwrap_or_default();
        let added_ids: HashSet<SevenTvId> =
            lobby_emotes.iter().map(|e| e.seven_tv_id.clone()).collect();
        let lobby_count = lobby_emotes.len();

        let header = dialog_header("7TV Emotes", "emote-manager-close", cx);

        let tabs = div()
            .flex()
            .items_center()
            .gap(u(6.))
            .child(
                ui::Button::new("emotes-tab-browse")
                    .size(ui::Size::Bar)
                    .icon(IconName::Sparkles)
                    .label("Add from 7TV")
                    .selected(self.tab == Tab::Browse)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tab = Tab::Browse;
                        this.query.update(cx, |q, cx| q.focus(window, cx));
                        cx.notify();
                    })),
            )
            .child(
                ui::Button::new("emotes-tab-lobby")
                    .size(ui::Size::Bar)
                    .icon(IconName::FaceGrinning)
                    .label(format!("Lobby ({lobby_count})"))
                    .selected(self.tab == Tab::Lobby)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tab = Tab::Lobby;
                        this.lobby_filter.update(cx, |q, cx| q.focus(window, cx));
                        cx.notify();
                    })),
            );

        let body = match self.tab {
            Tab::Browse => {
                let search_bar = div()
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
                            ui::Field::new(&self.query)
                                .size(ui::Size::Bar)
                                .text_color(fg),
                        ),
                    );
                let content = match &self.browse {
                    BrowseState::Loading => div()
                        .h(u(LIST_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(u(8.))
                        .text_xs()
                        .text_color(muted)
                        .child(Spinner::new().size(u(ICON_SM)).color(muted))
                        .child("Searching 7TV…")
                        .into_any_element(),
                    BrowseState::Error(err) => div()
                        .h(u(LIST_H))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(u(8.))
                        .text_xs()
                        .text_color(muted)
                        .child(err.clone())
                        .child(
                            ui::Button::new("emotes-retry-search")
                                .size(ui::Size::Bar)
                                .label("Try again")
                                .on_click(cx.listener(|this, _, _, cx| this.run_search_now(cx))),
                        )
                        .into_any_element(),
                    BrowseState::Results { heading, emotes } => {
                        let emotes = emotes.clone();
                        let heading = heading.clone();
                        let is_set = heading.as_deref().is_some_and(|h| h != "Popular on 7TV");
                        let unadded_count = emotes
                            .iter()
                            .filter(|e| {
                                !added_ids.contains(&e.id) && !self.pending_add.contains(&e.id)
                            })
                            .count();
                        let set_emotes = emotes.clone();
                        let subheader = heading.map(|title| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(8.))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted)
                                        .truncate()
                                        .child(title),
                                )
                                .when(is_set && unadded_count > 0, |d| {
                                    let to_add = set_emotes.clone();
                                    d.child(
                                        ui::Button::new("emotes-add-set")
                                            .size(ui::Size::Bar)
                                            .icon(IconName::Plus)
                                            .label(format!("Add all ({unadded_count})"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.add_all_in_set(&to_add, cx);
                                            })),
                                    )
                                })
                        });
                        if emotes.is_empty() {
                            div()
                                .h(u(LIST_H))
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(muted)
                                .child("No 7TV emotes found.")
                                .into_any_element()
                        } else {
                            let cards: Vec<_> = emotes
                                .into_iter()
                                .map(|emote| {
                                    let (w, h) = emote_box(emote.width, emote.height, PREVIEW_H);
                                    let w = w.min(CARD_W - 16.);
                                    let slot =
                                        self.emotes.update(cx, |m, cx| m.slot(&emote.id, cx));
                                    let is_added = added_ids.contains(&emote.id);
                                    let is_pending = self.pending_add.contains(&emote.id);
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
                                    let can_name = sanitize_emote_name(&emote.name).is_some();
                                    let display_name = emote.name.clone();
                                    let id_str = emote.id.to_string();
                                    let to_add = emote.clone();
                                    div()
                                        .id(SharedString::from(format!("7tv-card-{id_str}")))
                                        .w(u(CARD_W))
                                        .h(u(CARD_H))
                                        .p(u(8.))
                                        .rounded(u(CONTROL_RADIUS))
                                        .border_1()
                                        .border_color(if is_added {
                                            primary.opacity(0.45)
                                        } else {
                                            border
                                        })
                                        .bg(secondary.opacity(0.35))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_between()
                                        .gap(u(4.))
                                        .child(
                                            div()
                                                .h(u(PREVIEW_H))
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(preview),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .text_center()
                                                .text_xs()
                                                .text_color(fg)
                                                .truncate()
                                                .child(display_name),
                                        )
                                        .child(if is_added {
                                            div()
                                                .h(u(22.))
                                                .px(u(8.))
                                                .rounded_full()
                                                .bg(primary.opacity(0.18))
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(fg)
                                                .flex()
                                                .items_center()
                                                .gap(u(4.))
                                                .child(Icon::new(IconName::Check).size(u(ICON_XS)))
                                                .child("Added")
                                                .into_any_element()
                                        } else {
                                            let disabled = is_pending || !can_name;
                                            div()
                                                .id(SharedString::from(format!("7tv-add-{id_str}")))
                                                .h(u(22.))
                                                .px(u(10.))
                                                .rounded_full()
                                                .bg(if disabled {
                                                    secondary.opacity(0.5)
                                                } else {
                                                    accent
                                                })
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if disabled { muted } else { fg })
                                                .flex()
                                                .items_center()
                                                .gap(u(4.))
                                                .when(!disabled, |d| {
                                                    d.cursor_pointer()
                                                        .hover(move |s| s.bg(primary.opacity(0.35)))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.add_emote(to_add.clone(), cx);
                                                            },
                                                        ))
                                                })
                                                .child(if is_pending { "Adding…" } else { "Add" })
                                                .into_any_element()
                                        })
                                })
                                .collect();
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(8.))
                                .children(subheader)
                                .child(
                                    div()
                                        .id("7tv-browse-grid")
                                        .h(u(LIST_H))
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_wrap()
                                        .content_start()
                                        .gap(u(8.))
                                        .children(cards),
                                )
                                .into_any_element()
                        }
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .child(search_bar)
                    .child(content)
            }
            Tab::Lobby => {
                let needle = self.lobby_filter.read(cx).value().trim().to_lowercase();
                let filtered: Vec<Emote> = lobby_emotes
                    .into_iter()
                    .filter(|e| {
                        needle.is_empty() || e.name.as_str().to_lowercase().contains(&needle)
                    })
                    .collect();
                let filter_bar = div()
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
                            ui::Field::new(&self.lobby_filter)
                                .size(ui::Size::Bar)
                                .text_color(fg),
                        ),
                    );
                let content = if filtered.is_empty() {
                    let msg = if lobby_count == 0 {
                        "No 7TV emotes in this Lobby yet. Switch to Add from 7TV to add some!"
                    } else {
                        "No emotes match your filter."
                    };
                    div()
                        .h(u(LIST_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(muted)
                        .child(msg)
                        .into_any_element()
                } else {
                    let cards: Vec<_> = filtered
                        .into_iter()
                        .map(|emote| {
                            let (w, h) = emote_box(emote.width, emote.height, PREVIEW_H);
                            let w = w.min(CARD_W - 16.);
                            let slot = self
                                .emotes
                                .update(cx, |m, cx| m.slot(&emote.seven_tv_id, cx));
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
                            let remove_name = emote.name.clone();
                            let code = format!(":{}:", emote.name);
                            div()
                                .id(SharedString::from(format!("lobby-emote-{}", emote.name)))
                                .w(u(CARD_W))
                                .h(u(CARD_H))
                                .p(u(8.))
                                .rounded(u(CONTROL_RADIUS))
                                .border_1()
                                .border_color(border)
                                .bg(secondary.opacity(0.35))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_between()
                                .gap(u(4.))
                                .child(
                                    div()
                                        .h(u(PREVIEW_H))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(preview),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .text_center()
                                        .text_xs()
                                        .text_color(fg)
                                        .truncate()
                                        .child(code),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "lobby-emote-rm-{}",
                                            emote.name
                                        )))
                                        .h(u(22.))
                                        .px(u(8.))
                                        .rounded_full()
                                        .bg(secondary)
                                        .text_xs()
                                        .text_color(muted)
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap(u(4.))
                                        .hover(move |s| {
                                            s.bg(danger.opacity(0.18)).text_color(danger)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_emote(remove_name.clone(), cx);
                                        }))
                                        .child(Icon::new(IconName::Trash).size(u(ICON_XS)))
                                        .child("Remove"),
                                )
                        })
                        .collect();
                    div()
                        .id("lobby-emotes-grid")
                        .h(u(LIST_H))
                        .overflow_y_scroll()
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .gap(u(8.))
                        .children(cards)
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .child(filter_bar)
                    .child(content)
            }
        };

        let _ = window;
        div().w_full().flex().flex_col().child(header).child(
            div()
                .px(u(DIALOG_PAD_X))
                .pt(u(10.))
                .pb(u(DIALOG_PAD_Y))
                .flex()
                .flex_col()
                .gap(u(12.))
                .child(tabs)
                .child(body),
        )
    }
}

pub fn open_emote_manager(
    session: Entity<SessionEntity>,
    emotes: Entity<EmoteImages>,
    seventv: SevenTvClient,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| EmoteManagerView::new(session, emotes, seventv, window, cx));
    let width = DIALOG_W.min((design_viewport(window).0 - DIALOG_MARGIN).max(320.));
    dialog::open(window, cx, move |dialog, window, _| {
        dialog
            .w(device(width, window))
            .p_0()
            .close_button(false)
            .child(view.clone())
    });
}
