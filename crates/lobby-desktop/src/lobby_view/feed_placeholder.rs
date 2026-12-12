//! The feed before it has Messages: the skeleton while the newest page loads, the invite of a new
//! Lobby, a Lobby not reached yet, and the calm empty state.

use gpui_kit::{
    AnyElement, App, Corners, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, WeakEntity, assets::IconName, div,
    prelude::FluentBuilder as _, relative, rems,
};

use super::LobbyView;
use crate::components::{
    Avatar, AvatarSize, BODY_LINE_HEIGHT, BODY_TEXT_SIZE, BORDER, ConnectionAction,
    ConnectionNotice, ICON_SM, IconDisc, feed::feed_chip, nested_radius,
};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::{self, Icon, Skeleton};

const EMPTY_TEXT_MAX: f32 = 420.;

/// The invite's address box, the padding at its Copy button's sides and the button's corners.
const INVITE_PAD: f32 = 4.;
const COPY_RADIUS: f32 = nested_radius(crate::scale::CONTROL_RADIUS, BORDER + INVITE_PAD);

/// Skeleton rows while the newest page loads, sized like the real ones so nothing jumps. The
/// first Member alone in a new Lobby gets the invite instead: the Lobby's address with a Copy
/// button. Not `roomy`: a watched Screen Share fills the column.
#[allow(clippy::too_many_arguments)]
pub(crate) fn feed_placeholder(
    history: &lobby_client::History,
    lobby: &str,
    invite: Option<SharedString>,
    copied: bool,
    unreached: Option<(Hsla, ConnectionNotice)>,
    roomy: bool,
    view: WeakEntity<LobbyView>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let loading = matches!(
        history,
        lobby_client::History::Loading | lobby_client::History::NotLoaded
    );
    if let Some((color, notice)) = unreached.filter(|_| loading) {
        return unreached_lobby(lobby, color, &notice, view, cx);
    }
    if loading {
        return loading_rows(cx);
    }
    let lobby = if lobby.is_empty() { "the Lobby" } else { lobby };
    if let Some(address) = invite {
        return invite_people(lobby, address, copied, view, cx);
    }
    if !roomy {
        return hello_note(lobby, muted);
    }
    empty_state(
        "feed-empty",
        IconDisc::new(IconName::MessageCircle, 48.).hello("feed-empty-hello"),
        lobby_client::copy::NO_MESSAGES_YET.to_owned(),
        lobby_client::copy::say_hello(lobby),
        None,
        cx,
    )
}

/// A Lobby not reached since it was opened: its mark, and what the Notification Center's
/// connection entry says, in the same words and with the same buttons.
pub(super) fn unreached_lobby(
    lobby: &str,
    color: Hsla,
    notice: &ConnectionNotice,
    view: WeakEntity<LobbyView>,
    cx: &App,
) -> AnyElement {
    let button = |action: ConnectionAction, primary: bool, enabled: bool| {
        let view = view.clone();
        let id = format!("feed-{}", action.id());
        ui::Button::new(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .variant(ui::Variant::Other)
            .size(ui::Size::Bar)
            .label(action.label())
            .when(action != ConnectionAction::ChangeLobby, |b| {
                b.icon(IconName::RotateCw)
            })
            .disabled(!enabled)
            .loading(primary && !enabled)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |v, cx| v.connection_action(action, window, cx));
            })
    };
    let buttons = div()
        .flex()
        .gap_2()
        .children(
            notice
                .action
                .map(|a| button(a, true, notice.action_enabled)),
        )
        .children(notice.secondary.map(|a| button(a, false, true)));
    empty_state(
        "feed-unreached",
        Avatar::lobby(lobby.to_owned(), color).size(AvatarSize::Hero),
        notice.title.to_string(),
        notice.detail.to_string(),
        Some(empty_content().child(buttons)),
        cx,
    )
}

