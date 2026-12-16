//! Screen Share and Watch: sharing one's screen and watching another Member's.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use lobby_protocol::{
    Quality, ShareStart, ShareUpdate, ShareWatch, SourceSize, UserId, WatchDropped,
};
use tracing::{info, warn};

use super::{
    Command, Session,
    strain::Strain,
    voice::{VoiceError, not_running},
    watch::Watch,
};
use crate::{
    connection::ConnCommand,
    copy,
    issues::IssueKind,
    media::{OwnShareFeed, ScreenSource, ShareOpId, VideoFeed, VoiceCallId},
    state::WatchUi,
};

/// A window resized by dragging changes size with nearly every picture. Each size the server
/// hears moves the drawing epoch and clears the Viewers' boards, and spends the share budget
/// (40 commands in 10 s): it hears at most one this often, the newest.
const SOURCE_REPORT_SPACING: Duration = Duration::from_millis(500);

/// While this Member shares: what is shared, where the encoder's copy of it goes, and what the
/// server has heard of its size.
pub(super) struct LocalShare {
    pub(super) id: ShareOpId,
    pub(super) source: ScreenSource,
    pub(super) audio: bool,
    pub(super) own: Arc<OwnShareFeed>,
    pub(super) reports: SourceReports,
    pub(super) strain: Strain,
}

/// The view of one's own share ends with the share, before the encoder (which holds the feed
/// too) has stopped.
impl Drop for LocalShare {
    fn drop(&mut self) {
        self.own.close();
    }
}

/// The source sizes sent to the server: the first at once, then at most one per
/// [`SOURCE_REPORT_SPACING`], the newest held until it may go.
#[derive(Debug, Default)]
pub(super) struct SourceReports {
    told: Option<SourceSize>,
    tried_at: Option<Instant>,
    held: Option<SourceSize>,
}

impl SourceReports {
    /// The capture's size now. Returns what to send at once.
    pub(super) fn heard(&mut self, size: SourceSize, now: Instant) -> Option<SourceSize> {
        self.held = (self.told != Some(size)).then_some(size);
        self.due(now)
    }

    pub(super) fn sent(&mut self, size: SourceSize, went: bool) {
        if went {
            self.told = Some(size);
        } else {
            self.held = Some(size);
        }
    }

    /// The held size, once it may go.
    pub(super) fn due(&mut self, now: Instant) -> Option<SourceSize> {
        if self.deadline().is_some_and(|at| at > now) {
            return None;
        }
        let size = self.held.take()?;
        self.tried_at = Some(now);
        Some(size)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.held?;
        self.tried_at.map(|at| at + SOURCE_REPORT_SPACING)
    }
}

fn share_refusal(e: &VoiceError) -> String {
    match e {
        VoiceError::NotInVoice => copy::SHARE_NEEDS_VOICE.to_owned(),
        e => e.to_string(),
    }
}

impl Session {
    /// What the viewer shows of the call's Watch, ahead of the snapshot.
    pub(super) fn watch_ui(&self) -> Option<WatchUi> {
        self.call.as_ref()?.watch.as_ref()?.ui()
    }

    /// Whether this Member shares, ahead of the snapshot.
    pub(super) fn sharing(&self) -> bool {
        self.call.as_ref().is_some_and(|c| c.share.is_some())
    }

    pub(super) fn is_current_share(&self, call: VoiceCallId, share: ShareOpId) -> bool {
        self.call
            .as_ref()
            .is_some_and(|c| c.id == call && c.share.as_ref().is_some_and(|s| s.id == share))
    }

    fn next_share_op(&mut self) -> ShareOpId {
        self.share_ops += 1;
        ShareOpId(self.share_ops)
    }

    /// The size of what this Member shares. The server moves the drawing epoch with it, so a
    /// stroke drawn on the old picture ends and the boards clear.
    pub(super) fn send_share_source(&mut self, size: SourceSize) {
        let (width, height) = (size.width.get(), size.height.get());
        let update = ShareUpdate {
            source: Some(size),
            ..ShareUpdate::default()
        };
        let id = self.next_cmd_id();
        let went = self
            .conn
            .send(id, ConnCommand::ScreenShareUpdate(update))
            .is_ok();
        info!(width, height, went, "share source size sent");
        if let Some(share) = self.call.as_mut().and_then(|c| c.share.as_mut()) {
            share.reports.sent(size, went);
        }
    }

