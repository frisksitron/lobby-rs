//! The SFU's state and its loop: commands, datagrams and timers in, str0m output and events out.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use lobby_protocol::{INK_MAX_BATCH_BYTES, UnixMs, UserId, VoiceSessionId};
use str0m::{
    Event, Input, Output,
    bwe::BweKind,
    media::{MediaData, Mid},
    net::{Protocol, Receive},
};
use tokio::{net::UdpSocket, sync::mpsc};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, trace, warn};

use super::{
    EventSink, MediaPath, SfuCmd, SfuEvent, SfuEventKind, SfuInbox, SfuOp, SfuProbe,
    net::{RECV_BUFFER, canonical, is_remote_noise, is_stun, local_ip_for, on_wire},
    peer::{Peer, ShareWanted},
    restart::DeadPeer,
    tcp::TcpStreams,
};
use crate::config::SfuConfig;

const HEARTBEAT_EVERY: Duration = Duration::from_secs(1);
/// Roll audio bitrates and refresh BWE targets on this cadence when topology is steady.
const BITRATE_EVERY: Duration = Duration::from_millis(250);
/// Drain up to this many queued UDP datagrams per wakeup before running housekeeping.
const UDP_RECV_BATCH: usize = 64;
/// A local socket error that keeps recurring is logged at most this often, and each one pauses
/// the loop briefly so it cannot spin.
const RECV_ERROR_LOG_EVERY: Duration = Duration::from_secs(10);
const RECV_ERROR_PAUSE: Duration = Duration::from_millis(10);
const STATS_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
struct Counters {
    ignored_datagrams: u64,
    dropped_datagrams: u64,
    recv_errors: u64,
}

pub(super) struct Sfu {
    socket: UdpSocket,
    /// The port in this SFU's candidates: where clients send, which a port mapping can make
    /// differ from the socket's.
    pub(super) port: u16,
    tcp: TcpStreams,
    /// As `port`, for the TCP candidates.
    pub(super) tcp_port: u16,
    /// An IPv6 socket (dual-stack when bound to `[::]`) sends to IPv4 peers v4-mapped.
    v6: bool,
    pub(super) advertise: Vec<IpAddr>,
    pub(super) ink_enabled: bool,
    dead_peer: DeadPeer,
    pub(super) peers: Vec<Peer>,
    /// Peers that took input since the last drain; avoids polling idle `Rtc` instances.
    pub(super) dirty: Vec<bool>,
    pub(super) dirty_list: Vec<usize>,
    /// Fast path from `(proto, remote)` to peer index; cleared on reap and repopulated on demand.
    pub(super) addr_index: HashMap<(Protocol, SocketAddr), usize>,
    /// Precomputed committed audio downlinks per sender peer index.
    pub(super) voice_routes: Vec<Vec<(usize, Mid)>>,
    /// Precomputed active watch lines `(viewer_idx, watch_line_idx)` per sharer peer index.
    pub(super) video_routes: Vec<Vec<(usize, usize)>>,
    /// Precomputed active watch audio lines `(viewer_idx, watch_line_idx)` per sharer peer index.
    pub(super) share_audio_routes: Vec<Vec<(usize, usize)>>,
    pub(super) topology_dirty: bool,
    pub(super) routes_dirty: bool,
    pub(super) bitrates_dirty: bool,
    pub(super) has_dead_or_closing: bool,
    cmds: mpsc::Receiver<SfuCmd>,
    pub(super) probe: Arc<SfuProbe>,
    sink: EventSink,
    pub(super) events: Vec<SfuEvent>,
    pub(super) media: Vec<(usize, MediaData)>,
    pub(super) ink_incoming: Vec<(usize, Vec<u8>)>,
    pub(super) sharers_asked_for_keyframes: Vec<UserId>,
    counters: Counters,
}

