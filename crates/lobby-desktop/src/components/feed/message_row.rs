//! Rendering for a single chat Message row: author banner pill, reply quote, Markdown bubble,
//! attachment cards, reactions strip, hover action bar and right-click context menu.

use std::{sync::Arc, time::Duration};

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, Corners, FontWeight, HighlightStyle,
    Hsla, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    base::{SelectionFormat, TextSelection, TextView, TextViewStyle, v_flex},
    div,
    prelude::FluentBuilder as _,
    rems,
};
use lobby_client::copy;
use lobby_protocol::MessageId;
use rustc_hash::FxHashSet;

use super::{
    AUTHOR_PILL_H, AUTHOR_PILL_MIN_W, AUTHOR_PILL_PAD_X, BUBBLE_MEDIA_PAD_X, BUBBLE_PAD_X,
    BUBBLE_PAD_Y, BUBBLE_RADIUS, ChangeMessage, ContentColumn, GROUP_GAP, GROUP_GAP_AFTER_DIVIDER,
    HOVER_REACTIONS, JOINED_RADIUS, LATER_ROW_GAP, MessageChange, MessageRow, Pending, ROW_INSET,
    SENDING_MARK_AFTER, feed_chip, highlight, meta_room::MetaRoom,
};
use crate::{
    clipboard,
    components::{
        BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, ICON_XS,
        attachments::{Cards, attachment_cards_with_radius},
        banner::{BANNER_RIM_ALPHA, banner_backdrop, banner_rim, banner_shadowed},
        composer::MentionChip,
        context_menu::{menu_frame, menu_item},
        emotes::{
            EmoteChip, EmoteSlot, REPLY_EMOTE_HEIGHT, emote_box, render_emote_snippet,
            synced_emote_img,
        },
    },
    kit::{
        ActiveTheme as _,
        menu::{ContextMenuExt as _, PopupMenu},
    },
    scale::{device_in, u},
    ui::{self, Icon, Spinner, Surface},
};

pub(super) fn message_row(
    m: &MessageRow,
    last: bool,
    after_divider: bool,
    column: ContentColumn,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    cx: &mut App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let author_row = author_banner_pill(m, column, cards, cx);
    let content = message_bubble(m, last, column, on_link, cards, cx);
    let reactions_row = reactions_strip(m, cards, cx);
    let hover_actions = hover_action_bar(m, cards, cx);
    let bubble_and_actions = div()
        .flex()
        .items_center()
        .gap(u(6.))
        .min_w_0()
        .max_w_full()
        .when(m.mine, |d| d.flex_row_reverse())
        .child(match content {
            Some(bubble) => bubble,
            None => feed_chip().child(message_meta(m, muted)).into_any_element(),
        })
        .children(hover_actions);
    let message = div()
        .id(SharedString::from(format!("message-{}", m.key)))
        .role(Role::ListItem)
        .relative()
        .flex()
        .items_end()
        .w_full()
        .min_w_0()
        .child(
            v_flex()
                .map(|d| {
                    if m.mine {
                        d.items_end()
                    } else {
                        d.items_start()
                    }
                })
                .flex_1()
                .min_w_0()
                .gap(u(4.))
                .children(author_row)
                .child(bubble_and_actions)
                .children(reactions_row),
        )
        .test_support();
    let top = match (m.first, after_divider) {
        (true, false) => GROUP_GAP,
        (true, true) => GROUP_GAP_AFTER_DIVIDER,
        (false, _) => LATER_ROW_GAP,
    };
    div()
        .id(SharedString::from(format!("row-{}", m.key)))
        .group(SharedString::from(format!("msg-row-{}", m.key)))
        .w_full()
        .pt(u(top))
        .child(div().relative().w_full().px(u(ROW_INSET)).child(message))
        .test_support()
        .context_menu(message_menu(
            m.text.clone(),
            m.id,
            m.mine,
            cards.on_change.clone(),
        ))
        .occlude(true)
        .into_any_element()
}

