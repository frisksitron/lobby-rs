//! Commands whose state belongs to the Lobby view. Session rules stay in Session intents.

use gpui::{App, Context, Window};
use lobby_client::{Intent, OwnerAction, Volume};

use super::{LobbyView, MembersAt, SIDE_ID, SIDEBAR_STEP};
use crate::commands::{Args, Call, Id};
use crate::components::Sharer;
use crate::shell::Refused;

impl LobbyView {
    pub(crate) fn composer_focused(&self, window: &Window, cx: &App) -> bool {
        self.composer.read(cx).focused(window, cx)
    }

    pub(crate) fn command(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(problem) = self.run_command(Call::new(id, Args::None), window, cx) {
            tracing::debug!(%problem, "control command unavailable");
        }
    }

    pub(crate) fn run_command(
        &mut self,
        call: Call,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Refused> {
        use Id::*;
        if let Some(format) = call.id.format() {
            self.composer
                .update(cx, |v, cx| v.format(format, window, cx));
            return Ok(());
        }
        match call.id {
            VoiceJoin => self.join_voice(window, cx),
            VoiceLeave => self.leave_voice(window, cx),
            VoiceMute => self.toggle_mute(cx),
            VoiceDeafen => self.toggle_deafen(cx),
            VoiceStats => self.open_voice_stats(window, cx),
            ShareStart => {
                if !self.session.read(cx).state().is_some_and(|state| {
                    matches!(crate::components::voice_bar_model(state),
                        crate::components::VoiceBarModel::InVoice(voice)
                            if voice.can_share
                                && crate::components::voice::share_start_enabled(&voice.share, voice.reconnecting))
                }) {
                    return Err(Refused::State("Screen Share is not available now."));
                }
                self.open_picker(window, cx);
            }
            ShareStop => self.stop_share(window, cx),
            SharePreview => {
                self.show_share(Sharer::mine(), window, cx);
            }
            Watch => {
                let Args::Member(name) = call.args else {
                    return Err(Refused::State("Give watch.start a Member name."));
                };
                let user = self.member_named(&name, cx)?;
                let sharer = super::sharers(self.session.read(cx).state().ok_or(Refused::Lobby)?)
                    .into_iter()
                    .find(|s| s.whose == crate::components::Whose::Member(user.clone()))
                    .ok_or(Refused::State("That Member has no Screen Share to Watch."))?;
                self.show_share(sharer, window, cx);
            }
            Unwatch => self.close_viewer(window, cx),
            Fullscreen => {
                if self.viewing.shown().is_none() {
                    return Err(Refused::State(
                        "Open a Screen Share before using fullscreen.",
                    ));
                }
                self.toggle_fullscreen(window, cx);
            }
            Drawing => {
                let state = self.session.read(cx).state().ok_or(Refused::Lobby)?;
                if !state.capabilities.ink {
                    return Err(Refused::State(lobby_client::copy::CAP_INK_UNSUPPORTED));
                }
                if self.drawing_blocked().is_some() {
                    return Err(Refused::State("Your screen is not ready for drawing."));
                }
                let share =
                    state
                        .me
                        .as_ref()
                        .and_then(|me| state.share_of(me))
                        .ok_or(Refused::State(
                            "Start a Screen Share before letting others draw.",
                        ))?;
                self.set_drawing(!state.may_draw(share.share_id), cx);
            }
            Pen => {
                let shown = self
                    .viewing
                    .shown()
                    .ok_or(Refused::State("Watch a Screen Share first."))?;
                let state = self.session.read(cx).state().ok_or(Refused::Lobby)?;
                let allowed = shown
                    .whose(state)
                    .and_then(|whose| super::ink::share_of(state, &whose))
                    .is_some_and(|share| state.may_draw(share.share_id));
                if shown.own || !allowed {
                    return Err(Refused::State("This Screen Share is not open for drawing."));
                }
                self.toggle_pen(cx);
            }
            MembersToggle => match self.placed(window, cx).members {
                MembersAt::Away => self.bring_members_back(cx),
                MembersAt::OnScreen { .. } => {
                    self.lobbies
                        .update(cx, |l, cx| l.set_node_away(SIDE_ID, true, cx));
                }
                MembersAt::Sheet => {
                    self.members
                        .update(cx, |m, cx| m.set_open(!m.is_open(), window, cx));
                    cx.notify();
                }
            },
            MembersLeft => self.step_members(-SIDEBAR_STEP, window, cx),
            MembersRight => self.step_members(SIDEBAR_STEP, window, cx),
            Dnd => {
                let on = !self.session.read(cx).dnd();
                self.session
                    .update(cx, |s, cx| s.dispatch(Intent::SetDnd(on), cx));
            }
            MemberRemove | MemberTransfer | MemberVolume => {
                let (name, volume) = match call.args {
                    Args::Member(name) => (name, None),
                    Args::MemberVolume(name, percent) => (name, Some(Volume::new(percent))),
                    _ => return Err(Refused::State("Give this command a Member name.")),
                };
                let user = self.member_named(&name, cx)?;
                self.members.update(cx, |m, cx| {
                    if let Some(volume) = volume {
                        m.set_member_volume(&user, volume, cx);
                        Ok(())
                    } else {
                        m.command_owner(
                            &user,
                            if call.id == MemberRemove {
                                OwnerAction::Remove
                            } else {
                                OwnerAction::MakeOwner
                            },
                            window,
                            cx,
                        )
                    }
                })?;
            }
            Vouch | Decline | UndoDecline => {
                let Args::Member(name) = call.args else {
                    return Err(Refused::State("Give this command the requested name."));
                };
                let rows = self.decisions(cx);
                let mut matches = rows
                    .iter()
                    .filter(|r| r.username.as_str().eq_ignore_ascii_case(&name));
                let row = matches
                    .next()
                    .ok_or(Refused::State("No Ask to Join has that requested name."))?;
                if matches.next().is_some() {
                    return Err(Refused::State(
                        "Several requests have that name. Use the Center.",
                    ));
                }
                self.command_decide(row.id.clone(), call.id, window, cx);
            }
            ComposerFocus => self.focus_composer(window, cx),
            ComposerAttach => self.composer.update(cx, |v, cx| v.pick_files(window, cx)),
            ComposerResend => {
                if !self.composer.read(cx).can_resend(cx) {
                    return Err(Refused::State("There is no failed Message to send again."));
                }
                self.composer.update(cx, |v, cx| v.send_again(window, cx));
            }
            DraftRetry | DraftRemove => {
                let Args::Place(place) = call.args else {
                    return Err(Refused::State("Give this command an attachment's place."));
                };
                let id = self
                    .session
                    .read(cx)
                    .state()
                    .and_then(|s| s.drafts.items().get(place.saturating_sub(1)).map(|d| d.id))
                    .ok_or(Refused::State(
                        "No attachment has that place in the composer.",
                    ))?;
                self.composer
                    .update(cx, |c, cx| c.command_draft(id, call.id, cx));
            }
            FeedOlder => self.load_older(cx),
            FeedLatest => self.feed.update(cx, |f, cx| f.jump(cx)),
            FeedSearch => self.toggle_search(window, cx),
            NotificationsToggle => self.set_center_open(!self.center_open, window, cx),
            NotificationsClear => {
                self.issues.update(cx, |c, cx| c.clear(cx));
                crate::ui::WindowExt::clear_notifications(window, cx);
            }
            ConnectionRetry => {
                self.session
                    .update(cx, |s, cx| s.dispatch(Intent::RetryNow, cx));
            }
            _ => return Err(Refused::State("That command needs the Lobby window.")),
        }
        Ok(())
    }

    fn member_named(&self, name: &str, cx: &App) -> Result<lobby_protocol::UserId, Refused> {
        self.session
            .read(cx)
            .state()
            .and_then(|s| {
                s.members
                    .iter()
                    .find(|(_, m)| m.username.as_str().eq_ignore_ascii_case(name))
                    .map(|(id, _)| id.clone())
            })
            .ok_or_else(|| Refused::Member(name.into()))
    }
}
