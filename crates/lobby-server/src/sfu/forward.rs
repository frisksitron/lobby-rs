use std::time::{Duration, Instant};

use lobby_protocol::{
    INK_BUFFERED_AMOUNT_MAX, InkBatch, InkRelay, encoder::desired_bps, limits::INK_POINTS_MAX,
};
use str0m::{
    Rtc,
    bwe::Bitrate,
    media::{KeyframeRequestKind, MediaData, MediaTime, Mid},
};
use tracing::{debug, info};

use super::{
    SfuEvent, SfuEventKind,
    event_loop::Sfu,
    peer::{Peer, Shows},
};

/// A Viewer still waiting for a keyframe this long after the request asks again (the request or
/// the keyframe's packets were lost).
pub const KEYFRAME_RETRY: Duration = Duration::from_secs(1);
/// Coalesce concurrent PLI bursts from simultaneous Viewers so the Sharer does not flood the
/// pacer with back-to-back keyframes.
const KEYFRAME_COALESCE: Duration = Duration::from_millis(250);
/// A Viewer's video that has waited this long in str0m's pacer, beyond what the line's last
/// keyframe takes at the rate the share needs, is more than the downlink carries. str0m sends a
/// queue whose packets wait 2 s on average in one burst: a 1 Mbps Viewer was sent 80-230 KB in
/// 100 ms every 2 s, and lost a third of its packets.
pub const WATCH_QUEUE_LIMIT: Duration = Duration::from_millis(150);

impl Sfu {
    pub(super) fn forward_media(&mut self) {
        let mut media = std::mem::take(&mut self.media);
        for (src, data) in media.drain(..) {
            let from = &self.peers[src];
            if from.closing {
                continue;
            }
            if data.mid == from.uplink {
                self.forward_voice(src, &data);
            } else if from.share.as_ref().is_some_and(|s| s.mid == data.mid) {
                self.forward_video(src, &data);
            } else if from.share.as_ref().is_some_and(|s| s.audio_mid == data.mid) {
                self.forward_share_audio(src, &data);
            }
        }
        self.media = media;
    }

    /// Relays validated Ink batches over the unreliable `ink` DataChannel to the Sharer and
    /// Watchers (never back to the author). Drops silently when over budget, stale, or when a
    /// receiver's SCTP send buffer exceeds [`INK_BUFFERED_AMOUNT_MAX`].
    pub(super) fn forward_ink(&mut self) {
        let mut incoming = std::mem::take(&mut self.ink_incoming);
        let now = tokio::time::Instant::now();
        for (src, raw) in incoming.drain(..) {
            let Some(from) = self.peers.get_mut(src) else {
                continue;
            };
            if from.closing || !from.connected {
                continue;
            }
            if from.ink_budget.try_acquire(now).is_err() {
                continue;
            }
            let Ok(batch) = serde_json::from_slice::<InkBatch>(&raw) else {
                continue;
            };
            if batch.points.len() > INK_POINTS_MAX {
                continue;
            }
            let wanted = Some((batch.share_id, batch.epoch));
            let author_id = from.user.clone();
            let own_drawing = from.ink_drawing == wanted;
            let watched = from.watch_wanted.clone();
            let sharer_idx = if own_drawing {
                Some(src)
            } else {
                watched.as_ref().and_then(|sharer| {
                    self.peers
                        .iter()
                        .position(|p| !p.closing && p.user == *sharer && p.ink_drawing == wanted)
                })
            };
            let Some(sharer_idx) = sharer_idx else {
                continue;
            };
            let sharer_user = self.peers[sharer_idx].user.clone();
            let relay = InkRelay { author_id, batch };
            let Ok(bytes) = serde_json::to_vec(&relay) else {
                continue;
            };
            if bytes.len() > lobby_protocol::INK_MAX_MESSAGE_BYTES {
                continue;
            }
            for dst in 0..self.peers.len() {
                if dst == src {
                    continue;
                }
                let to = &mut self.peers[dst];
                if to.closing || !to.connected || !to.ink_open {
                    continue;
                }
                let recipient = dst == sharer_idx || to.watch_wanted.as_ref() == Some(&sharer_user);
                if !recipient {
                    continue;
                }
                if let Some(cid) = to.ink_channel
                    && let Some(mut ch) = to.rtc.channel(cid)
                    && ch.buffered_amount().saturating_add(bytes.len()) <= INK_BUFFERED_AMOUNT_MAX
                    && ch.write(false, &bytes).is_ok_and(|sent| sent)
                {
                    self.mark_dirty(dst);
                }
            }
        }
        self.ink_incoming = incoming;
    }