    pub(super) fn start_share(
        &mut self,
        source: ScreenSource,
        quality: Quality,
        audio: bool,
        now: Instant,
    ) {
        if let Err(e) = self.try_start_share(source, quality, audio, now) {
            self.raise(IssueKind::ShareFailed, share_refusal(&e));
        }
    }

    fn try_start_share(
        &mut self,
        source: ScreenSource,
        quality: Quality,
        audio: bool,
        now: Instant,
    ) -> Result<(), VoiceError> {
        let call = self.voice_call().ok_or(VoiceError::NotInVoice)?;
        if !self.voice_active() {
            return Err(VoiceError::NotActive);
        }
        if let Some(blocked) = crate::media::share_blocked() {
            return Err(VoiceError::Media(blocked));
        }
        let share = self.next_share_op();
        let own = Arc::new(OwnShareFeed::default());
        self.io
            .voice_mut()
            .ok_or_else(not_running)
            .and_then(|v| v.start_share(source.clone(), quality, audio, share, own.clone()))
            .map_err(|e| {
                warn!(error = %e, "screen share did not start");
                VoiceError::Media(e)
            })?;
        let start = ConnCommand::ScreenShareStart(ShareStart { audio, quality });
        if let Err(e) = self.command(start, Command::ShareStart { call, share }, now) {
            self.stop_share_media();
            return Err(e.into());
        }
        info!(source = %source.name, audio, "sharing");
        if let Some(call) = self.call.as_mut() {
            call.share = Some(LocalShare {
                id: share,
                source,
                audio,
                own,
                reports: SourceReports::default(),
                strain: Strain::sharer(),
            });
        }
        Ok(())
    }

    pub(super) fn set_share_audio(&mut self, audio: bool, now: Instant) {
        let Some((call_id, share_id)) = self.call.as_mut().and_then(|c| {
            let s = c.share.as_mut()?;
            if s.audio == audio {
                return None;
            }
            s.audio = audio;
            Some((c.id, s.id))
        }) else {
            return;
        };
        if let Some(v) = self.io.voice_mut() {
            v.set_share_audio(audio);
        }
        let update = ShareUpdate {
            audio: Some(audio),
            ..ShareUpdate::default()
        };
        if let Err(e) = self.command(
            ConnCommand::ScreenShareUpdate(update),
            Command::ShareStart {
                call: call_id,
                share: share_id,
            },
            now,
        ) {
            warn!(error = %e, "could not update share audio");
        }
    }

    pub(super) fn stop_share(&mut self, now: Instant) {
        if !self.sharing() {
            return;
        }
        info!("stopping the screen share");
        self.send_share_stop(now);
        self.end_share(None);
    }

    pub(super) fn send_share_stop(&mut self, now: Instant) {
        let _ = self.command(ConnCommand::ScreenShareStop, Command::ShareStop, now);
    }

    fn stop_share_media(&mut self) {
        if let Some(v) = self.io.voice_mut() {
            v.stop_share();
        }
    }

    pub(super) fn end_share(&mut self, error: Option<String>) {
        self.stop_share_media();
        if let Some(call) = self.call.as_mut() {
            call.share = None;
        }
        if let Some(error) = error {
            self.raise(IssueKind::ShareFailed, error);
        }
    }

    /// A Watch of `sharer`. The first starts the decoder, whose feed waits for
    /// [`Session::take_watch_feed`]; one while a Watch runs moves it once the server switched.
    pub(super) fn watch(&mut self, sharer: &UserId, now: Instant) {
        if let Err(e) = self.try_watch(sharer, now) {
            self.raise(IssueKind::ShareFailed, share_refusal(&e));
        }
    }

    /// The feed of the Watch just started, once.
    pub fn take_watch_feed(&mut self) -> Option<VideoFeed> {
        self.watch_feed.take()
    }

