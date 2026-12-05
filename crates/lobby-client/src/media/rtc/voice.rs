//! Voice on the transport: inbound Opus routed by mid to a playout slot, and the encoded
//! microphone frames sent on the Member's own m-line.

use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use lobby_protocol::{RtcTrack, TrackPurpose, UserId};
use str0m::{
    Rtc,
    format::Codec,
    media::{Frequency, MediaData, MediaTime, Mid, Pt},
};
use tokio::sync::Notify;
use tracing::{debug, info, warn};

use super::{EncodedFrame, payload_type};
#[cfg(windows)]
use crate::media::share_audio::EncodedShareAudio;
use crate::{
    Volume,
    media::{
        VoiceEvent, VoiceEvents,
        jitter::Packet,
        playout::{PlayoutFeed, SlotCmd, VOICE_SLOTS},
    },
};

#[derive(Debug)]
struct Route {
    user: UserId,
    slot: usize,
    generation: u32,
}

#[derive(Debug, Default, Clone, Copy)]
struct Baseline {
    decoded: u64,
    concealed: u64,
    energy: u64,
    samples: u64,
}

#[derive(Debug, Default)]
pub(super) struct VoiceCounters {
    pub sent: u64,
    pub unsent: u64,
    pub overflow: u64,
}

pub(super) struct VoiceRoutes {
    frames: rtrb::Consumer<EncodedFrame>,
    /// Notified after each frame `lobby-voice-tx` queues.
    pub frames_ready: Arc<Notify>,
    feed: PlayoutFeed,
    pub uplink: Option<Mid>,
    share_uplink: Option<Mid>,
    #[cfg(windows)]
    share_frames: Option<(rtrb::Consumer<EncodedShareAudio>, Arc<Notify>)>,
    opus_pt: Option<Pt>,
    #[cfg(windows)]
    share_opus_pt: Option<Pt>,
    routes: HashMap<Mid, Route>,
    watch_audio: HashMap<Mid, UserId>,
    watch_audio_active: Option<(Mid, u32)>,
    /// Members not at 100 %; the slot a Member is bound to plays at their volume.
    volumes: HashMap<UserId, Volume>,
    free: [bool; VOICE_SLOTS],
    next_generation: u32,
    pub counters: VoiceCounters,
    baselines: [Baseline; VOICE_SLOTS],
    /// The Members speaking in what plays, as the Session last heard it.
    speakers: Vec<UserId>,
}

impl VoiceRoutes {
    pub fn new(
        frames: rtrb::Consumer<EncodedFrame>,
        frames_ready: Arc<Notify>,
        feed: PlayoutFeed,
        volumes: HashMap<UserId, Volume>,
    ) -> Self {
        Self {
            frames,
            frames_ready,
            feed,
            uplink: None,
            share_uplink: None,
            #[cfg(windows)]
            share_frames: None,
            opus_pt: None,
            #[cfg(windows)]
            share_opus_pt: None,
            routes: HashMap::new(),
            watch_audio: HashMap::new(),
            watch_audio_active: None,
            volumes,
            free: [true; VOICE_SLOTS],
            next_generation: 0,
            counters: VoiceCounters::default(),
            baselines: [Baseline::default(); VOICE_SLOTS],
            speakers: Vec::new(),
        }
    }

    /// Tells the Session who speaks in what plays now, when that changed. A full queue keeps
    /// the change for the next look.
    pub fn tell_speakers(&mut self, events: &VoiceEvents) {
        let mut now: Vec<UserId> = self
            .routes
            .values()
            .filter(|r| self.feed.speech[r.slot].load(Ordering::Relaxed))
            .map(|r| r.user.clone())
            .collect();
        now.sort();
        if now != self.speakers && events.try_send(VoiceEvent::Speakers(now.clone())) {
            self.speakers = now;
        }
    }

    pub fn audio_in(&self) -> Vec<Mid> {
        self.routes.keys().copied().collect()
    }

