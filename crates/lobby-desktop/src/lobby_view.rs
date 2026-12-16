mod body;
mod chrome;
mod commands;
mod composer;
mod decisions;
mod feed_placeholder;
mod feed_view;
mod ink;
mod member_list;
mod member_motion;
mod members;
mod notifications;
mod overlay;
pub mod place;
mod search;
mod share;
mod toasts;
mod voice;

use std::{cell::RefCell, rc::Rc, sync::Weak, time::Duration};

use gpui::{
    Anchor, AnyElement, AnyView, App, AppContext as _, Bounds, ClipboardItem, Context,
    DragMoveEvent, Entity, EventEmitter, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString,
    StyleRefinement, Styled, Subscription, Task, Window, canvas, deferred, div, point,
    prelude::FluentBuilder as _,
};
use lobby_client::{
    Intent, Issue, IssueKind, LobbyState, Phase, SevenTvClient, UiEffect, Volume, local_time,
};
use lobby_protocol::{AccessRequestId, Attachment, Member, MessageId, UnixMs, UserId};
use std::collections::{BTreeMap, BTreeSet, HashSet};

use composer::composer_placeholder;
pub use composer::{ComposerEvent, ComposerView, RESTORE_AFTER_PAUSE};
pub(crate) use feed_placeholder::feed_placeholder;
pub use feed_view::FeedView;
pub use member_list::{MemberGroups, OpenPanel, member_groups, sharers};
pub use members::{MemberList, MembersEvent, MembersPlace, unfolded_sheet};
pub(crate) use place::page_corner;
pub use place::{
    FOLDED_SHEET_W, MAIN_MIN, MembersAt, NARROW_BELOW, SIDE_ID, SIDEBAR_MAX, SIDEBAR_MIN,
    SIDEBAR_SLIM_W, SIDEBAR_STEP, SIDEBAR_W,
};
pub use share::{ESC_HINT_FOR, Esc, Picker, Shown, Viewing};
pub use toasts::toast_margin;
pub(crate) use toasts::{connection_toast, issue_toast};
pub use voice::VoiceDevices;

use crate::scale::{design_viewport, device, u, window_scale};
use crate::{
    auth::busy_screen,
    components::attachments::dialog_width,
    components::{
        ActionContext, AppTitleBar, AttachmentDialog, Callback, CardAction, ConnectionNotice,
        ContentColumn, EmoteImages, EmotePick, EmotePickAction, EmotePickerEvent, EmotePickerView,
        LobbySwitcher, MediaImages, MessageChange, PICKER_PAD, PICKER_RADIUS, PICKER_WIDTH,
        SwitcherCurrent, SwitcherPick, TITLE_BAR_HEIGHT, TypingLine, VoiceBarActions,
        VoiceBarModel, VoiceStatsDialog, connection_notice, open_emote_manager, voice_bar_model,
    },
    issues::IssueCenter,
    lobbies::Lobbies,
    lobby_icons::LobbyIcons,
    session_entity::{SessionEntity, SessionUiEvent},
    ui::{
        self, ActiveTheme as _, Align, GlobalState, POPUP_PRIORITY, Placement, Positioner,
        SliderEvent, SliderState, TestSupportExt as _, Theme, WindowExt as _, dialog,
        motion::{Reveal, Side},
    },
};

/// A child's callback that reaches the view `cx` belongs to while it lives.
fn forward<V: 'static, A: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, A, &mut Window, &mut Context<V>) + 'static,
) -> Callback<A> {
    let this = cx.weak_entity();
    Rc::new(move |a, window, cx| {
        let _ = this.update(cx, |v, cx| f(v, a, window, cx));
    })
}

/// A click on Share Screen this soon after Voice connected is the second half of a double-click
/// on Join Voice, which stood in the same place.
pub const SHARE_SETTLE: Duration = Duration::from_millis(500);

const COPIED_FOR: Duration = Duration::from_millis(1500);
/// The window height, in design pixels, below which the empty feed is one line: the icon, title
/// and description no longer fit between the title bar and the composer.
const EMPTY_STATE_MIN_H: f32 = 300.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyViewEvent {
    ChangeLobby,
    Switch(SwitcherPick),
    SignOut,
    OpenSettings,
    /// The Members button was pressed under the Settings page: the page gives way to them.
    LeaveSettings,
}

fn voice_active(state: &LobbyState) -> bool {
    matches!(voice_bar_model(state), VoiceBarModel::InVoice(_))
}

fn saved_or_live_name(
    session: &Entity<SessionEntity>,
    lobbies: &Entity<Lobbies>,
    cx: &App,
) -> String {
    let session = session.read(cx);
    let Some(origin) = session.origin() else {
        return String::new();
    };
    let live = session
        .state()
        .and_then(|s| s.lobby.as_ref())
        .map(|l| l.name.as_str());
    lobbies
        .read(cx)
        .name_or(origin, live)
        .unwrap_or_default()
        .to_owned()
}

type CachedInkAuthors = (
    Weak<BTreeMap<UserId, Member>>,
    crate::components::share::ink::InkAuthors,
);

#[derive(Clone, Copy)]
enum EmotePickerAnchor {
    Above(Bounds<Pixels>),
    Near(Point<Pixels>),
}

#[derive(Clone)]
struct OpenEmotePicker {
    view: Entity<EmotePickerView>,
    anchor: EmotePickerAnchor,
    is_composer: bool,
}