fn author_banner_pill(
    m: &MessageRow,
    column: ContentColumn,
    cards: &Cards,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    if !(m.first && !m.mine) {
        return None;
    }
    let (muted, fg) = {
        let theme = cx.theme();
        (theme.muted_foreground, theme.foreground)
    };
    let author_banner = (cards.avatars)(m.avatar.as_ref(), cx);
    let pill_radius = crate::scale::CONTROL_RADIUS;
    let has_banner = author_banner.is_some();
    let fg_label = div()
        .relative()
        .min_w_0()
        .truncate()
        .text_color(if m.deactivated { muted } else { fg })
        .child(m.author.clone());
    let label = if has_banner && !m.deactivated {
        banner_shadowed(m.author.clone(), fg_label, 1.)
    } else {
        fg_label
    };
    Some(
        div()
            .id(SharedString::from(format!("message-author-{}", m.key)))
            .debug_selector({
                let key = m.key.clone();
                move || format!("message-author-{key}")
            })
            .relative()
            .h(u(AUTHOR_PILL_H))
            .max_w(u(column.bubble_max_w()))
            .px(u(AUTHOR_PILL_PAD_X))
            .flex()
            .items_center()
            .when(has_banner, |d| {
                d.min_w(u(AUTHOR_PILL_MIN_W))
                    .rounded(u(pill_radius))
                    .overflow_hidden()
                    .bg(Surface::Message.ink(cx))
            })
            .when_some(author_banner, |d, banner| {
                d.child(banner_backdrop(
                    banner,
                    Surface::Page.ink(cx),
                    pill_radius,
                    m.deactivated,
                ))
            })
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .when(has_banner, |d| {
                d.child(banner_rim(
                    pill_radius,
                    gpui_kit::white().opacity(BANNER_RIM_ALPHA),
                ))
            }),
    )
}

fn reply_quote_box(
    m: &MessageRow,
    cards: &Cards,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    let reply = m.reply_to.as_ref()?;
    let (muted, fg, accent_color) = {
        let theme = cx.theme();
        (theme.muted_foreground, theme.foreground, theme.accent)
    };
    let target_id = reply.id;
    let on_change = cards.on_change.clone();
    let accent = if m.mine {
        ui::chrome_secondary()
    } else {
        accent_color
    };
    let quote_bg = if m.mine {
        gpui_kit::white().opacity(0.10)
    } else {
        fg.opacity(0.05)
    };
    let quote_fg = if m.mine {
        ui::chrome_secondary()
    } else {
        muted
    };
    let body = if reply.deleted {
        div()
            .text_xs()
            .italic()
            .text_color(quote_fg)
            .truncate()
            .child("Original message was deleted")
            .into_any_element()
    } else {
        let snippet = render_emote_snippet(
            &reply.snippet,
            cards.emotes.as_ref(),
            REPLY_EMOTE_HEIGHT,
            quote_fg,
            cx,
        );
        div()
            .flex()
            .items_center()
            .gap(u(6.))
            .min_w_0()
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(reply.author.clone()),
            )
            .child(snippet)
            .into_any_element()
    };
    Some(
        div()
            .id(SharedString::from(format!("reply-quote-{}", m.key)))
            .mb(u(4.))
            .px(u(8.))
            .py(u(3.))
            .rounded(u(ui::nested_radius(BUBBLE_RADIUS, BUBBLE_PAD_X)))
            .border_l_2()
            .border_color(accent)
            .bg(quote_bg)
            .min_w_0()
            .max_w_full()
            .when(!reply.deleted, |d| {
                d.cursor_pointer().on_click(move |_, window, cx| {
                    on_change(target_id, MessageChange::JumpTo(target_id), window, cx);
                })
            })
            .child(body),
    )
}