    pub fn on_media(&mut self, data: &MediaData) {
        if let Some(route) = self.routes.get(&data.mid) {
            let seq = **data.seq_range.end();
            let voiced = data.ext_vals.voice_activity == Some(true);
            let Some(packet) =
                Packet::new(route.generation, seq, data.time.numer(), voiced, &data.data)
            else {
                return;
            };
            if self.feed.packets[route.slot].push(packet).is_err() {
                self.counters.overflow += 1;
            }
            return;
        }
        if self.watch_audio.contains_key(&data.mid) {
            let generation = match self.watch_audio_active {
                Some((mid, generation)) if mid == data.mid => generation,
                _ => {
                    self.next_generation += 1;
                    let generation = self.next_generation;
                    if self
                        .feed
                        .cmds
                        .push(SlotCmd::BindShare { generation })
                        .is_err()
                    {
                        warn!("playout command ring full for share audio");
                        return;
                    }
                    self.watch_audio_active = Some((data.mid, generation));
                    generation
                }
            };
            let seq = **data.seq_range.end();
            let Some(packet) = Packet::new(generation, seq, data.time.numer(), false, &data.data)
            else {
                return;
            };
            if self.feed.share_packets.push(packet).is_err() {
                self.counters.overflow += 1;
            }
        }
    }

    pub fn unwatch_audio(&mut self) {
        if self.watch_audio_active.take().is_some() {
            let _ = self.feed.cmds.push(SlotCmd::UnbindShare);
        }
    }

    #[cfg(windows)]
    pub fn set_share_audio(
        &mut self,
        frames: rtrb::Consumer<EncodedShareAudio>,
        ready: Arc<Notify>,
    ) {
        self.share_frames = Some((frames, ready));
    }

    #[cfg(windows)]
    pub fn stop_share_audio(&mut self) {
        self.share_frames = None;
    }

    #[cfg(windows)]
    pub fn share_audio_ready(&self) -> Option<Arc<Notify>> {
        self.share_frames.as_ref().map(|(_, r)| r.clone())
    }

    #[cfg(windows)]
    pub fn send_share_frames(&mut self, mut rtc: Option<&mut Rtc>) {
        let Some((mut frames, ready)) = self.share_frames.take() else {
            return;
        };
        while let Ok(frame) = frames.pop() {
            self.send_share_frame(rtc.as_deref_mut(), &frame);
        }
        self.share_frames = Some((frames, ready));
    }

    #[cfg(windows)]
    fn send_share_frame(&mut self, rtc: Option<&mut Rtc>, frame: &EncodedShareAudio) {
        let (Some(rtc), Some(mid)) = (rtc, self.share_uplink) else {
            return;
        };
        let Some(writer) = rtc.writer(mid) else {
            return;
        };
        let Some(pt) = payload_type(&writer, Codec::Opus, &mut self.share_opus_pt) else {
            return;
        };
        let time = MediaTime::new(frame.ts, Frequency::FORTY_EIGHT_KHZ);
        if let Err(e) = writer.write(pt, Instant::now(), time, frame.payload()) {
            debug!(error = %e, "share audio frame not written");
        }
    }

    pub fn set_volume(&mut self, user: UserId, volume: Volume) {
        for route in self.routes.values().filter(|r| r.user == user) {
            self.feed.gains.set_slot(route.slot, volume.gain());
        }
        self.volumes.insert(user, volume);
    }