    fn forward_voice(&mut self, src: usize, data: &MediaData) {
        let from = &mut self.peers[src];
        from.received += 1;
        if from.muted {
            from.muted_dropped += 1;
            return;
        }
        let now = Instant::now();
        let budget_now = tokio::time::Instant::from_std(now);
        if !from.audio_in.admit(data.data.len(), budget_now) {
            from.over_budget_dropped += 1;
            return;
        }
        let voiced = data.ext_vals.voice_activity == Some(true);
        if let Some(speaking) = from.speech.heard(voiced, now) {
            self.events.push(SfuEvent {
                user: from.user.clone(),
                vsid: from.vsid,
                kind: SfuEventKind::Speaking(speaking),
            });
        }
        let mut forwarded = 0u64;
        let routes = std::mem::take(&mut self.voice_routes);
        if let Some(targets) = routes.get(src) {
            for &(dst, mid) in targets {
                let to = &mut self.peers[dst];
                if to.closing {
                    continue;
                }
                if write_at(&mut to.rtc, mid, data, data.time) {
                    to.audio_out.sent(data.data.len());
                    self.mark_dirty(dst);
                    forwarded += 1;
                }
            }
        }
        self.voice_routes = routes;
        self.peers[src].forwarded += forwarded;
    }

    fn forward_share_audio(&mut self, src: usize, data: &MediaData) {
        let now = Instant::now();
        let from = &mut self.peers[src];
        if !from.share_wanted.is_some_and(|w| w.audio) {
            return;
        }
        let Some(share) = from.share.as_mut() else {
            return;
        };
        from.share_audio_received += 1;
        let budget_now = tokio::time::Instant::from_std(now);
        if !share.audio_in.admit(data.data.len(), budget_now) {
            from.over_budget_dropped += 1;
            return;
        }
        let mut forwarded = 0u64;
        let routes = std::mem::take(&mut self.share_audio_routes);
        if let Some(targets) = routes.get(src) {
            for &(dst, line) in targets {
                let to = &mut self.peers[dst];
                if to.closing || line >= to.watch.len() {
                    continue;
                }
                let w = &mut to.watch[line];
                let mid = w.audio_mid;
                let time = MediaTime::new(
                    w.audio_timeline.map(data.time.numer(), now),
                    data.time.frequency(),
                );
                if write_at(&mut to.rtc, mid, data, time) {
                    to.audio_out.sent(data.data.len());
                    self.mark_dirty(dst);
                    forwarded += 1;
                }
            }
        }
        self.share_audio_routes = routes;
        self.peers[src].share_audio_forwarded += forwarded;
    }