fn message_bubble(
    m: &MessageRow,
    last: bool,
    column: ContentColumn,
    on_link: fn(&str, &mut App),
    cards: &Cards,
    cx: &mut App,
) -> Option<AnyElement> {
    let has_text = !m.markdown.trim().is_empty();
    let inline_files = !m.attachments.is_empty();
    if !(has_text || inline_files || m.reply_to.is_some()) {
        return None;
    }
    let (pad_x, pad_y) = (BUBBLE_PAD_X, BUBBLE_PAD_Y);
    let (muted, fg) = {
        let theme = cx.theme();
        (theme.muted_foreground, theme.foreground)
    };
    let surface = if m.mine {
        Surface::OwnMessage
    } else {
        Surface::Message
    };
    let meta_ends_text = m.inline_meta && !inline_files;
    let text = has_text.then(|| {
        let markdown = if inline_files && m.inline_meta {
            m.markdown
                .trim_end_matches(super::meta_room::MARKER)
                .to_owned()
                .into()
        } else {
            m.markdown.clone()
        };
        TextView::markdown(SharedString::from(format!("{}-text", m.key)), markdown)
            .selectable(true)
            .selection_format(SelectionFormat::Plain)
            .plugin(MentionChip::new(m.mine, cards.on_mention.clone()))
            .plugin(EmoteChip::new(
                m.key.clone(),
                m.emote_only,
                cards.emotes.clone(),
            ))
            .plugin(highlight::SearchHighlight::new(m.mine))
            .when(meta_ends_text, |text| text.plugin(MetaRoom::of(m)))
            .style(chat_text_style(cx, pad_x))
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .font_weight(FontWeight::NORMAL)
            // The content never holds an image; should one get through, it is not fetched.
            .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
            // The kit reports a link on the right button's release too, after the row's menu has
            // opened; only the left and middle buttons follow it.
            .on_link_click(move |url, click, _, cx| {
                if !click.is_right_click() {
                    on_link(url, cx)
                }
            })
    });
    let reply_quote = reply_quote_box(m, cards, cx);
    let time_color = if m.mine {
        ui::chrome_secondary()
    } else {
        muted
    };
    let body = div()
        .relative()
        .flex()
        .flex_wrap()
        .items_end()
        .min_w_0()
        .when(!meta_ends_text, |d| d.flex_col())
        .children(text.map(|text| {
            div()
                .min_w_0()
                .max_w_full()
                .flex_shrink_0()
                .when(inline_files, |d| d.w_full())
                .child(text)
        }))
        .when(!inline_files, |d| {
            d.child(message_meta(m, time_color).map(|meta| {
                if meta_ends_text {
                    meta.absolute().bottom_0().right_0()
                } else {
                    meta.ml(u(8.)).flex_grow(1.).justify_end()
                }
            }))
        });
    let mut corners = Corners::all(BUBBLE_RADIUS);
    let (top, bottom) = if m.mine {
        (&mut corners.top_right, &mut corners.bottom_right)
    } else {
        (&mut corners.top_left, &mut corners.bottom_left)
    };
    if !m.first {
        *top = JOINED_RADIUS;
    }
    if !last {
        *bottom = JOINED_RADIUS;
    }
    Some(
        surface
            .div(corners, cx)
            .id(SharedString::from(format!("message-text-{}", m.key)))
            .debug_selector({
                let key = m.key.clone();
                move || format!("message-text-{key}")
            })
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .max_w(u(column.bubble_max_w()))
            .border_color(gpui_kit::white().opacity(if m.mine { 0.12 } else { 0.08 }))
            .px(u(pad_x))
            .py(u(pad_y))
            .text_size(u(BODY_TEXT_SIZE))
            .line_height(u(BODY_LINE_HEIGHT))
            .text_color(fg)
            .when(m.pending.is_some(), |d| d.text_color(muted))
            .when(!has_text && !inline_files, |d| {
                d.flex_row().items_end().gap(u(8.))
            })
            .children(reply_quote)
            .child(body)
            .when(inline_files, |d| {
                let radius = ui::nested_radius(BUBBLE_RADIUS, BORDER + BUBBLE_MEDIA_PAD_X);
                d.w(u(column.bubble_max_w()))
                    .child(
                        attachment_cards_with_radius(
                            &m.key,
                            &m.attachments,
                            cards,
                            m.pending.is_some(),
                            radius,
                            cx,
                        )
                        .w_auto()
                        .mx(u(BUBBLE_MEDIA_PAD_X - pad_x)),
                    )
                    .child(message_meta(m, time_color))
            })
            .test_support()
            .into_any_element(),
    )
}

fn reactions_strip(
    m: &MessageRow,
    cards: &Cards,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    if m.reactions.is_empty() {
        return None;
    }
    let (muted, fg, accent_color, secondary_color, border_color) = {
        let theme = cx.theme();
        (
            theme.muted_foreground,
            theme.foreground,
            theme.accent,
            theme.secondary,
            theme.border,
        )
    };
    let msg_id = m.id;
    Some(
        div()
            .id(SharedString::from(format!("reactions-{}", m.key)))
            .flex()
            .flex_wrap()
            .gap(u(4.))
            .when(m.mine, |d| d.justify_end())
            .children(m.reactions.iter().enumerate().map(|(ix, r)| {
                let emoji = r.emoji.clone();
                let reacted = r.reacted;
                let names = r.names.clone();
                let on_change = cards.on_change.clone();
                let pill_bg = if reacted {
                    accent_color.opacity(0.18)
                } else {
                    secondary_color.opacity(0.55)
                };
                let pill_border = if reacted {
                    accent_color.opacity(0.65)
                } else {
                    border_color
                };
                let mark: AnyElement = match &r.emote {
                    Some((id, w, h)) => {
                        let (ew, eh) = emote_box(*w, *h, 18.);
                        let ew = ew.min(36.);
                        let slot = cards.emotes.as_ref().map(|load| load(id, cx));
                        match slot {
                            Some(EmoteSlot::Ready(texture)) => div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(u(ew))
                                .h(u(eh))
                                .child(synced_emote_img(texture))
                                .into_any_element(),
                            Some(EmoteSlot::Loading) => div()
                                .w(u(ew))
                                .h(u(eh))
                                .rounded(u(crate::scale::CONTROL_RADIUS))
                                .bg(secondary_color.opacity(0.6))
                                .into_any_element(),
                            Some(EmoteSlot::Failed) | None => div().child("7TV").into_any_element(),
                        }
                    }
                    None => div().child(r.emoji.clone()).into_any_element(),
                };
                div()
                    .id(SharedString::from(format!("reaction-{}-{ix}", m.key)))
                    .h(u(24.))
                    .px(u(8.))
                    .rounded_full()
                    .border_1()
                    .border_color(pill_border)
                    .bg(pill_bg)
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .text_xs()
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_color.opacity(0.24)))
                    .tooltip(move |_, cx| ui::tooltip(names.clone(), cx))
                    .when_some(msg_id, |d, id| {
                        let emoji_str = emoji.to_string();
                        d.on_click(move |_, window, cx| {
                            on_change(
                                id,
                                MessageChange::React {
                                    emoji: emoji_str.clone(),
                                    active: !reacted,
                                },
                                window,
                                cx,
                            );
                        })
                    })
                    .child(mark)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if reacted { fg } else { muted })
                            .child(r.count.to_string()),
                    )
            })),
    )
}