    fn try_watch(&mut self, sharer: &UserId, now: Instant) -> Result<(), VoiceError> {
        if let Some(blocked) = crate::media::watch_blocked() {
            return Err(VoiceError::Media(blocked));
        }
        let call = self.voice_call().ok_or(VoiceError::NotInVoice)?;
        if !self.voice_active() {
            return Err(VoiceError::NotActive);
        }
        // Known to be gone already: the server would say the same.
        if self.state.share_of(sharer).is_none() {
            return Err(VoiceError::ShareNotAvailable);
        }
        let running = self.call.as_ref().and_then(|c| c.watch.as_ref());
        if running.is_some_and(|w| w.has(sharer)) {
            return Ok(());
        }
        let first = running.is_none();
        let op = self.next_share_op();
        let request = ConnCommand::ScreenShareWatch(ShareWatch {
            sharer_id: sharer.clone(),
        });
        if first {
            let id = self.next_share_op();
            let (tx, paint, feed) = VideoFeed::channel();
            self.io
                .voice_mut()
                .ok_or_else(not_running)
                .and_then(|v| v.start_watch((tx, paint), id, sharer.clone()))
                .map_err(|e| {
                    warn!(error = %e, "watch did not start");
                    VoiceError::Media(e)
                })?;
            if let Err(e) = self.command(request, Command::Watch { call, watch: op }, now) {
                self.stop_watch_media();
                return Err(e.into());
            }
            self.watch_feed = Some(feed);
            if let Some(c) = self.call.as_mut() {
                c.watch = Some(Watch::new(id, op, sharer.clone()));
            }
        } else {
            self.command(request, Command::Watch { call, watch: op }, now)?;
            if let Some(w) = self.watch_mut() {
                w.ask(op, sharer.clone());
            }
        }
        info!(%sharer, first, "watch asked");
        self.settle_watch();
        Ok(())
    }

    pub(super) fn watch_mut(&mut self) -> Option<&mut Watch> {
        self.call.as_mut()?.watch.as_mut()
    }

    /// After every change to the Watch or the roster: what ended drops out, the media moves to
    /// whom it wants, and a Watch with nothing asked or held is over.
    pub(super) fn settle_watch(&mut self) {
        let state = &self.state;
        if let Some(call) = self.call.as_mut()
            && let Some(w) = call.watch.as_mut()
        {
            let gone = w.keep_streaming(|sharer| state.share_of(sharer).is_some());
            call.unanswered.extend(gone);
        }
        match self.watch_mut().map(|w| w.wanted().cloned()) {
            Some(None) => {
                info!("the Watch is over");
                self.end_watch();
            }
            Some(Some(sharer)) => {
                if let Some(v) = self.io.voice() {
                    v.want_watch(sharer);
                }
            }
            None => {}
        }
        self.follow_ink();
    }

    /// Stop Watching: the server is told, and the decoder stops with its feed.
    pub(super) fn unwatch(&mut self, now: Instant) {
        if self.call.as_ref().is_none_or(|c| c.watch.is_none()) {
            return;
        }
        let _ = self.command(ConnCommand::ScreenShareUnwatch, Command::Unwatch, now);
        self.end_watch();
    }

    /// Whether `op` was an ask of a share that ended first; it is forgotten either way.
    pub(super) fn forget_ask(&mut self, op: ShareOpId) -> bool {
        let Some(call) = self.call.as_mut() else {
            return false;
        };
        let before = call.unanswered.len();
        call.unanswered.retain(|o| *o != op);
        call.unanswered.len() < before
    }

    fn end_watch(&mut self) {
        self.stop_watch_media();
        if let Some(call) = self.call.as_mut() {
            call.watch = None;
        }
    }

    fn stop_watch_media(&mut self) {
        self.watch_feed = None;
        if let Some(v) = self.io.voice_mut() {
            v.stop_watch();
        }
    }

    /// The server took Watch `op` of `call`.
    pub(super) fn watch_taken(&mut self, call: VoiceCallId, op: ShareOpId) {
        if !self.is_current(call) || !self.watch_mut().is_some_and(|w| w.accepted(op)) {
            self.forget_ask(op);
            return;
        }
        self.settle_watch();
    }

    /// No answer to Watch `op` of `call` came in time. The answer still counts when it comes;
    /// meanwhile the picture follows the media.
    pub(super) fn watch_timed_out(&mut self, call: VoiceCallId, op: ShareOpId) {
        if self.is_current(call) && self.watch_mut().is_some_and(|w| w.timed_out(op)) {
            warn!("no answer to a Watch in time; it may yet show");
            self.raise(IssueKind::ShareFailed, copy::SHARE_NOT_CONFIRMED);
        }
    }

    /// Where the running share's own feed opens, for the one view that shows it, at up to 720p
    /// and about 30 fps.
    pub(super) fn own_share(&self) -> Option<Arc<OwnShareFeed>> {
        Some(self.call.as_ref()?.share.as_ref()?.own.clone())
    }

    pub(super) fn on_watch_dropped(&mut self, dropped: &WatchDropped) {
        if let Some(w) = self.watch_mut() {
            w.strain.on_dropped(dropped);
        }
    }
}