    fn forward_video(&mut self, src: usize, data: &MediaData) {
        let now = Instant::now();
        let from = &mut self.peers[src];
        if from.share_wanted.is_none() {
            return;
        }
        let (user, vsid) = (from.user.clone(), from.vsid);
        let Some(share) = from.share.as_mut() else {
            return;
        };
        // str0m has no source for the m-line before its first packet, so a keyframe request
        // made earlier failed. A share's frames may start with deltas: its first keyframe was
        // lost, or came before the Sharer's answer was applied.
        let first = !share.video_seen;
        if first {
            share.video_seen = true;
            info!(%user, keyframe = data.is_keyframe(), "share video started");
            self.events.push(SfuEvent {
                user: user.clone(),
                vsid,
                kind: SfuEventKind::ShareVideoStarted,
            });
        }
        let source = user;
        let keyframe = data.is_keyframe();
        let gap = !data.contiguous && !keyframe;
        if keyframe {
            debug!(sharer = %source, bytes = data.data.len(), "share keyframe received");
        }
        self.peers[src].video_received += 1;
        let mut forwarded = 0;
        let mut asked = false;
        let routes = std::mem::take(&mut self.video_routes);
        if let Some(targets) = routes.get(src) {
            for &(dst, line) in targets {
                let to = &mut self.peers[dst];
                if to.closing || line >= to.watch.len() {
                    continue;
                }
                let w = &mut to.watch[line];
                if gap {
                    w.lost();
                    asked = true;
                } else if first && !keyframe && w.shows != Shows::Live {
                    debug!(viewer = %to.user, sharer = %source, "keyframe asked again: the share arrived");
                    w.asked_at = Some(now);
                    asked = true;
                }
                let was_first = w.shows == Shows::NotYet;
                if !w.admits(keyframe) {
                    continue;
                }
                let mid = w.mid;
                let time = MediaTime::new(
                    w.timeline.map(data.time.numer(), now),
                    data.time.frequency(),
                );
                if behind(to, line, now) {
                    if to.watch[line].fall_behind_newly() {
                        restart_estimate(to);
                        self.mark_dirty(dst);
                    }
                    continue;
                }
                if !write_at(&mut to.rtc, mid, data, time) {
                    to.watch[line].lost();
                    debug!(viewer = %to.user, sharer = %source, "frame rejected: the viewer waits for a keyframe");
                    asked = true;
                    continue;
                }
                forwarded += 1;
                if keyframe {
                    to.watch[line].keyframe_sent(data.data.len());
                    if was_first {
                        debug!(viewer = %to.user, sharer = %source, "first keyframe forwarded to a viewer");
                        to.shown(line);
                        self.routes_dirty = true;
                        self.topology_dirty = true;
                    }
                }
                self.mark_dirty(dst);
            }
        }
        self.video_routes = routes;
        if gap && asked {
            debug!(sharer = %source, "gap in a share uplink");
        }
        if asked {
            self.sharers_asked_for_keyframes.push(source);
        }
        self.peers[src].video_forwarded += forwarded;
    }

    /// Requests a keyframe from each named Sharer, coalescing concurrent Viewer PLI bursts.
    pub(super) fn ask_keyframes(&mut self, now: Instant) {
        let asks = std::mem::take(&mut self.sharers_asked_for_keyframes);
        for i in 0..self.peers.len() {
            let p = &mut self.peers[i];
            if !p.closing && p.sharing() && asks.contains(&p.user) && request_keyframe(p, now) {
                self.mark_dirty(i);
            }
        }
    }

    pub(super) fn report_dropped(&mut self) {
        for p in &mut self.peers {
            let frames: u32 = p
                .watch
                .iter_mut()
                .map(|w| std::mem::take(&mut w.dropped))
                .sum();
            if frames == 0 || p.closing {
                continue;
            }
            self.events.push(SfuEvent {
                user: p.user.clone(),
                vsid: p.vsid,
                kind: SfuEventKind::WatchDropped {
                    frames,
                    downlink_bps: p.downlink_bps,
                },
            });
        }
    }

    pub(super) fn retry_keyframes(&mut self, now: Instant) {
        for p in &mut self.peers {
            if p.closing {
                continue;
            }
            for line in 0..p.watch.len() {
                let Some(source) = p.forwards(line).cloned() else {
                    continue;
                };
                let behind = behind(p, line, now);
                let w = &mut p.watch[line];
                if w.shows != Shows::Live
                    && !behind
                    && w.asked_at
                        .is_none_or(|t| now.duration_since(t) >= KEYFRAME_RETRY)
                {
                    debug!(viewer = %p.user, sharer = %source, "viewer still awaits a keyframe");
                    w.asked_at = Some(now);
                    self.sharers_asked_for_keyframes.push(source);
                }
            }
        }
        self.ask_keyframes(now);
    }