    pub fn route(&mut self, me: &UserId, tracks: &[RtcTrack]) {
        self.uplink = tracks
            .iter()
            .find(|t| t.user_id == *me && t.purpose == TrackPurpose::VoiceAudio)
            .map(|t| Mid::from(t.mid.as_str()));
        self.share_uplink = tracks
            .iter()
            .find(|t| t.user_id == *me && t.purpose == TrackPurpose::ScreenAudio)
            .map(|t| Mid::from(t.mid.as_str()));
        self.watch_audio = tracks
            .iter()
            .filter(|t| t.purpose == TrackPurpose::WatchAudio)
            .map(|t| (Mid::from(t.mid.as_str()), t.user_id.clone()))
            .collect();
        if let Some((mid, _)) = self.watch_audio_active
            && !self.watch_audio.contains_key(&mid)
        {
            self.unwatch_audio();
        }
        let wanted: HashMap<Mid, &UserId> = tracks
            .iter()
            .filter(|t| t.user_id != *me && t.purpose == TrackPurpose::VoiceAudio)
            .map(|t| (Mid::from(t.mid.as_str()), &t.user_id))
            .collect();
        let stale: Vec<Mid> = self
            .routes
            .iter()
            .filter(|(mid, r)| wanted.get(*mid) != Some(&&r.user))
            .map(|(mid, _)| *mid)
            .collect();
        for mid in stale {
            let route = self.routes.remove(&mid).expect("listed above");
            debug!(user = %route.user, slot = route.slot, "slot unbound");
            let _ = self.feed.cmds.push(SlotCmd::Unbind { slot: route.slot });
            self.free[route.slot] = true;
        }
        for (mid, user) in wanted {
            if self.routes.contains_key(&mid) {
                continue;
            }
            let Some(slot) = self.free.iter().position(|f| *f) else {
                warn!(%user, "no free playout slot");
                continue;
            };
            self.next_generation += 1;
            let generation = self.next_generation;
            let volume = self.volumes.get(user).copied().unwrap_or_default();
            self.feed.gains.set_slot(slot, volume.gain());
            if self
                .feed
                .cmds
                .push(SlotCmd::Bind { slot, generation })
                .is_err()
            {
                warn!(%user, "playout command ring full");
                continue;
            }
            self.free[slot] = false;
            self.baselines[slot] = self.baseline(slot);
            debug!(%user, slot, generation, "slot bound");
            self.routes.insert(
                mid,
                Route {
                    user: user.clone(),
                    slot,
                    generation,
                },
            );
        }
    }

    pub fn send_frames(&mut self, mut rtc: Option<&mut Rtc>) {
        while let Ok(frame) = self.frames.pop() {
            self.send_frame(rtc.as_deref_mut(), &frame);
        }
    }

    fn send_frame(&mut self, rtc: Option<&mut Rtc>, frame: &EncodedFrame) {
        let (Some(rtc), Some(mid)) = (rtc, self.uplink) else {
            self.counters.unsent += 1;
            return;
        };
        let Some(writer) = rtc.writer(mid) else {
            self.counters.unsent += 1;
            return;
        };
        let Some(pt) = payload_type(&writer, Codec::Opus, &mut self.opus_pt) else {
            self.counters.unsent += 1;
            return;
        };
        let time = MediaTime::new(frame.ts, Frequency::FORTY_EIGHT_KHZ);
        let writer = writer.audio_level(-(frame.dbov as i8), frame.voiced);
        match writer.write(pt, Instant::now(), time, frame.payload()) {
            Ok(()) => self.counters.sent += 1,
            Err(e) => {
                self.counters.unsent += 1;
                debug!(error = %e, "voice frame not written");
            }
        }
    }

    fn baseline(&self, slot: usize) -> Baseline {
        let s = &self.feed.stats[slot];
        Baseline {
            decoded: s.decoded.load(Ordering::Relaxed),
            concealed: s.concealed.load(Ordering::Relaxed),
            energy: s.energy.load(Ordering::Relaxed),
            samples: s.samples.load(Ordering::Relaxed),
        }
    }

    pub fn log_slots(&mut self) {
        for route in self.routes.values() {
            let now = self.baseline(route.slot);
            let before = self.baselines[route.slot];
            let stats = &self.feed.stats[route.slot];
            let rms = stats.rms_since(before.energy, before.samples);
            info!(
                user = %route.user,
                slot = route.slot,
                decoded = now.decoded.wrapping_sub(before.decoded),
                concealed = now.concealed.wrapping_sub(before.concealed),
                rms = format_args!("{rms:.4}"),
                late = stats.late.load(Ordering::Relaxed),
                dropped = stats.dropped.load(Ordering::Relaxed),
                "voice slot"
            );
            self.baselines[route.slot] = now;
        }
    }
}