/// The rows' own geometry, so the Messages land where the skeleton was.
pub(super) fn loading_rows(cx: &App) -> AnyElement {
    use crate::components::feed::{BUBBLE_PAD_X, BUBBLE_PAD_Y, GROUP_GAP, PAGE_FOOT_ROOM};
    div()
        .id("feed-loading")
        .size_full()
        .flex()
        .flex_col()
        .justify_end()
        .pb(u(PAGE_FOOT_ROOM))
        .px(u(ui::PAGE_INSET))
        .children([0.55_f32, 0.8, 0.4].into_iter().enumerate().map(|(i, w)| {
            let words = ui::Surface::Message
                .div(Corners::all(ui::CHAT_RADIUS), cx)
                .border_color(gpui_kit::white().opacity(0.08))
                .w(relative(w * 0.9))
                .px(u(BUBBLE_PAD_X))
                .py(u(BUBBLE_PAD_Y));
            div()
                .id(SharedString::from(format!("feed-skeleton-row-{i}")))
                .w_full()
                .pt(u(GROUP_GAP))
                .child(
                    words
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(u(14. * 1.25))
                                .flex()
                                .items_center()
                                .child(Skeleton::new().h(u(10.)).w(u(96.))),
                        )
                        .child(
                            div()
                                .h(u(BODY_LINE_HEIGHT))
                                .flex()
                                .items_center()
                                .child(Skeleton::new().h(u(12.)).w(relative(1.))),
                        ),
                )
                .test_support()
        }))
        .into_any_element()
}

fn invite_people(
    lobby: &str,
    address: SharedString,
    copied: bool,
    view: WeakEntity<LobbyView>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (border, background, fg) = (theme.border, theme.background, theme.foreground);
    empty_state(
        "feed-invite",
        IconDisc::new(IconName::UserPlus, 48.).accent(theme.info),
        format!("Invite people to {lobby}"),
        "Send them this address. Their requests to join show up under the bell.".to_owned(),
        Some(
            empty_content().max_w(u(420.)).child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr(u(INVITE_PAD))
                    .py(u(INVITE_PAD))
                    .rounded(u(crate::scale::CONTROL_RADIUS))
                    .border_1()
                    .border_color(border)
                    .bg(background)
                    .child(
                        div()
                            .debug_selector(|| "invite-address".into())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_left()
                            .text_color(fg)
                            .child(address),
                    )
                    .child(
                        ui::Button::new("copy-invite")
                            .size(ui::Size::Bar)
                            .rounded(u(COPY_RADIUS))
                            .when(!copied, |b| b.variant(ui::Variant::Other))
                            .icon(if copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .label(if copied { "Copied" } else { "Copy" })
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |v, cx| v.copy_invite(cx));
                            }),
                    ),
            ),
        ),
        cx,
    )
}

/// One line, while a watched Screen Share takes the column.
fn hello_note(lobby: &str, muted: Hsla) -> AnyElement {
    div()
        .id("feed-empty")
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_end()
        .px_6()
        .pb_2()
        .child(
            feed_chip()
                .id("feed-empty-note")
                .max_w_full()
                .flex()
                .items_center()
                .gap_1p5()
                .text_sm()
                .text_color(muted)
                .child(
                    Icon::new(IconName::MessageCircle)
                        .size(u(ICON_SM))
                        .text_color(muted),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(lobby_client::copy::say_hello(lobby)),
                )
                .test_support(),
        )
        .test_support()
        .into_any_element()
}

fn empty_content() -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .items_center()
        .max_w(rems(24.))
        .gap_2p5()
        .text_sm()
}

fn empty_state(
    id: &'static str,
    media: impl IntoElement,
    title: String,
    description: String,
    content: Option<gpui_kit::Div>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let header = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .items_center()
        .max_w(u(EMPTY_TEXT_MAX))
        .gap_2()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .mb_1()
                .child(media),
        )
        .child(
            div()
                .max_w_full()
                .min_w_0()
                .w_full()
                .flex()
                .justify_center()
                .line_clamp(2)
                .whitespace_normal()
                .text_base()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(feed_chip().max_w_full().child(title)),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .justify_center()
                .whitespace_normal()
                .text_color(theme.muted_foreground)
                .text_size(u(BODY_TEXT_SIZE))
                .line_height(u(BODY_LINE_HEIGHT))
                .child(feed_chip().max_w_full().child(description)),
        );
    let body = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .items_center()
        .flex_1()
        .justify_center()
        .gap_4()
        .px_6()
        .rounded(u(crate::scale::CONTROL_RADIUS))
        .text_center()
        .text_color(theme.foreground)
        .child(header)
        .children(content);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size_full()
        .flex()
        .flex_col()
        .child(body)
        .test_support()
        .into_any_element()
}
