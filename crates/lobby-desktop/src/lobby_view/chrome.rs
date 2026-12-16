//! The Lobby view's title bar: Lobby switcher and optional sidebar expand button on the left;
//! update pill, Notification Center bell and Settings cog on the right.

use std::rc::Rc;

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div,
};
use lobby_client::{Issue, LobbyState};

use super::place::{MembersAt, Placed};
use super::{LobbyView, LobbyViewEvent, forward};
use crate::components::{
    AppTitleBar, BarButton, LobbySwitcher, NotificationBell, connection_notice, notification_rows,
};
use crate::lobby_icons::icons_of;
use crate::ui::{self, IconName};

impl LobbyView {
    pub(super) fn title_bar(
        &mut self,
        state: &LobbyState,
        placed: &Placed,
        window: &Window,
        cx: &Context<Self>,
    ) -> AppTitleBar {
        let origin = self.session.read(cx).origin().cloned();
        let lobby_name: SharedString = self.lobby_name(cx).into();
        let (switcher_entries, switcher_current) = {
            let lobbies = self.lobbies.read(cx);
            let current = origin
                .as_ref()
                .map(|o| lobbies.switcher_current(o, Some(&lobby_name)));
            (lobbies.switcher_entries(origin.as_ref()), current)
        };
        self.bar_lobby = switcher_current.clone();
        let notice = connection_notice(state, &lobby_name, self.last_connected.as_deref());
        if state.phase == lobby_client::Phase::ProtocolMismatch {
            crate::updates::AppUpdates::lobby_is_newer(cx);
        }
        let ctx = self.action_context(cx);
        let rows = notification_rows(self.issues.read(cx), ctx);
        let unseen = self.issues.read(cx).unseen();
        let bell = {
            let lobby = cx.weak_entity();
            NotificationBell::new(
                rows,
                unseen,
                Rc::new(move |kind, window, cx| match kind {
                    Some(kind) => {
                        let _ = lobby.update(cx, |v, cx| v.dismiss(kind, window, cx));
                    }
                    None => {
                        let _ = lobby.update(cx, |v, cx| {
                            v.command(crate::commands::Id::NotificationsClear, window, cx)
                        });
                    }
                }),
                self.center_open,
                forward(cx, |v: &mut Self, open, window, cx| {
                    if v.center_open != open {
                        v.command(crate::commands::Id::NotificationsToggle, window, cx);
                    }
                }),
                forward(cx, |v: &mut Self, issue: Issue, window, cx| {
                    v.notification_action(&issue, window, cx)
                }),
            )
            .decisions(self.decisions(cx), {
                let lobby = cx.weak_entity();
                Rc::new(move |id, what, window, cx| {
                    let _ = lobby.update(cx, |v, cx| v.decide(id, what, window, cx));
                })
            })
            .connection(
                notice,
                forward(cx, |v: &mut Self, action, window, cx| {
                    v.connection_action(action, window, cx)
                }),
            )
        };
        let switcher = LobbySwitcher::new(
            switcher_current,
            switcher_entries,
            forward(cx, |_: &mut Self, pick, _, cx| {
                cx.emit(LobbyViewEvent::Switch(pick))
            }),
        )
        .icons(icons_of(self.icons.clone()))
        .emotes_enabled(state.capabilities.emotes_7tv);
        let updates = div().children(
            crate::updates::AppUpdates::bar_control(window, cx)
                .map(|pill| pill.icon_only(placed.narrow && self.page.is_none())),
        );
        let settings = BarButton::settings(self.page.is_some(), {
            let lobby = cx.weak_entity();
            move |_, cx| {
                let _ = lobby.update(cx, |v, cx| {
                    cx.emit(if v.page.is_some() {
                        LobbyViewEvent::LeaveSettings
                    } else {
                        LobbyViewEvent::OpenSettings
                    })
                });
            }
        });
        let mut bar = AppTitleBar::new().chrome().left(switcher);
        if !placed.members.on_screen() && state.me.is_some() {
            bar = bar.left(self.members_toggle(placed.members, cx));
        }
        bar.right(updates)
            .right(bell)
            .right(settings)
            .narrow(placed.narrow && self.page.is_none())
    }

    /// The sidebar expand button for a member list that is not docked: put away, or folded in a
    /// narrow window. Put away, it brings the sidebar back; narrow, it unfolds the sheet on the
    /// left and is selected while open.
    fn members_toggle(&self, members: MembersAt, cx: &Context<Self>) -> impl IntoElement {
        let open = members != MembersAt::Away && self.members.read(cx).is_open();
        let lobby = cx.weak_entity();
        let button = ui::Button::new("members-toggle")
            .size(ui::Size::Bar)
            .icon(if open {
                IconName::PanelLeftClose
            } else {
                IconName::PanelLeftOpen
            })
            .accessibility_label("Members")
            .tooltip(if open { "Hide Members" } else { "Show Members" })
            .selected(open)
            .on_click(move |_, window, cx| {
                let _ = lobby.update(cx, |v, cx| {
                    if v.page.is_some() {
                        cx.emit(LobbyViewEvent::LeaveSettings);
                    }
                    v.command(crate::commands::Id::MembersToggle, window, cx);
                });
            });
        BarButton::slot(button, None)
            .debug_selector(|| "members-toggle".into())
            .flex_shrink_0()
    }
}