pub struct LobbyView {
    session: Entity<SessionEntity>,
    issues: Entity<IssueCenter>,
    lobbies: Entity<Lobbies>,
    devices: VoiceDevices,
    pub composer: Entity<ComposerView>,
    pub members: Entity<MemberList>,
    /// The docked member sidebar and its drag handle, drawn cached.
    sidebar: Entity<body::Sidebar>,
    pub feed: Entity<FeedView>,
    pub search: Entity<search::SearchBar>,
    /// Target Message still being fetched via older pages after a reply-quote or search click.
    pending_jump: Option<(MessageId, usize)>,
    /// The decoded attachment images: one owner, which frees their atlas tiles.
    pub images: Entity<MediaImages>,
    /// Decoded 7TV emote images shared across Lobbies.
    emotes: Entity<EmoteImages>,
    seventv: SevenTvClient,
    /// The saved Lobbies' icons, for the title bar's switcher.
    icons: Entity<LobbyIcons>,
    pub attachment_dialog: Option<(Entity<AttachmentDialog>, dialog::DialogId)>,
    pub voice_stats: Option<(Entity<VoiceStatsDialog>, dialog::DialogId)>,
    pub viewing: Viewing,
    /// Playback volume slider for watched Screen Share audio (0..=200 %).
    pub(super) share_volume: Entity<SliderState>,
    pub(super) share_volume_before_mute: Volume,
    /// The share asked for (its Intent's number), until the Session has taken it.
    share_asked: Option<u64>,
    /// Held by the fullscreen overlay, so its Esc is heard wherever the focus was.
    fullscreen_focus: FocusHandle,
    /// Where the emote picker popover is anchored.
    emote_picker: Option<OpenEmotePicker>,
    /// Kept while closing so the fade-out draws the same picker where it last stood.
    emote_picker_drawn: Option<OpenEmotePicker>,
    emote_picker_sub: Option<Subscription>,
    pub picker: Option<Picker>,
    /// A page that takes the place of the body under the title bar (Settings). The feed and the
    /// composer stay as they were.
    page: Option<AnyView>,
    /// Where a drag took the sidebar's right edge while it goes on.
    grab: Option<body::Grab>,
    last_connected: Option<SharedString>,
    was_connected: bool,
    reconnects: u32,
    /// The phase whose toast was raised, so a state that needs the person toasts once.
    connection_toasted: Option<std::mem::Discriminant<Phase>>,
    history_notified: bool,
    /// Wakes the controls when a Join or unmute cooldown ends.
    waits_timer: Option<Task<()>>,
    pub center_open: bool,
    in_voice_since: Option<std::time::Instant>,
    /// The Lobby the title bar showed at the last render, kept while the Session closes.
    bar_lobby: Option<SwitcherCurrent>,
    /// The Ask to Join toasts on screen, so a request that was handled takes its toast with it.
    decision_toasts: BTreeSet<AccessRequestId>,
    /// Requests this Member acted on, until their rows fold away.
    decisions: BTreeMap<AccessRequestId, decisions::Decision>,
    copied_until: Option<std::time::Instant>,
    copied_timer: Option<Task<()>>,
    /// Over the monitor or window this Member shares, while they share one.
    overlay: Option<overlay::Overlay>,
    /// Cached ink palette keyed by the current Members map pointer, so watching a share does not
    /// re-sort all Members on every frame.
    ink_authors_cache: RefCell<Option<CachedInkAuthors>>,
    /// The OS window this view is in, which may be on the shared monitor.
    host_window: Option<crate::host::NativeWindow>,
    /// Last rendered "Jump to latest" pill state (`None` when at bottom, `Some(unseen)` when
    /// scrolled up), so scroll/feed updates only notify `LobbyView` when the pill changes.
    last_jump_pill: Option<usize>,
    /// The ones that belong to the window the view is in ([`Self::bind_window`]).
    window_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<LobbyViewEvent> for LobbyView {}

/// What the Shell shares with every Lobby view it opens.
pub struct Shared {
    pub issues: Entity<IssueCenter>,
    pub lobbies: Entity<Lobbies>,
    pub icons: Entity<LobbyIcons>,
    pub emotes: Entity<EmoteImages>,
    pub seventv: SevenTvClient,
    pub devices: VoiceDevices,
}

impl LobbyView {
    pub fn new(
        session: Entity<SessionEntity>,
        images: Entity<MediaImages>,
        shared: Shared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Shared {
            issues,
            lobbies,
            icons,
            emotes,
            seventv,
            devices,
        } = shared;
        let placeholder = composer_placeholder(&saved_or_live_name(&session, &lobbies, cx));
        let seen_before = session
            .read(cx)
            .origin()
            .and_then(|origin| lobbies.read(cx).seen(origin));
        // Before this view's own observer of the Session, so the rows are synced when it runs.
        let lobby = cx.weak_entity();
        let feed = cx.new(|cx| {
            FeedView::new(
                session.clone(),
                images.clone(),
                emotes.clone(),
                lobby,
                seen_before,
                cx,
            )
        });
        let scroller = feed.read(cx).feed.scroller().clone();
        let composer = cx.new(|cx| {
            ComposerView::new(
                session.clone(),
                lobbies.clone(),
                images.clone(),
                emotes.clone(),
                placeholder,
                window,
                cx,
            )
        });
        composer.update(cx, |c, cx| c.focus(window, cx));
        let voice = VoiceBarActions {
            join: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::VoiceJoin, w, cx)),
            ),
            leave: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::VoiceLeave, w, cx)),
            ),
            mute: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::VoiceMute, w, cx)),
            ),
            deafen: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::VoiceDeafen, w, cx)),
            ),
            share: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::ShareStart, w, cx)),
            ),
            stop_share: Rc::new(
                cx.listener(|this, _, w, cx| this.command(crate::commands::Id::ShareStop, w, cx)),
            ),
        };
        let members = cx
            .new(|cx| MemberList::new(session.clone(), lobbies.clone(), images.clone(), voice, cx));
        let lobby = cx.weak_entity();
        let search = cx.new(|cx| {
            let close_lobby = lobby.clone();
            search::SearchBar::new(
                session.clone(),
                Rc::new(move |window, cx| {
                    let _ = close_lobby.update(cx, |v, cx| {
                        v.focus_composer(window, cx);
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        let sidebar = cx.new(|_| {
            body::Sidebar::new(body::Hands {
                lobby,
                members: members.clone(),
            })
        });
        let mut subscriptions = vec![
            cx.observe_in(&session, window, |this, _, window, cx| {
                this.on_session_changed(window, cx);
            }),
            cx.observe(&issues, |_, _, cx| cx.notify()),
            // The feed's tail is in front of the Member when they scroll back to it, and when
            // the window comes back. Also updates the floating "Jump to latest" pill when its
            // visibility or unseen count changes.
            cx.observe_in(&scroller, window, |this, _, window, cx| {
                this.remember_seen(window, cx);
                this.sync_jump_pill(cx);
            }),
            cx.observe(&feed, |this, _, cx| {
                this.sync_jump_pill(cx);
            }),
            // An image arrived: its card already has its size, so a frame is all it needs.
            cx.observe(&images, |_, _, cx| cx.notify()),
            cx.observe(&icons, |_, _, cx| cx.notify()),
            cx.observe(&lobbies, |_, _, cx| cx.notify()),
            // The bell's "Send again" and the members button follow these two.
            cx.observe(&composer, |_, _, cx| cx.notify()),
            cx.observe(&members, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &session,
                window,
                |this, _, ev: &SessionUiEvent, window, cx| {
                    this.on_effects(ev, window, cx);
                },
            ),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, ev: &ComposerEvent, window, cx| {
                    match ev {
                        ComposerEvent::Notify(issue) => this.notify(issue.clone(), window, cx),
                        ComposerEvent::Dismiss(kind) => this.dismiss(*kind, window, cx),
                        ComposerEvent::Sent => this.feed.update(cx, |f, cx| f.sent(cx)),
                        ComposerEvent::OpenEmotePicker(bounds) => {
                            this.open_composer_emote_picker(*bounds, window, cx)
                        }
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &members,
                window,
                |this, _, ev: &MembersEvent, window, cx| match ev {
                    MembersEvent::Watch(sharer) => {
                        // An unfolded sheet would cover the picture it was just asked for.
                        this.members
                            .update(cx, |m, cx| m.set_open(false, window, cx));
                        this.show(sharer.clone(), window, cx)
                    }
                    MembersEvent::StopWatching => {
                        this.command(crate::commands::Id::Unwatch, window, cx)
                    }
                    MembersEvent::VoiceStats => {
                        this.command(crate::commands::Id::VoiceStats, window, cx)
                    }
                    MembersEvent::SignOut => this.sign_out(cx),
                    MembersEvent::Dnd => this.command(crate::commands::Id::Dnd, window, cx),
                    MembersEvent::Notify(issue) => this.notify(issue.clone(), window, cx),
                    MembersEvent::Folded | MembersEvent::CardClosed => {
                        this.focus_composer(window, cx);
                        cx.notify();
                    }
                },
            ),
        ];
        let initial_share_vol = lobbies.read(cx).settings().share_volume;
        let share_volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(f32::from(Volume::MAX_PERCENT))
                .step(1.)
                .default_value(f32::from(initial_share_vol.percent()))
        });
        let share_volume_before_mute = if initial_share_vol.percent() > 0 {
            initial_share_vol
        } else {
            Volume::DEFAULT
        };
        subscriptions.push(
            cx.subscribe(
                &share_volume,
                |this, _, event: &SliderEvent, cx| match event {
                    SliderEvent::Change(value) => {
                        this.set_share_volume(Volume::new(value.round() as u16), cx);
                    }
                    SliderEvent::Release(_) => {}
                },
            ),
        );
        subscriptions.push(cx.on_release(|this, cx| this.close_overlay(cx)));
        let mut view = Self {
            session,
            issues,
            lobbies,
            devices,
            composer,
            members,
            sidebar,
            feed,
            search,
            pending_jump: None,
            images,
            emotes,
            seventv,
            icons,
            attachment_dialog: None,
            voice_stats: None,
            viewing: Viewing::Nothing,
            share_volume,
            share_volume_before_mute,
            share_asked: None,
            fullscreen_focus: cx.focus_handle(),
            emote_picker: None,
            emote_picker_drawn: None,
            emote_picker_sub: None,
            picker: None,
            page: None,
            grab: None,
            last_connected: None,
            was_connected: false,
            reconnects: 0,
            connection_toasted: None,
            history_notified: false,
            waits_timer: None,
            center_open: false,
            in_voice_since: None,
            bar_lobby: None,
            decision_toasts: BTreeSet::new(),
            decisions: BTreeMap::new(),
            copied_until: None,
            copied_timer: None,
            overlay: None,
            ink_authors_cache: RefCell::new(None),
            host_window: crate::host::NativeWindow::of(window),
            last_jump_pill: None,
            window_subscriptions: Vec::new(),
            _subscriptions: subscriptions,
        };
        view.bind_window(window, cx);
        view
    }

    /// What this view watches on its window, which GPUI keeps on that one window: bound again
    /// when the Shell replaces the window.
    pub fn bind_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_subscriptions = vec![
            cx.observe_window_activation(window, |this, window, cx| {
                this.remember_seen(window, cx);
            }),
            // A move onto or off the shared monitor changes where ink is painted.
            cx.observe_window_bounds(window, |this, _, cx| {
                if this.overlay.is_some() {
                    this.paint_overlay(cx);
                    cx.notify();
                }
            }),
        ];
    }

    /// The window is active now: what the Member has in front of them is seen.
    pub fn window_activated(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.remember_seen(window, cx);
    }

    pub fn lobby_name(&self, cx: &App) -> String {
        saved_or_live_name(&self.session, &self.lobbies, cx)
    }

    pub fn session_entity(&self) -> &Entity<SessionEntity> {
        &self.session
    }

    pub fn issues_center<'a>(&self, cx: &'a App) -> &'a IssueCenter {
        self.issues.read(cx)
    }

    pub fn reconnects(&self) -> u32 {
        self.reconnects
    }

    /// The live connection entry: `None` while the Lobby is calm.
    pub fn connection_notice(&self, cx: &App) -> Option<ConnectionNotice> {
        let state = self.session.read(cx).state()?;
        connection_notice(state, &self.lobby_name(cx), self.last_connected.as_deref())
    }

    fn connected(&self, cx: &App) -> bool {
        self.session
            .read(cx)
            .state()
            .is_some_and(|s| s.phase == Phase::Connected)
    }

    /// What the Member has seen of this Lobby: the newest Message while the feed is at its tail in
    /// the focused window with no page over it. The feed marks what came after it the next time
    /// the Lobby opens. This is the one place that decides "seen".
    fn remember_seen(&self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active()
            || self.page.is_some()
            || !self.feed.read(cx).feed.at_bottom(cx)
        {
            return;
        }
        let session = self.session.read(cx);
        let (Some(origin), Some(newest)) = (
            session.origin().cloned(),
            session.state().and_then(LobbyState::newest_message),
        ) else {
            return;
        };
        #[cfg(target_os = "linux")]
        crate::os_toasts::seen_messages(&origin, cx);
        self.lobbies
            .update(cx, |lobbies, cx| lobbies.set_seen(&origin, newest, cx));
    }

    /// What follows from a Session change outside the render: a share on screen that ended (a
    /// watch, or one's own) closes the viewer, the picker closes once nothing can be shared, and a
    /// failed history load is notified once.
    fn on_session_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_seen(window, cx);
        self.follow_watch(window, cx);
        self.follow_share(window, cx);
        self.settle_vouches(cx);
        self.follow_drawing(cx);
        self.follow_overlay(cx);
        let Some(s) = self.session.read(cx).state() else {
            return;
        };
        let ended = self.viewing.shown().is_some_and(|shown| {
            if shown.own {
                s.share.sharing.is_none()
            } else {
                s.share.watch.is_none()
            }
        });
        let sharing = s.share.sharing.is_some();
        let voice_ok = voice_active(s);
        let connected = s.phase == Phase::Connected;
        let placeholder = composer_placeholder(&self.lobby_name(cx));
        let history_failed = matches!(s.history, lobby_client::History::Failed(_));
        let waits = [s.voice.unmute_after, s.voice.join_after];
        if ended {
            self.release_viewer(window, cx);
        }
        if !sharing {
            self.members.update(cx, |m, cx| m.dismiss_share_hint(cx));
        }
        if !voice_ok {
            self.close_picker(window, cx);
            self.close_voice_stats(window, cx);
            self.in_voice_since = None;
        } else if self.in_voice_since.is_none() {
            self.in_voice_since = Some(cx.background_executor().now());
        }
        if connected != self.was_connected {
            if self.was_connected {
                self.last_connected = Some(local_time(UnixMs::now()).into());
            }
            self.was_connected = connected;
        }
        self.composer
            .update(cx, |c, cx| c.set_placeholder(placeholder, window, cx));
        self.toast_connection(window, cx);
        if history_failed && !self.history_notified {
            self.history_notified = true;
            let issue = Issue::new(IssueKind::HistoryFailed, lobby_client::copy::HISTORY_FAILED);
            self.notify(issue, window, cx);
        } else if !history_failed {
            self.history_notified = false;
        }
        self.arm_waits(waits, cx);
        self.advance_pending_jump(cx);
        self.paint_overlay(cx);
        cx.notify();
    }

    fn arm_waits(&mut self, waits: [Option<std::time::Instant>; 2], cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let next = waits
            .into_iter()
            .chain([self.share_settle_until()])
            .flatten()
            .filter(|at| *at > now)
            .min();
        self.waits_timer = next.map(|at| {
            let timer = cx.background_executor().timer(at - now);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |v, cx| {
                    v.arm_waits(waits, cx);
                    cx.notify();
                });
            })
        });
    }

    pub fn action_context(&self, cx: &App) -> ActionContext {
        ActionContext {
            connected: self.connected(cx),
            can_resend: self.composer.read(cx).can_resend(cx),
        }
    }

    pub fn set_page(&mut self, page: Option<AnyView>, cx: &mut Context<Self>) {
        if page.is_some() {
            self.members.update(cx, |m, cx| m.close_card(cx));
            self.emote_picker = None;
            self.emote_picker_sub = None;
        }
        self.page = page;
        cx.notify();
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.focus(window, cx));
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        tracing::info!("sign out requested");
        cx.emit(LobbyViewEvent::SignOut);
    }

    pub fn copy_invite(&mut self, cx: &mut Context<Self>) {
        let Some(origin) = self.session.read(cx).origin() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(origin.to_string()));
        let until = cx.background_executor().now() + COPIED_FOR;
        self.copied_until = Some(until);
        let timer = cx.background_executor().timer(COPIED_FOR);
        self.copied_timer = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |v, cx| {
                v.copied_until = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn on_effects(&mut self, ev: &SessionUiEvent, window: &mut Window, cx: &mut Context<Self>) {
        for effect in &ev.0.0 {
            match effect {
                UiEffect::Issue(issue) => self.notify(issue.clone(), window, cx),
                UiEffect::Sent { draft } => {
                    self.composer.update(cx, |c, cx| c.sent(draft, window, cx));
                }
                UiEffect::SendFailed { draft, issue } => {
                    self.composer
                        .update(cx, |c, cx| c.restore(draft, window, cx));
                    self.notify(issue.clone(), window, cx);
                }
                UiEffect::SendRecovered { draft } => {
                    self.composer
                        .update(cx, |c, cx| c.recovered(draft, window, cx));
                }
                UiEffect::Reconnected => {
                    self.reconnects += 1;
                    // Voice that ended with the connection: now Rejoin works, so say it again
                    // (once; the Center has kept it all along).
                    let ended = self.rejoin_issue(cx);
                    if let Some(issue) = ended
                        && !self.toasts_held(cx)
                    {
                        let toast = issue_toast(&issue, cx.weak_entity());
                        window.push_notification(toast, cx);
                    }
                }
                // The member list closes the Member Card the owner acted from.
                UiEffect::OwnerActed { .. } => {}
                UiEffect::NeedsAuth(_) | UiEffect::PersistLobby(_) | UiEffect::Left => {}
                // The own Member Card follows its own answers.
                UiEffect::Renamed(_) | UiEffect::NameTaken => {}
                // The Shell owns the sounds: it knows the Settings.
                UiEffect::Sound(_) => {}
                // The Shell owns the OS toast: it knows the window and the tray.
                UiEffect::MessageArrived(_) => {}
                UiEffect::AccessRequested(request) => self.toast_decision(request, window, cx),
                UiEffect::AccessRequestGone(id) => self.drop_decision_toast(id, window, cx),
            }
        }
        cx.notify();
    }

    pub fn open_attachment(
        &mut self,
        attachment: Attachment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<AttachmentDialog> {
        self.close_attachment(window, cx);
        let lobby = cx.weak_entity();
        let images = self.images.clone();
        let title: SharedString = attachment.name.as_str().to_owned().into();
        let view = cx.new(|cx| AttachmentDialog::new(attachment, images, lobby.clone(), cx));
        let body = view.clone();
        let dialog_id = dialog::open(window, cx, move |dialog, window, cx| {
            let lobby = lobby.clone();
            dialog
                .title(title.clone())
                .w(device(dialog_width(design_viewport(window).0), window))
                .child(body.clone())
                .footer(AttachmentDialog::footer(&body, cx))
                .on_close(move |_, window, cx| {
                    let _ = lobby.update(cx, |v, cx| {
                        v.attachment_dialog = None;
                        if !window.last_input_was_keyboard() {
                            v.focus_composer(window, cx);
                        }
                        cx.notify();
                    });
                })
        });
        self.attachment_dialog = Some((view.clone(), dialog_id));
        cx.notify();
        view
    }

    /// A card's menu does what the preview dialog's buttons do. The dialog opens first: it holds
    /// the work's progress, its failure and "Show in folder".
    pub fn attachment_action(
        &mut self,
        attachment: Attachment,
        action: CardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = self.open_attachment(attachment, window, cx);
        dialog.update(cx, |d, cx| match action {
            CardAction::View => {}
            CardAction::Open => d.open(window, cx),
            CardAction::Save => d.save(window, cx),
        });
    }

    /// Edit puts the Message's text in the composer; Delete goes at once, with no question.
    pub fn change_message(
        &mut self,
        id: MessageId,
        change: MessageChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            MessageChange::Edit => {
                let content = self
                    .session
                    .read(cx)
                    .state()
                    .filter(|s| s.may_change(id))
                    .map(|s| s.chat[&id].content.clone());
                if let Some(content) = content {
                    self.composer
                        .update(cx, |c, cx| c.start_edit(id, content, window, cx));
                }
            }
            MessageChange::Delete => {
                self.session
                    .update(cx, |s, cx| s.dispatch(Intent::DeleteMessage(id), cx));
            }
            MessageChange::Reply => {
                let target = self
                    .session
                    .read(cx)
                    .state()
                    .and_then(|s| s.chat.get(&id))
                    .map(|m| {
                        let snippet = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
                        (m.author.username.clone(), snippet)
                    });
                if let Some((author, snippet)) = target {
                    self.composer
                        .update(cx, |c, cx| c.start_reply(id, author, snippet, window, cx));
                }
            }
            MessageChange::React { emoji, active } => {
                self.session.update(cx, |s, cx| {
                    s.dispatch(
                        Intent::SetReaction {
                            message_id: id,
                            emoji,
                            active,
                        },
                        cx,
                    )
                });
            }
            MessageChange::OpenReactionPicker(at) => {
                self.open_reaction_picker(id, at, window, cx);
            }
            MessageChange::JumpTo(target) => {
                self.jump_to_message(target, window, cx);
            }
        }
    }

    pub fn open_emote_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.capabilities.emotes_7tv)
        {
            return;
        }
        open_emote_manager(
            self.session.clone(),
            self.emotes.clone(),
            self.seventv.clone(),
            window,
            cx,
        );
    }

    fn close_emote_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let return_to_composer = self.emote_picker.take().is_some_and(|p| p.is_composer);
        self.emote_picker_sub = None;
        if return_to_composer {
            self.focus_composer(window, cx);
        }
        cx.notify();
    }

    fn show_emote_picker(
        &mut self,
        action: EmotePickAction,
        anchor: EmotePickerAnchor,
        is_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| {
            EmotePickerView::new(
                self.session.clone(),
                self.emotes.clone(),
                action,
                window,
                cx,
            )
        });
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &EmotePickerEvent, window, cx| match ev {
                EmotePickerEvent::Close => this.close_emote_picker(window, cx),
                EmotePickerEvent::Manage => {
                    this.emote_picker = None;
                    this.emote_picker_sub = None;
                    this.open_emote_manager(window, cx);
                    cx.notify();
                }
            },
        );
        let open = OpenEmotePicker {
            view,
            anchor,
            is_composer,
        };
        self.emote_picker_drawn = Some(open.clone());
        self.emote_picker = Some(open);
        self.emote_picker_sub = Some(sub);
        cx.notify();
    }

    fn open_composer_emote_picker(
        &mut self,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.emote_picker.as_ref().is_some_and(|p| p.is_composer) {
            self.close_emote_picker(window, cx);
            return;
        }
        let anchor = match bounds {
            Some(bounds) => EmotePickerAnchor::Above(bounds),
            None => {
                let vp = window.viewport_size();
                EmotePickerAnchor::Near(point(
                    vp.width - device(PICKER_WIDTH + 16., window),
                    vp.height - device(280., window),
                ))
            }
        };
        let composer = self.composer.clone();
        self.show_emote_picker(
            EmotePickAction::Insert(Rc::new(move |pick, window, cx| {
                composer.update(cx, |c, cx| match pick {
                    EmotePick::Emoji(emoji) => c.insert_emoji(emoji, window, cx),
                    EmotePick::SevenTv(emote) => c.insert_emote(&emote, window, cx),
                });
            })),
            anchor,
            true,
            window,
            cx,
        );
    }

    fn open_reaction_picker(
        &mut self,
        message_id: MessageId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reacted: HashSet<String> = self
            .session
            .read(cx)
            .state()
            .and_then(|s| {
                let me = s.me.as_ref()?;
                let msg = s.chat.get(&message_id)?;
                Some(
                    msg.reactions
                        .iter()
                        .filter(|r| r.users.contains(me))
                        .map(|r| r.emoji.as_str().to_owned())
                        .collect(),
                )
            })
            .unwrap_or_default();
        let session = self.session.clone();
        self.show_emote_picker(
            EmotePickAction::React {
                message_id,
                reacted,
                on_react: Rc::new(move |msg_id, emoji, active, _, cx| {
                    session.update(cx, |s, cx| {
                        s.dispatch(
                            Intent::SetReaction {
                                message_id: msg_id,
                                emoji,
                                active,
                            },
                            cx,
                        );
                    });
                }),
            },
            EmotePickerAnchor::Near(at),
            false,
            window,
            cx,
        );
    }

    fn emote_picker_layer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let reveal = Reveal::new("emote-picker", self.emote_picker.is_some(), window, cx);
        if let Some(open) = &self.emote_picker {
            self.emote_picker_drawn = Some(open.clone());
        } else if !reveal.is_drawn() {
            self.emote_picker_drawn = None;
        }
        let open = self.emote_picker_drawn.clone()?;
        let closing = reveal.is_closing();
        let width = PICKER_WIDTH.min((design_viewport(window).0 - 16.).max(240.));
        let side = match open.anchor {
            EmotePickerAnchor::Above(_) => Side::Bottom,
            EmotePickerAnchor::Near(_) => Side::Top,
        };
        let trigger_bounds = match open.anchor {
            EmotePickerAnchor::Above(bounds) => Some(bounds),
            EmotePickerAnchor::Near(_) => None,
        };
        let panel = div()
            .id("emote-picker-popover")
            .debug_selector(|| "emote-picker-popover".into())
            .w(u(width))
            .when(!closing, |panel| {
                panel.on_mouse_down_out(cx.listener(
                    move |this, ev: &MouseDownEvent, window, cx| {
                        // Pressing the composer button itself lets its click toggle the picker.
                        if trigger_bounds.is_some_and(|b| b.contains(&ev.position)) {
                            return;
                        }
                        this.close_emote_picker(window, cx);
                    },
                ))
            });
        let panel = ui::popover_surface(panel, PICKER_RADIUS, cx)
            .p(u(PICKER_PAD))
            .child(open.view)
            .test_support();
        let panel = reveal.apply(panel, side);
        let positioner = match open.anchor {
            EmotePickerAnchor::Above(bounds) => Positioner::side(bounds)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(device(crate::components::COMPOSER_POPOVER_OFFSET, window))
                .margin(device(8., window)),
            EmotePickerAnchor::Near(at) => {
                Positioner::corner(Anchor::TopLeft, at).margin(device(8., window))
            }
        };
        Some(
            deferred(positioner.occlude().child(panel))
                .with_priority(POPUP_PRIORITY)
                .beyond_window()
                .into_any_element(),
        )
    }

    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page.is_some() {
            cx.emit(LobbyViewEvent::LeaveSettings);
        }
        let open = self.search.read(cx).is_open();
        if open {
            self.search
                .update(cx, |bar, cx| bar.close_from_parent(window, cx));
            self.focus_composer(window, cx);
        } else {
            self.search.update(cx, |bar, cx| bar.open(window, cx));
        }
        cx.notify();
    }

    /// Scrolls the feed to `target`, loading older pages (up to 10) if `target` is not yet in
    /// the local feed window.
    pub fn jump_to_message(
        &mut self,
        target: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const MAX_JUMP_PAGES: usize = 10;
        if self.search.read(cx).is_open() {
            self.search
                .update(cx, |bar, cx| bar.close_from_parent(window, cx));
        }
        let loaded = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.chat.contains_key(&target));
        if loaded {
            self.pending_jump = None;
            self.feed
                .update(cx, |f, cx| f.scroll_to_message(target, cx));
            return;
        }
        let can_load_older = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| s.older != lobby_client::Older::Beginning);
        if can_load_older {
            self.pending_jump = Some((target, MAX_JUMP_PAGES));
            self.load_older(cx);
        }
    }

    fn advance_pending_jump(&mut self, cx: &mut Context<Self>) {
        let Some((target, remaining)) = self.pending_jump else {
            return;
        };
        let Some(state) = self.session.read(cx).state() else {
            self.pending_jump = None;
            return;
        };
        if state.chat.contains_key(&target) {
            self.pending_jump = None;
            self.feed
                .update(cx, |f, cx| f.scroll_to_message(target, cx));
        } else if remaining == 0 || state.older == lobby_client::Older::Beginning {
            self.pending_jump = None;
        } else if state.older == lobby_client::Older::Available {
            self.pending_jump = Some((target, remaining - 1));
            self.load_older(cx);
        }
    }

    /// Closes every dialog this view has open, so none outlives the window it was in.
    #[cfg(target_os = "linux")]
    pub fn dismiss_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_attachment(window, cx);
        self.close_voice_stats(window, cx);
        self.close_picker(window, cx);
    }

    pub fn close_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, id)) = self.attachment_dialog.take() {
            window.close_dialog_by_id(id, cx);
            cx.notify();
        }
    }

    pub fn load_older(&mut self, cx: &mut Context<Self>) {
        let searching = self
            .session
            .read(cx)
            .state()
            .is_some_and(|s| !s.search.query.is_empty());
        let intent = if searching {
            Intent::SearchMore
        } else {
            Intent::LoadOlder
        };
        self.session.update(cx, |s, cx| s.dispatch(intent, cx));
        cx.notify();
    }

    pub fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.feed.update(cx, |f, cx| f.jump(cx));
        cx.notify();
    }

    /// The window keeps its chrome while the Session closes, the Lobby's mark included.
    fn closing(&self, signing_out: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let (id, label) = if signing_out {
            ("signing-out", "Signing out…")
        } else {
            ("leaving", "Leaving…")
        };
        let screen = div()
            .id("lobby")
            .size_full()
            .flex()
            .flex_col()
            .bg(ui::window_chrome(cx))
            .child(
                AppTitleBar::new()
                    .chrome()
                    .left(LobbySwitcher::still(self.bar_lobby.clone())),
            )
            .child(ui::full_page(busy_screen(id, label, cx), cx));
        crate::scale::round_to_window(screen, window, cx).into_any_element()
    }

    fn placeholder(&self, state: &LobbyState, tall: bool, cx: &Context<Self>) -> AnyElement {
        if !state.search.query.is_empty() {
            let text = if state.search.loading {
                "Searching...".to_owned()
            } else if let Some(err) = state.search.error.as_ref() {
                err.clone()
            } else {
                format!("No messages matching \"{}\"", state.search.query)
            };
            let color = if state.search.error.is_some() {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px(u(24.))
                .text_sm()
                .text_color(color)
                .child(text)
                .into_any_element();
        }
        let alone = state.members.len() <= 1;
        let origin = self.session.read(cx).origin();
        let invite: Option<SharedString> = alone
            .then(|| origin.map(|o| o.to_string().into()))
            .flatten();
        // A Lobby not reached since it was opened, after its first try: the feed says so calmly
        // instead of a skeleton that never resolves.
        let unreached = self.unreached(state, cx);
        let copied = self
            .copied_until
            .is_some_and(|u| u > cx.background_executor().now());
        // A watched share takes most of the column, and so does a big scale in a short window:
        // the empty state shrinks to one line.
        let roomy = self.viewing.view().is_none() && tall;
        feed_placeholder(
            &state.history,
            &self.lobby_name(cx),
            invite,
            copied,
            unreached,
            roomy,
            cx.weak_entity(),
            cx,
        )
    }

    /// Opens the info-only Member Card when a chat mention chip is clicked.
    pub(super) fn open_mention_card(
        &mut self,
        name: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let user = self.session.read(cx).state().and_then(|s| {
            s.members
                .values()
                .find(|m| m.username.as_str().eq_ignore_ascii_case(name))
                .map(|m| m.id.clone())
        });
        if let Some(user) = user {
            self.members
                .update(cx, |m, cx| m.open_mention_panel(&user, at, window, cx));
        }
    }

    fn unreached(&self, state: &LobbyState, cx: &App) -> Option<(Hsla, ConnectionNotice)> {
        if state.me.is_some() || matches!(state.phase, Phase::Connecting { attempt: 0 }) {
            return None;
        }
        let notice = self.connection_notice(cx)?;
        let color = self.session.read(cx).origin().map_or_else(
            || cx.theme().primary,
            |origin| self.lobbies.read(cx).color_of(origin),
        );
        Some((color, notice))
    }

    /// The feed's area: whatever the feed holds stays in it, never over what stands beside it.
    fn sync_jump_pill(&mut self, cx: &mut Context<Self>) {
        let feed = &self.feed.read(cx).feed;
        let next = (!feed.at_bottom(cx)).then(|| feed.unseen());
        if self.last_jump_pill != next {
            self.last_jump_pill = next;
            cx.notify();
        }
    }

    fn feed_area(
        &self,
        feed: AnyElement,
        jump_pill: Option<AnyElement>,
        typing: Option<SharedString>,
        column: ContentColumn,
    ) -> impl IntoElement + Styled + ParentElement + use<> {
        div()
            .id("feed")
            .debug_selector(|| "feed".into())
            .relative()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .child(div().size_full().child(feed)),
            )
            .children(jump_pill)
            // Who is typing floats over the foot, of the rows or of an empty feed, so nothing
            // moves. Here, outside the cached feed, its dots render this view and not the rows.
            .child(TypingLine::new(typing, column))
            // Markdown text selection starts from a press anywhere in the window. Only the chat
            // has text to select, and when Windows moves or resizes the window the mouse-up never
            // reaches the app, so a selection started on the frame would follow the pointer.
            .child(
                canvas(
                    |_, _, _| {},
                    |chat, _, window, _| {
                        window.on_mouse_event(move |press: &MouseDownEvent, phase, _, cx| {
                            if phase.bubble() && !chat.contains(&press.position) {
                                GlobalState::suppress_text_selection(cx);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .test_support()
    }
}

impl Render for LobbyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = design_viewport(window);
        let scale = window_scale(window);
        let placed = self.placed(window, cx);
        // Toasts stand in the feed's top right corner, never over what stands beside it.
        let (top, right) = (
            toast_margin(placed.toasts.top, scale),
            toast_margin(placed.toasts.right, scale),
        );
        let margins = &cx.theme().notification.margins;
        if margins.top != top || margins.right != right {
            cx.defer(move |cx| {
                Theme::update(cx, |theme| {
                    let margins = &mut theme.notification.margins;
                    (margins.top, margins.right) = (top, right);
                });
                cx.refresh_windows();
            });
        }
        let session = self.session.read(cx);
        let Some(state) = session.state() else {
            return self.closing(session.signing_out, window, cx);
        };
        let before_ready = state.me.is_none();
        let sheet_open = placed.members == MembersAt::Sheet
            && !self.viewing.is_fullscreen()
            && self.members.read(cx).is_open();
        use crate::components::voice::{Waits, voice_face};
        let ready = state
            .me
            .as_ref()
            .is_some_and(|me| state.members.contains_key(me));
        let model = voice_bar_model(state);
        let now = cx.background_executor().now();
        let waits = Waits {
            share: self.share_settle_until().is_some_and(|until| now < until),
            ..Waits::of(state, now)
        };
        let list_voice = state
            .capabilities
            .voice
            .then(|| voice_face(&model, waits, ready))
            .flatten();
        let title_bar = self.title_bar(state, &placed, window, cx);
        let lobby = div()
            .id("lobby")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(ui::window_chrome(cx))
            .child(title_bar);
        let standalone = self
            .page
            .clone()
            .map(IntoElement::into_any_element)
            .or_else(|| {
                before_ready.then(|| {
                    if let Some((color, notice)) = self.unreached(state, cx) {
                        feed_placeholder::unreached_lobby(
                            &self.lobby_name(cx),
                            color,
                            &notice,
                            cx.weak_entity(),
                            cx,
                        )
                    } else {
                        feed_placeholder::loading_rows(cx)
                    }
                })
            });
        if let Some(page) = standalone {
            let screen = lobby.child(ui::full_page(page, cx));
            return crate::scale::round_to_window(screen, window, cx).into_any_element();
        }
        let placeholder = self
            .feed
            .read(cx)
            .feed
            .rows()
            .is_empty()
            .then(|| self.placeholder(state, height >= EMPTY_STATE_MIN_H, cx));
        let now = cx.background_executor().now();
        let typing: Option<SharedString> = self
            .session
            .read(cx)
            .typing_line(now)
            .map(SharedString::from);
        // Fullscreen covers the body's padding too.
        let fullscreen = self.fullscreen_overlay(width, height - TITLE_BAR_HEIGHT, scale, cx);
        self.place_member_list(&placed, list_voice, cx);
        let mut parts = body::Parts {
            placeholder,
            typing,
            scale,
        };
        let members_over = (!placed.members.on_screen()).then(|| {
            AnyView::from(self.members.clone())
                .cached(StyleRefinement::default().absolute().inset_0())
        });
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .pl(u(placed.insets.left))
            .pr(u(placed.insets.right))
            .pt(u(placed.insets.top))
            .pb(u(placed.insets.bottom))
            .when(fullscreen.is_none(), |body| {
                let insets = placed.insets;
                body.children(ui::chrome_gutters(
                    insets.left,
                    insets.top,
                    insets.right,
                    insets.bottom,
                ))
            });
        let body = self
            .body_content(body, &placed, &mut parts, cx)
            .id("lobby-body")
            .children(members_over)
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<body::SidebarDrag>, window, cx| {
                    this.drag_sidebar(e.event.position, window, cx);
                }),
            )
            .children(fullscreen);
        let card_open = self.members.read(cx).member_panel.is_some();
        let emote_picker_open = self.emote_picker.is_some();
        let emote_picker = self.emote_picker_layer(window, cx);
        let lobby = lobby
            // Escape reaches the open picker, card or sheet wherever the keyboard is.
            .when(emote_picker_open || sheet_open || card_open, |d| {
                d.capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        if this.emote_picker.is_some() {
                            this.close_emote_picker(window, cx);
                        } else {
                            this.members.update(cx, |m, cx| m.escape(window, cx));
                        }
                        cx.stop_propagation();
                    }
                }))
            })
            .child(body)
            .children(emote_picker);
        crate::scale::round_to_window(lobby, window, cx).into_any_element()
    }
}