fn hover_action_bar(m: &MessageRow, cards: &Cards, cx: &App) -> Option<impl IntoElement + use<>> {
    let id = m.id?;
    let (muted, fg, secondary_color, popover_color) = {
        let theme = cx.theme();
        (
            theme.muted_foreground,
            theme.foreground,
            theme.secondary,
            theme.popover,
        )
    };
    let key_str = m.key.clone();
    let reacted_set: FxHashSet<&str> = m
        .reactions
        .iter()
        .filter(|r| r.reacted)
        .map(|r| r.emoji.as_ref())
        .collect();
    let mut bar = div()
        .id(SharedString::from(format!("msg-actions-{key_str}")))
        .flex()
        .items_center()
        .gap(u(2.))
        .px(u(4.))
        .py(u(2.))
        .rounded(u(crate::scale::CONTROL_RADIUS))
        .shadow(ui::popover_shadow(cx))
        .bg(popover_color)
        .opacity(0.)
        .group_hover(SharedString::from(format!("msg-row-{key_str}")), |s| {
            s.opacity(1.)
        });
    for (ix, &emoji) in HOVER_REACTIONS.iter().enumerate() {
        let active = !reacted_set.contains(emoji);
        let on_change = cards.on_change.clone();
        bar = bar.child(
            div()
                .id(SharedString::from(format!("quick-react-{key_str}-{ix}")))
                .size(u(22.))
                .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .cursor_pointer()
                .hover(move |s| s.bg(secondary_color))
                .on_click(move |_, window, cx| {
                    on_change(
                        id,
                        MessageChange::React {
                            emoji: emoji.to_owned(),
                            active,
                        },
                        window,
                        cx,
                    );
                })
                .child(emoji),
        );
    }
    let on_pick_react = cards.on_change.clone();
    bar = bar.child(
        div()
            .id(SharedString::from(format!("quick-react-more-{key_str}")))
            .size(u(22.))
            .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(muted)
            .hover(move |s| s.bg(secondary_color).text_color(fg))
            .tooltip(|_, cx| ui::tooltip("Add reaction", cx))
            .on_mouse_down(gpui_kit::MouseButton::Left, move |ev, window, cx| {
                cx.stop_propagation();
                on_pick_react(
                    id,
                    MessageChange::OpenReactionPicker(ev.position),
                    window,
                    cx,
                );
            })
            .child(Icon::new(IconName::FaceGrinning).size(u(ICON_XS))),
    );
    let on_reply = cards.on_change.clone();
    Some(
        bar.child(
            div()
                .id(SharedString::from(format!("quick-reply-{key_str}")))
                .size(u(22.))
                .rounded(u(ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.)))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |s| s.bg(secondary_color).text_color(fg))
                .tooltip(|_, cx| ui::tooltip("Reply", cx))
                .on_click(move |_, window, cx| {
                    on_reply(id, MessageChange::Reply, window, cx);
                })
                .child(Icon::new(IconName::Reply).size(u(ICON_XS))),
        ),
    )
}