impl Sfu {
    pub(super) fn new(
        socket: UdpSocket,
        local: SocketAddr,
        tcp: TcpStreams,
        tcp_port: u16,
        cfg: SfuConfig,
        inbox: SfuInbox,
        sink: EventSink,
    ) -> Self {
        Self {
            socket,
            port: cfg.advertise_port.unwrap_or(local.port()),
            tcp,
            tcp_port,
            v6: local.is_ipv6(),
            advertise: cfg.advertise_ips,
            ink_enabled: cfg.ink_enabled,
            dead_peer: DeadPeer {
                after: cfg.dead_peer_after,
                after_restart: cfg.dead_peer_after_restart,
            },
            peers: Vec::new(),
            dirty: Vec::new(),
            dirty_list: Vec::new(),
            addr_index: HashMap::new(),
            voice_routes: Vec::new(),
            video_routes: Vec::new(),
            share_audio_routes: Vec::new(),
            topology_dirty: false,
            routes_dirty: false,
            bitrates_dirty: false,
            has_dead_or_closing: false,
            cmds: inbox.cmds,
            probe: inbox.probe,
            sink,
            events: Vec::new(),
            media: Vec::new(),
            ink_incoming: Vec::new(),
            sharers_asked_for_keyframes: Vec::new(),
            counters: Counters::default(),
        }
    }

    pub(super) fn mark_dirty(&mut self, idx: usize) {
        if let Some(slot) = self.dirty.get_mut(idx)
            && !*slot
        {
            *slot = true;
            self.dirty_list.push(idx);
        }
    }

    pub(super) fn rebuild_routes(&mut self) {
        let n = self.peers.len();
        self.voice_routes.clear();
        self.voice_routes.resize_with(n, Vec::new);
        self.video_routes.clear();
        self.video_routes.resize_with(n, Vec::new);
        self.share_audio_routes.clear();
        self.share_audio_routes.resize_with(n, Vec::new);
        let mut by_user: HashMap<&UserId, usize> = HashMap::with_capacity(n);
        for (i, p) in self.peers.iter().enumerate() {
            if !p.closing {
                by_user.insert(&p.user, i);
            }
        }
        for (dst, p) in self.peers.iter().enumerate() {
            if p.closing {
                continue;
            }
            for d in &p.downlinks {
                if let Some(src_user) = d.source.committed()
                    && let Some(&src) = by_user.get(src_user)
                    && src != dst
                {
                    self.voice_routes[src].push((dst, d.mid));
                }
            }
            for line in 0..p.watch.len() {
                if let Some(sharer_user) = p.forwards(line)
                    && let Some(&src) = by_user.get(sharer_user)
                    && src != dst
                {
                    self.video_routes[src].push((dst, line));
                }
                if let Some(sharer_user) = p.forwards_audio(line)
                    && let Some(&src) = by_user.get(sharer_user)
                    && src != dst
                {
                    self.share_audio_routes[src].push((dst, line));
                }
            }
        }
        self.routes_dirty = false;
    }