    pub(super) fn set_desired_bitrates(&mut self, now: Instant) {
        self.bitrates_dirty = false;
        let share_bps_by_user: std::collections::HashMap<&lobby_protocol::UserId, u64> = self
            .peers
            .iter()
            .filter(|p| !p.closing)
            .filter_map(|p| Some((&p.user, u64::from(p.share_wanted?.bps()))))
            .collect();
        let watched: Vec<u64> = self
            .peers
            .iter()
            .map(|p| {
                p.watch_wanted
                    .as_ref()
                    .filter(|_| !p.closing)
                    .and_then(|sharer| share_bps_by_user.get(sharer).copied())
                    .unwrap_or(0)
            })
            .collect();
        for i in 0..self.peers.len() {
            let share_bps = watched[i];
            let p = &mut self.peers[i];
            p.audio_out.roll(now);
            let need = match share_bps {
                0 => 0,
                bps => bps + p.audio_out.bps(),
            };
            if need != p.need_bps {
                p.rtc
                    .bwe()
                    .set_bitrate(Bitrate::ZERO, Bitrate::bps(desired_bps(need)));
                p.need_bps = need;
                self.mark_dirty(i);
            }
        }
    }
}

fn request_keyframe(p: &mut Peer, now: Instant) -> bool {
    let Some(share) = p.share.as_mut() else {
        return false;
    };
    if share.video_seen
        && share
            .last_keyframe_req
            .is_some_and(|t| now.saturating_duration_since(t) < KEYFRAME_COALESCE)
    {
        return false;
    }
    let mid = share.mid;
    let asked = p
        .rtc
        .writer(mid)
        .map(|mut w| w.request_keyframe(None, KeyframeRequestKind::Pli));
    match asked {
        Some(Ok(())) => {
            if let Some(share) = p.share.as_mut() {
                share.last_keyframe_req = Some(now);
            }
            p.keyframe_requests += 1;
            debug!(sharer = %p.user, "keyframe requested");
            true
        }
        Some(Err(e)) => {
            debug!(sharer = %p.user, error = %e, "keyframe request not possible yet");
            false
        }
        None => false,
    }
}

/// Past losses hold str0m's estimate far below the link and stop its probes, so without a reset
/// a line that fell behind stays behind after the link has room again.
fn restart_estimate(p: &mut Peer) {
    let from = p.downlink_bps.unwrap_or(p.need_bps).min(p.need_bps);
    debug!(viewer = %p.user, from, "downlink behind: the estimate starts again");
    p.rtc.bwe().reset(Bitrate::bps(from));
}

/// Whether the video of `p`'s line `line` waits in str0m's pacer past [`WATCH_QUEUE_LIMIT`]
/// beyond its last keyframe's time at the rate the share needs. Not at the estimate: on a link
/// slower than the share the estimate falls towards zero, and the allowance would pass the 2 s
/// after which str0m's pacer sends its whole queue, so the line would never be behind.
fn behind(p: &mut Peer, line: usize, now: Instant) -> bool {
    let w = &p.watch[line];
    let keyframe_bits = w.keyframe_bytes as u64 * 8;
    let keyframe_time = match p.need_bps {
        0 => Duration::ZERO,
        bps => Duration::from_micros(keyframe_bits * 1_000_000 / bps),
    };
    let mid = w.mid;
    queued_since(&mut p.rtc, mid)
        .is_some_and(|t| now.saturating_duration_since(t) >= WATCH_QUEUE_LIMIT + keyframe_time)
}

fn queued_since(rtc: &mut Rtc, mid: Mid) -> Option<Instant> {
    rtc.direct_api()
        .stream_tx_by_mid(mid, None)?
        .queue_info()?
        .first_unsent()
}

fn write_at(rtc: &mut Rtc, mid: Mid, data: &MediaData, time: MediaTime) -> bool {
    let Some(mut writer) = rtc.writer(mid) else {
        return false;
    };
    let Some(pt) = writer.match_params(data.params) else {
        return false;
    };
    // The sender's RFC 6464 level and V flag go on to each receiver, which times the speaking
    // ring to its own playout.
    if let (Some(level), Some(voiced)) = (data.ext_vals.audio_level, data.ext_vals.voice_activity) {
        writer = writer.audio_level(level, voiced);
    }
    match writer.write(pt, data.network_time, time, data.data.clone()) {
        Ok(()) => true,
        Err(e) => {
            debug!(error = %e, "forward failed");
            false
        }
    }
}