/// Passed to every view rather than installed as the default, which the kit's theme rewrites on
/// each change.
fn chat_text_style(cx: &App, bubble_pad_x: f32) -> TextViewStyle {
    const INLINE_CODE_PAD: f32 = 4.;
    let theme = cx.theme();
    let radius = u(ui::filled_radius(BUBBLE_RADIUS, BORDER + bubble_pad_x));
    let mut code = StyleRefinement::default()
        .rounded(radius)
        .px(u(10.))
        .py(u(6.))
        .max_h(u(300.));
    code.overflow.y = Some(gpui_kit::Overflow::Scroll);
    let body = device_in(BODY_TEXT_SIZE, cx);
    TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_selection(theme.selection)
        .with_code_background(theme.muted)
        .with_border(theme.border)
        .with_paragraph_gap(rems(0.25))
        .with_heading(move |level| {
            let scale = match level {
                1 => 1.4,
                2 => 1.25,
                3 => 1.12,
                _ => 1.,
            };
            StyleRefinement::default().text_size(body * scale)
        })
        .with_code_block(code)
        .with_inline_code(HighlightStyle {
            background_color: Some(theme.accent),
            ..Default::default()
        })
        .with_inline_code_style(StyleRefinement::default().px(u(INLINE_CODE_PAD)).rounded(u(
            ui::nested_radius(crate::scale::CONTROL_RADIUS, INLINE_CODE_PAD),
        )))
        .with_table(StyleRefinement::default().rounded(radius))
        .with_table_head(
            StyleRefinement::default()
                .bg(theme.table_head)
                .text_color(theme.table_head_foreground),
        )
        .with_table_row_hover(theme.table_hover)
        .with_dark(cx.theme().is_dark())
}

fn message_meta(m: &MessageRow, muted: Hsla) -> gpui_kit::Div {
    MetaRoom::of(m).shape(
        muted,
        m.pending.map(|p| pending_mark(&m.key, p, muted)),
        true,
    )
}

/// Copy takes what is selected, which the menu reads as it opens: a click on the menu clears it.
/// The kit tells a link only when the right button is released, after the menu is built, so
/// there is no link item. Edit and Delete are for `mine`, one of this Member's sent Messages.
fn message_menu(
    text: SharedString,
    msg_id: Option<MessageId>,
    mine: bool,
    on_change: ChangeMessage,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let selected = TextSelection::selected_text(window, cx);
        let mut menu = menu_frame(menu, window);
        if !selected.is_empty() {
            menu = menu.item(
                menu_item("menu-copy", copy::COPY)
                    .on_click(move |_, _, cx| clipboard::copy_text(selected.clone(), cx)),
            );
        }
        if !text.is_empty() {
            let text = text.clone();
            menu = menu.item(
                menu_item("menu-copy-message", copy::COPY_MESSAGE)
                    .on_click(move |_, _, cx| clipboard::copy_text(text.to_string(), cx)),
            );
        }
        if let Some(id) = msg_id {
            let on_reply = on_change.clone();
            menu = menu.item(
                menu_item("menu-reply", "Reply")
                    .on_click(move |_, window, cx| on_reply(id, MessageChange::Reply, window, cx)),
            );
            if mine {
                for (item, label, change) in [
                    ("menu-edit", copy::EDIT_MESSAGE, MessageChange::Edit),
                    ("menu-delete", copy::DELETE_MESSAGE, MessageChange::Delete),
                ] {
                    let on_change = on_change.clone();
                    menu =
                        menu.item(menu_item(item, label).on_click(move |_, window, cx| {
                            on_change(id, change.clone(), window, cx)
                        }));
                }
            }
        }
        menu
    }
}

fn pending_mark(key: &SharedString, p: Pending, muted: Hsla) -> AnyElement {
    match p {
        Pending::Waiting => div()
            .id(SharedString::from(format!("{key}-waiting")))
            .flex()
            .child(
                Icon::new(IconName::Clock)
                    .size(u(ICON_XS))
                    .text_color(muted),
            )
            .tooltip(|_, cx| ui::tooltip(copy::WAITING_TO_SEND, cx))
            .test_support()
            .into_any_element(),
        Pending::Sending => {
            let fade = Duration::from_millis(250);
            let total = SENDING_MARK_AFTER + fade;
            let from = SENDING_MARK_AFTER.as_secs_f32() / total.as_secs_f32();
            div()
                .id(SharedString::from(format!("{key}-sending")))
                .flex()
                .child(
                    div()
                        .flex()
                        .child(
                            Spinner::new()
                                .icon(IconName::LoaderCircle)
                                .size(u(ICON_XS))
                                .color(muted),
                        )
                        .with_animation(
                            SharedString::from(format!("{key}-sending-in")),
                            Animation::new(total),
                            move |d, delta| d.opacity(((delta - from) / (1. - from)).clamp(0., 1.)),
                        ),
                )
                .tooltip(|_, cx| ui::tooltip(copy::SENDING, cx))
                .test_support()
                .into_any_element()
        }
    }
}