    pub(super) async fn run(mut self, stop: CancellationToken) {
        let mut buf = vec![0u8; RECV_BUFFER];
        let mut beat = tokio::time::interval(HEARTBEAT_EVERY);
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut bitrate_tick = tokio::time::interval(BITRATE_EVERY);
        bitrate_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut stats = tokio::time::interval(STATS_EVERY);
        stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_error_log: Option<Instant> = None;
        let mut next_expiry_check: Option<Instant> = None;
        info!(
            advertise = ?self.advertise,
            port = self.port,
            tcp_port = self.tcp_port,
            "sfu running"
        );
        loop {
            self.probe
                .heartbeat
                .store(UnixMs::now().0, Ordering::Relaxed);
            self.drain_dirty();
            if !self.media.is_empty() || !self.ink_incoming.is_empty() {
                if self.routes_dirty {
                    self.rebuild_routes();
                }
                if !self.media.is_empty() {
                    self.forward_media();
                }
                if !self.ink_incoming.is_empty() {
                    self.forward_ink();
                }
                continue;
            }
            let now = Instant::now();
            if next_expiry_check.is_none_or(|t| t <= now) {
                self.expire_silent(now);
                self.expire_speech(now);
            }
            if self.has_dead_or_closing {
                self.reap();
            }
            if self.topology_dirty {
                self.renegotiate();
            }
            if !self.sharers_asked_for_keyframes.is_empty() {
                self.ask_keyframes(now);
            }
            if self.bitrates_dirty {
                self.set_desired_bitrates(now);
            }
            if self.routes_dirty {
                self.rebuild_routes();
            }
            // Renegotiation, PLIs or bitrate changes may have queued output to transmit now.
            if !self.dirty_list.is_empty() {
                self.drain_dirty();
                if !self.media.is_empty() || !self.ink_incoming.is_empty() {
                    continue;
                }
            }
            for ev in self.events.drain(..) {
                (self.sink)(ev);
            }
            let dead_peer = self.dead_peer;
            let mut next_rtc: Option<Instant> = None;
            let mut next_exp: Option<Instant> = None;
            for p in &self.peers {
                next_rtc = min_opt(next_rtc, Some(p.next_timeout));
                next_exp = min_opt(next_exp, p.dead_at(dead_peer));
                next_exp = min_opt(next_exp, p.speech.expires_at());
            }
            next_expiry_check = next_exp;
            let next = min_opt(next_rtc, next_exp);
            // Windows timers round an elapsed deadline up to the next tick: handle it now.
            let now = Instant::now();
            if next.is_some_and(|t| t <= now) {
                self.timeout_due(now);
                continue;
            }
            let sleep = async {
                match next {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                Some(cmd) = self.cmds.recv() => {
                    self.handle_cmd(cmd);
                    while let Ok(cmd) = self.cmds.try_recv() {
                        self.handle_cmd(cmd);
                    }
                }
                r = self.socket.recv_from(&mut buf) => match r {
                    Ok((n, source)) => {
                        self.handle_datagram(Protocol::Udp, &buf[..n], source);
                        for _ in 1..UDP_RECV_BATCH {
                            match self.socket.try_recv_from(&mut buf) {
                                Ok((n, source)) => {
                                    self.handle_datagram(Protocol::Udp, &buf[..n], source);
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                                Err(e) if is_remote_noise(&e) => {
                                    self.counters.ignored_datagrams += 1;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    Err(e) if is_remote_noise(&e) => self.counters.ignored_datagrams += 1,
                    Err(e) => {
                        self.counters.recv_errors += 1;
                        if last_error_log.is_none_or(|t| t.elapsed() >= RECV_ERROR_LOG_EVERY) {
                            warn!(error = %e, recv_errors = self.counters.recv_errors, "udp recv failed");
                            last_error_log = Some(Instant::now());
                        }
                        tokio::time::sleep(RECV_ERROR_PAUSE).await;
                    }
                },
                Some(frame) = self.tcp.next_frame() => {
                    if self.handle_datagram(Protocol::Tcp, &frame.data, frame.remote) {
                        self.tcp.accepted(frame.remote, Instant::now());
                    }
                }
                () = sleep => self.timeout_due(Instant::now()),
                _ = bitrate_tick.tick() => {
                    if !self.peers.is_empty() {
                        self.bitrates_dirty = true;
                    }
                }
                _ = beat.tick() => {
                    self.report_dropped();
                    self.retry_keyframes(Instant::now());
                    self.tcp.expire(Instant::now());
                }
                _ = stats.tick() => self.log_stats(),
            }
        }
        for i in 0..self.peers.len() {
            let _ = self.peers[i].rtc.close();
            self.mark_dirty(i);
        }
        // One last drain sends the DTLS close_notify of every peer.
        self.drain_dirty();
        info!(
            peers = self.peers.len(),
            ignored_datagrams = self.counters.ignored_datagrams,
            dropped_datagrams = self.counters.dropped_datagrams,
            recv_errors = self.counters.recv_errors,
            "sfu stopped"
        );
        self.tcp.shutdown().await;
    }

    fn handle_cmd(&mut self, SfuCmd { user, vsid, op }: SfuCmd) {
        match op {
            SfuOp::Join { muted } => return self.join(user, vsid, muted),
            SfuOp::Answer { rev, sdp } => return self.answer(user, vsid, rev, sdp),
            _ => {}
        }
        let Some(idx) = self.peer_index(&user, vsid) else {
            return;
        };
        match op {
            SfuOp::Join { .. } | SfuOp::Answer { .. } => unreachable!("handled above"),
            SfuOp::Leave => {
                info!(%user, vsid = vsid.get(), "peer leaving");
                self.peers[idx].close();
                self.mark_dirty(idx);
                self.forget_viewers_of(&user);
                self.has_dead_or_closing = true;
                self.topology_dirty = true;
                self.routes_dirty = true;
                self.bitrates_dirty = true;
            }
            SfuOp::SetMuted { muted } => {
                debug!(%user, muted, "mute");
                let p = &mut self.peers[idx];
                p.muted = muted;
                // The Lobby ends the Member's speaking with the mute itself.
                if muted {
                    p.speech.clear();
                }
            }
            SfuOp::StartShare { quality, audio } => {
                info!(%user, ?quality, audio, "share starting");
                let p = &mut self.peers[idx];
                p.share_wanted = Some(ShareWanted {
                    quality,
                    audio,
                    source: None,
                });
                if let Some(s) = &mut p.share {
                    s.video_seen = false;
                    s.last_keyframe_req = None;
                }
                self.topology_dirty = true;
                self.routes_dirty = true;
                self.bitrates_dirty = true;
            }
            SfuOp::SetShareAudio { audio } => {
                debug!(%user, audio, "share audio");
                if let Some(wanted) = &mut self.peers[idx].share_wanted {
                    wanted.audio = audio;
                }
            }
            SfuOp::ShareSource { size } => {
                if let Some(wanted) = &mut self.peers[idx].share_wanted {
                    wanted.source = Some(size);
                    self.bitrates_dirty = true;
                }
            }
            SfuOp::StopShare => {
                info!(%user, "share stopping");
                let p = &mut self.peers[idx];
                p.share_wanted = None;
                p.ink_drawing = None;
                self.forget_viewers_of(&user);
                self.topology_dirty = true;
                self.routes_dirty = true;
                self.bitrates_dirty = true;
            }
            SfuOp::SetDrawing { active } => {
                debug!(%user, ?active, "drawing state");
                self.peers[idx].ink_drawing = active;
            }
            SfuOp::Watch { sharer } => {
                info!(viewer = %user, %sharer, "watch");
                // A line still pointed at this Sharer resumes without an offer.
                if self.peers[idx].watch_asked(&sharer, Instant::now()) {
                    self.sharers_asked_for_keyframes.push(sharer);
                }
                self.topology_dirty = true;
                self.routes_dirty = true;
                self.bitrates_dirty = true;
            }
            SfuOp::Unwatch => {
                info!(viewer = %user, "unwatch");
                self.peers[idx].unwatch();
                self.topology_dirty = true;
                self.routes_dirty = true;
                self.bitrates_dirty = true;
            }
            SfuOp::Restart => {
                let p = &mut self.peers[idx];
                if p.restart.want() {
                    p.restart_wanted("client asked");
                    self.topology_dirty = true;
                }
            }
        }
    }

    fn forget_viewers_of(&mut self, sharer: &UserId) {
        for p in &mut self.peers {
            p.share_ended(sharer);
        }
        self.routes_dirty = true;
    }

    fn peer_index(&self, user: &UserId, vsid: VoiceSessionId) -> Option<usize> {
        self.peers
            .iter()
            .position(|p| &p.user == user && p.vsid == vsid && !p.closing)
    }

    /// A UDP datagram or a TCP frame; `true` if a peer accepted it.
    fn handle_datagram(&mut self, proto: Protocol, data: &[u8], source: SocketAddr) -> bool {
        let Ok(contents) = data.try_into() else {
            self.counters.ignored_datagrams += 1;
            return false;
        };
        let source = canonical(source);
        let port = match proto {
            Protocol::Tcp => self.tcp_port,
            _ => self.port,
        };
        let destination = SocketAddr::new(local_ip_for(&self.advertise, source.ip()), port);
        let now = Instant::now();
        let input = Input::Receive(
            now,
            Receive {
                proto,
                source,
                destination,
                contents,
            },
        );
        let cached = self
            .addr_index
            .get(&(proto, source))
            .copied()
            .filter(|&i| self.peers.get(i).is_some_and(|p| p.rtc.accepts(&input)));
        let idx = match cached {
            Some(i) => Some(i),
            None => {
                let found = self.peers.iter().position(|p| p.rtc.accepts(&input));
                if let Some(i) = found {
                    self.addr_index.insert((proto, source), i);
                }
                found
            }
        };
        match idx {
            Some(i) => {
                let p = &mut self.peers[i];
                p.last_heard = Some(now);
                if p.restart
                    .on_datagram(data, proto, source, p.connected, p.path, now)
                {
                    p.restart_wanted("client moved to another pair");
                    self.topology_dirty = true;
                }
                let p = &mut self.peers[i];
                if let Err(e) = p.rtc.handle_input(input) {
                    warn!(user = %p.user, error = %e, "peer input failed");
                    p.rtc.disconnect();
                    self.has_dead_or_closing = true;
                }
                self.mark_dirty(i);
                true
            }
            None => {
                self.counters.ignored_datagrams += 1;
                false
            }
        }
    }

    /// A silent peer is disconnected, so [`Self::reap`] reports it lost.
    fn expire_silent(&mut self, now: Instant) {
        let dead_peer = self.dead_peer;
        for i in 0..self.peers.len() {
            if self.peers[i].dead_at(dead_peer).is_some_and(|t| t <= now) {
                let p = &mut self.peers[i];
                info!(user = %p.user, vsid = p.vsid.get(), restart = ?p.restart, "peer silent");
                p.rtc.disconnect();
                self.has_dead_or_closing = true;
                self.mark_dirty(i);
            }
        }
    }

    /// A Member whose voiced packets stopped coming (muted, DTX, loss) stops speaking.
    fn expire_speech(&mut self, now: Instant) {
        for p in &mut self.peers {
            if p.speech.expired(now) && !p.closing {
                self.events.push(SfuEvent {
                    user: p.user.clone(),
                    vsid: p.vsid,
                    kind: SfuEventKind::Speaking(false),
                });
            }
        }
    }

    fn timeout_due(&mut self, now: Instant) {
        for i in 0..self.peers.len() {
            let p = &mut self.peers[i];
            if !p.rtc.is_alive() || p.next_timeout > now {
                continue;
            }
            if let Err(e) = p.rtc.handle_input(Input::Timeout(now)) {
                warn!(user = %p.user, error = %e, "peer timeout failed");
                p.rtc.disconnect();
                self.has_dead_or_closing = true;
            }
            self.mark_dirty(i);
        }
    }

    fn drain_dirty(&mut self) {
        let mut list = std::mem::take(&mut self.dirty_list);
        for i in list.drain(..) {
            if i < self.dirty.len() {
                self.dirty[i] = false;
                self.drain(i);
            }
        }
        self.dirty_list = list;
    }

    /// Polls one peer until it yields a timeout. Media is collected for forwarding afterwards,
    /// since two peers cannot be borrowed at once.
    fn drain(&mut self, i: usize) {
        loop {
            let p = &mut self.peers[i];
            if !p.rtc.is_alive() {
                self.has_dead_or_closing = true;
                return;
            }
            match p.rtc.poll_output() {
                Ok(Output::Timeout(t)) => {
                    p.next_timeout = t;
                    // Once close packets are flushed, end the Rtc locally: with an SCTP
                    // DataChannel str0m otherwise waits for a vanished peer's SHUTDOWN-ACK.
                    if p.closing {
                        p.rtc.disconnect();
                        self.has_dead_or_closing = true;
                    }
                    return;
                }
                Ok(Output::Transmit(t)) => {
                    // ICE answers each check on the path it came by; the rest goes by the
                    // nominated pair.
                    if !is_stun(&t.contents) {
                        let path = match t.proto {
                            Protocol::Tcp => MediaPath::Tcp,
                            _ => MediaPath::Udp,
                        };
                        if p.path != Some(path) {
                            info!(user = %p.user, vsid = p.vsid.get(), ?path, "media path");
                            p.path = Some(path);
                            #[cfg(any(test, feature = "test-support"))]
                            self.probe
                                .paths
                                .lock()
                                .expect("media paths")
                                .insert(p.user.clone(), path);
                        }
                    }
                    // Never waits: a full send buffer or stream queue drops the datagram, which
                    // RTP/RTCP recover with NACK and ICE/DTLS with retransmits.
                    let sent = match t.proto {
                        Protocol::Tcp => self.tcp.send(t.destination, &t.contents),
                        _ => {
                            let to = on_wire(self.v6, t.destination);
                            let sent = self.socket.try_send_to(&t.contents, to).is_ok();
                            if sent {
                                self.probe
                                    .udp_bytes_sent
                                    .fetch_add(t.contents.len() as u64, Ordering::Relaxed);
                            }
                            sent
                        }
                    };
                    if !sent {
                        self.counters.dropped_datagrams += 1;
                    }
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected if !p.connected && !p.closing => {
                        p.connected = true;
                        info!(user = %p.user, vsid = p.vsid.get(), "peer connected");
                        self.events.push(SfuEvent {
                            user: p.user.clone(),
                            vsid: p.vsid,
                            kind: SfuEventKind::Connected,
                        });
                        self.topology_dirty = true;
                        self.routes_dirty = true;
                        self.bitrates_dirty = true;
                    }
                    Event::IceConnectionStateChange(state) => {
                        debug!(user = %p.user, ?state, "ice");
                        // An ice-lite agent reports Completed, never Connected.
                        if state.is_connected() && p.restart.ice_connected() {
                            info!(user = %p.user, vsid = p.vsid.get(), "ice restarted");
                        }
                    }
                    Event::MediaData(data) => self.media.push((i, data)),
                    Event::ChannelOpen(cid, _) if p.ink_channel == Some(cid) && !p.closing => {
                        p.ink_open = true;
                        debug!(user = %p.user, vsid = p.vsid.get(), "ink channel open");
                    }
                    Event::ChannelClose(cid) if p.ink_channel == Some(cid) => {
                        p.ink_open = false;
                    }
                    Event::ChannelData(cd)
                        if p.ink_channel == Some(cd.id) && !p.closing && !cd.binary =>
                    {
                        if cd.data.len() <= INK_MAX_BATCH_BYTES {
                            self.ink_incoming.push((i, cd.data));
                        }
                    }
                    Event::KeyframeRequest(req) => {
                        if let Some(w) = p.watch.iter().find(|w| w.mid == req.mid)
                            && let Some(source) = w.source.assigned()
                        {
                            debug!(viewer = %p.user, sharer = %source, kind = ?req.kind, "viewer keyframe request");
                            self.sharers_asked_for_keyframes.push(source.clone());
                        }
                    }
                    Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                        trace!(user = %p.user, %estimate, "downlink estimate");
                        p.downlink_bps = Some(estimate.as_u64());
                    }
                    _ => {}
                },
                Err(e) => {
                    warn!(user = %p.user, error = %e, "peer output failed");
                    p.rtc.disconnect();
                    self.has_dead_or_closing = true;
                    return;
                }
            }
        }
    }

    fn reap(&mut self) {
        let events = &mut self.events;
        let lost = &self.probe.lost;
        let before = self.peers.len();
        let mut gone = Vec::new();
        self.peers.retain(|p| {
            if p.rtc.is_alive() {
                return true;
            }
            if !p.closing {
                info!(user = %p.user, vsid = p.vsid.get(), "peer lost");
                lost.fetch_add(1, Ordering::Relaxed);
                events.push(SfuEvent {
                    user: p.user.clone(),
                    vsid: p.vsid,
                    kind: SfuEventKind::Lost,
                });
            }
            gone.push(p.user.clone());
            false
        });
        for user in gone {
            self.forget_viewers_of(&user);
        }
        let still_closing = self.peers.iter().any(|p| p.closing || !p.rtc.is_alive());
        self.has_dead_or_closing = still_closing;
        if self.peers.len() != before {
            self.addr_index.clear();
            self.dirty.clear();
            self.dirty.resize(self.peers.len(), false);
            self.dirty_list.clear();
            for i in 0..self.peers.len() {
                self.mark_dirty(i);
            }
            self.topology_dirty = true;
            self.routes_dirty = true;
            self.bitrates_dirty = true;
        }
        self.probe.live.store(self.peers.len(), Ordering::Relaxed);
    }

    fn log_stats(&self) {
        for p in self.peers.iter().filter(|p| !p.closing) {
            info!(
                user = %p.user,
                vsid = p.vsid.get(),
                connected = p.connected,
                muted = p.muted,
                received = p.received,
                forwarded = p.forwarded,
                muted_dropped = p.muted_dropped,
                over_budget_dropped = p.over_budget_dropped,
                sharing = ?p.share_wanted.filter(|_| p.share.is_some()),
                watching = ?p.watched(),
                video_received = p.video_received,
                video_forwarded = p.video_forwarded,
                share_audio_received = p.share_audio_received,
                share_audio_forwarded = p.share_audio_forwarded,
                keyframe_requests = p.keyframe_requests,
                mlines = p.mlines(),
                "sfu peer"
            );
        }
    }
}

fn min_opt(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}
