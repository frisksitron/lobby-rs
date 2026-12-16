//! Load-tests a real `lobby-server` across its three scaling dimensions:
//! 1. `chat`: N authenticated SSE clients with M active senders measuring broadcast latency,
//!    delivery ratio, slow-consumer kicks, and disconnects.
//! 2. `voice`: N full ICE + DTLS-SRTP peers with K active Opus talkers (50 pps) measuring SFU
//!    forwarding latency, inter-arrival jitter, packet loss, and connect success.
//! 3. `share`: S Screen Sharers streaming H.264 Annex-B frames at a target FPS/bitrate to W
//!    Watchers over full ICE + DTLS-SRTP, measuring watcher FPS, throughput, gaps, and latency.
//!
//! Run in release mode (for accurate numbers and low load-generator overhead):
//!
//! ```text
//! cargo run --release -p lobby-client --example server_bench -- \
//!     chat --url http://127.0.0.1:8080 --tokens tokens.json --clients 200 --senders 20
//! ```

use std::{
    collections::HashMap,
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use lobby_protocol::{
    ConnId, RestMessageSend, Rid, RtcTrack, Sdp, TrackPurpose, UserId,
    encoder::{BWE_START_BPS, H264_LEVEL, Quality, desired_bps},
    generated::{
        ChatEvent as GenChatEvent, ClosedReason, Operation, RtcAnswer as GenRtcAnswer,
        ShareStart as GenShareStart, ShareWatch as GenShareWatch, SseEvent,
        VoiceFlags as GenVoiceFlags, paths as gen_paths,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use socket2::{Domain, Protocol as SockProto, Socket, Type};
use str0m::{
    Candidate, Event, IceConnectionState, Input, Output, Rtc,
    bwe::Bitrate,
    change::SdpOffer,
    format::Codec,
    media::{Frequency, MediaTime, Mid, Pt},
    net::{Protocol, Receive},
};
use tokio::{
    net::UdpSocket,
    sync::{Barrier, mpsc},
    time::MissedTickBehavior,
};
use tokio_util::sync::CancellationToken;

const H264_PT: u8 = 108;
const H264_RTX_PT: u8 = 109;
const UDP_SOCKET_BUFFER: usize = 4 * 1024 * 1024;
const RECV_BUFFER: usize = 2048;
const STAMP_MAGIC: &[u8; 4] = b"LBYB";
const STAMP_LEN: usize = 4 + 16 + 16;

// Minimal valid H.264 Baseline SPS/PPS NAL units so str0m's packetizer/depacketizer treat
// keyframes identically to a real encoder stream.
const H264_SPS: &[u8] = &[
    0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x15, 0x8c, 0x8d, 0x40, 0xa0, 0xcb, 0xcf, 0x00, 0xf0,
    0x88, 0x46, 0xa0,
];
const H264_PPS: &[u8] = &[0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80];

#[derive(Debug, Clone, Deserialize)]
struct TokenEntry {
    #[allow(dead_code)]
    user_id: String,
    token: String,
}

#[derive(Debug)]
enum Command {
    Chat(ChatArgs),
    Voice(VoiceArgs),
    Share(ShareArgs),
}

#[derive(Debug)]
struct ChatArgs {
    url: String,
    tokens: PathBuf,
    clients: usize,
    senders: usize,
    interval_ms: u64,
    payload_bytes: usize,
    warmup_secs: u64,
    duration_secs: u64,
    connect_concurrency: usize,
}

#[derive(Debug)]
struct VoiceArgs {
    url: String,
    tokens: PathBuf,
    peers: usize,
    talkers: usize,
    opus_bytes: usize,
    warmup_secs: u64,
    duration_secs: u64,
    join_stagger_ms: u64,
}

#[derive(Debug)]
struct ShareArgs {
    url: String,
    tokens: PathBuf,
    sharers: usize,
    watchers: usize,
    fps: u32,
    bitrate_kbps: u32,
    keyframe_secs: u64,
    warmup_secs: u64,
    duration_secs: u64,
    join_stagger_ms: u64,
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn now_us() -> u64 {
    epoch().elapsed().as_micros() as u64
}

fn encode_stamp(buf: &mut Vec<u8>, ts_us: u64, seq: u64) {
    // Uppercase ASCII hex contains no 0x00 bytes, so Annex-B start-code scanning never splits it.
    let s = format!("LBYB{ts_us:016X}{seq:016X}");
    buf.extend_from_slice(s.as_bytes());
}

fn decode_stamp(bytes: &[u8]) -> Option<(u64, u64)> {
    let pos = bytes
        .windows(STAMP_MAGIC.len())
        .position(|w| w == STAMP_MAGIC)?;
    let slice = bytes.get(pos..pos + STAMP_LEN)?;
    let text = std::str::from_utf8(slice).ok()?;
    let ts = u64::from_str_radix(&text[4..20], 16).ok()?;
    let seq = u64::from_str_radix(&text[20..36], 16).ok()?;
    Some((ts, seq))
}

fn build_opus_payload(size: usize, ts_us: u64, seq: u64) -> Vec<u8> {
    let total = size.max(1 + STAMP_LEN);
    let mut out = Vec::with_capacity(total);
    // 20 ms fullband Opus TOC byte.
    out.push(0xfc);
    encode_stamp(&mut out, ts_us, seq);
    out.resize(total, 0x5a);
    out
}

fn build_h264_frame(size: usize, keyframe: bool, ts_us: u64, seq: u64) -> Vec<u8> {
    let header_len = if keyframe {
        H264_SPS.len() + H264_PPS.len() + 5
    } else {
        5
    };
    let total = size.max(header_len + STAMP_LEN);
    let mut out = Vec::with_capacity(total);
    if keyframe {
        out.extend_from_slice(H264_SPS);
        out.extend_from_slice(H264_PPS);
        // IDR slice NAL (type 5).
        out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65]);
    } else {
        // Non-IDR slice NAL (type 1).
        out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x41]);
    }
    encode_stamp(&mut out, ts_us, seq);
    out.resize(total, 0x5a);
    out
}

#[derive(Debug, Default, Serialize)]
struct LatencyStats {
    samples: usize,
    min_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
}

fn summarize_us(mut values: Vec<u64>) -> LatencyStats {
    if values.is_empty() {
        return LatencyStats::default();
    }
    values.sort_unstable();
    let pick = |pct: f64| -> f64 {
        let idx = (((values.len() - 1) as f64) * pct).round() as usize;
        values[idx.min(values.len() - 1)] as f64 / 1000.0
    };
    LatencyStats {
        samples: values.len(),
        min_ms: values[0] as f64 / 1000.0,
        p50_ms: pick(0.50),
        p95_ms: pick(0.95),
        p99_ms: pick(0.99),
        max_ms: *values.last().unwrap_or(&0) as f64 / 1000.0,
    }
}

/// Bounded reservoir of latency samples so high-rate runs never blow RAM on the load generator.
#[derive(Default)]
struct SampleBuf {
    cap: usize,
    seen: u64,
    samples: Vec<u64>,
}

impl SampleBuf {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            seen: 0,
            samples: Vec::with_capacity(cap.min(65_536)),
        }
    }

    fn push(&mut self, value: u64) {
        self.seen += 1;
        if self.samples.len() < self.cap {
            self.samples.push(value);
        } else {
            // Deterministic multiplicative hash stride for uniform reservoir sampling.
            let slot =
                (self.seen.wrapping_mul(6364136223846793005).wrapping_add(1) >> 32) % self.seen;
            if (slot as usize) < self.cap {
                self.samples[slot as usize] = value;
            }
        }
    }

    fn merge(&mut self, other: Vec<u64>) {
        for v in other {
            self.push(v);
        }
    }
}

/// Captures this process's CPU ticks on Linux (`/proc/self/stat`) so reports can prove the load
/// generator itself was not CPU-saturated.
#[derive(Clone, Copy)]
struct ProcCpuSample {
    wall: Instant,
    proc_ticks: Option<u64>,
}

fn sample_proc_cpu() -> ProcCpuSample {
    ProcCpuSample {
        wall: Instant::now(),
        proc_ticks: read_self_cpu_ticks(),
    }
}

fn proc_cpu_cores_used(start: ProcCpuSample, end: ProcCpuSample) -> Option<f64> {
    let dt = end.wall.saturating_duration_since(start.wall).as_secs_f64();
    if dt <= 0.0 {
        return None;
    }
    let a = start.proc_ticks?;
    let b = end.proc_ticks?;
    let hz = clock_ticks_per_sec();
    Some((b.saturating_sub(a) as f64) / (dt * hz))
}

#[cfg(target_os = "linux")]
fn read_self_cpu_ticks() -> Option<u64> {
    let text = fs::read_to_string("/proc/self/stat").ok()?;
    let after_comm = text.rsplit_once(") ")?.1;
    let mut fields = after_comm.split_whitespace();
    let utime: u64 = fields.nth(11)?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some(utime + stime)
}

#[cfg(not(target_os = "linux"))]
fn read_self_cpu_ticks() -> Option<u64> {
    None
}

fn clock_ticks_per_sec() -> f64 {
    // Linux exports /proc/self/stat times in USER_HZ (always 100 ticks/sec on x86_64/arm64).
    100.0
}

fn load_tokens(path: &PathBuf, needed: usize) -> Result<Vec<TokenEntry>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tokens: Vec<TokenEntry> =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if tokens.len() < needed {
        return Err(format!(
            "{} has {} tokens, need at least {needed}",
            path.display(),
            tokens.len()
        ));
    }
    Ok(tokens.into_iter().take(needed).collect())
}

fn run_tag() -> u32 {
    static TAG: OnceLock<u32> = OnceLock::new();
    *TAG.get_or_init(rand::random)
}

fn next_rid(prefix: &str, client_ix: usize, seq: u64) -> Rid {
    let tag = run_tag();
    let raw = format!("{prefix}-{tag:08x}-{client_ix:04}-{seq:06}");
    raw.parse().expect("valid rid")
}

fn parse_args() -> Result<Command, String> {
    let mut args = std::env::args().skip(1);
    let sub = args.next().ok_or_else(usage)?;
    let mut map: HashMap<String, String> = HashMap::new();
    while let Some(flag) = args.next() {
        if flag == "-h" || flag == "--help" {
            return Err(usage());
        }
        let val = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}\n{}", usage()))?;
        map.insert(flag, val);
    }
    let req = |k: &str| -> Result<String, String> {
        map.get(k)
            .cloned()
            .ok_or_else(|| format!("missing {k}\n{}", usage()))
    };
    let opt_u64 = |k: &str, d: u64| -> Result<u64, String> {
        match map.get(k) {
            Some(v) => v.parse().map_err(|_| format!("invalid {k}: {v}")),
            None => Ok(d),
        }
    };
    let opt_usize = |k: &str, d: usize| -> Result<usize, String> {
        match map.get(k) {
            Some(v) => v.parse().map_err(|_| format!("invalid {k}: {v}")),
            None => Ok(d),
        }
    };
    let opt_u32 = |k: &str, d: u32| -> Result<u32, String> {
        match map.get(k) {
            Some(v) => v.parse().map_err(|_| format!("invalid {k}: {v}")),
            None => Ok(d),
        }
    };

    match sub.as_str() {
        "chat" => Ok(Command::Chat(ChatArgs {
            url: req("--url")?,
            tokens: PathBuf::from(req("--tokens")?),
            clients: opt_usize("--clients", 100)?,
            senders: opt_usize("--senders", 10)?,
            interval_ms: opt_u64("--interval-ms", 1000)?,
            payload_bytes: opt_usize("--payload-bytes", 64)?,
            warmup_secs: opt_u64("--warmup-secs", 3)?,
            duration_secs: opt_u64("--duration-secs", 15)?,
            connect_concurrency: opt_usize("--connect-concurrency", 32)?,
        })),
        "voice" => Ok(Command::Voice(VoiceArgs {
            url: req("--url")?,
            tokens: PathBuf::from(req("--tokens")?),
            peers: opt_usize("--peers", 10)?,
            talkers: opt_usize("--talkers", 2)?,
            opus_bytes: opt_usize("--opus-bytes", 80)?,
            warmup_secs: opt_u64("--warmup-secs", 5)?,
            duration_secs: opt_u64("--duration-secs", 15)?,
            join_stagger_ms: opt_u64("--join-stagger-ms", 50)?,
        })),
        "share" => Ok(Command::Share(ShareArgs {
            url: req("--url")?,
            tokens: PathBuf::from(req("--tokens")?),
            sharers: opt_usize("--sharers", 1)?,
            watchers: opt_usize("--watchers", 5)?,
            fps: opt_u32("--fps", 60)?,
            bitrate_kbps: opt_u32("--bitrate-kbps", 6000)?,
            keyframe_secs: opt_u64("--keyframe-secs", 2)?,
            warmup_secs: opt_u64("--warmup-secs", 5)?,
            duration_secs: opt_u64("--duration-secs", 15)?,
            join_stagger_ms: opt_u64("--join-stagger-ms", 75)?,
        })),
        other => Err(format!("unknown subcommand {other:?}\n{}", usage())),
    }
}

fn usage() -> String {
    "\
usage: server_bench <chat|voice|share> --url <ws://.../ws> --tokens <tokens.json> [options]

chat options:
  --clients N             total connected WebSocket clients (default 100)
  --senders M             active senders (default 10)
  --interval-ms MS        delay between messages per sender (default 1000)
  --payload-bytes N       message body size in bytes (default 64)
  --warmup-secs S         warmup before recording metrics (default 3)
  --duration-secs S       measured window in seconds (default 15)
  --connect-concurrency N max concurrent WS handshakes (default 32)

voice options:
  --peers N               total peers in Voice (default 10)
  --talkers K             peers actively sending 50 pps Opus frames (default 2)
  --opus-bytes B          synthetic Opus payload size in bytes (default 80)
  --warmup-secs S         warmup after ICE connect before recording (default 5)
  --duration-secs S       measured window in seconds (default 15)
  --join-stagger-ms MS    stagger between VOICE_JOIN calls (default 50)

share options:
  --sharers S             concurrent Screen Sharers (default 1)
  --watchers W            concurrent Watchers distributed across sharers (default 5)
  --fps F                 frames per second per sharer (default 60)
  --bitrate-kbps K        target video bitrate per sharer in kbps (default 6000)
  --keyframe-secs S       periodic keyframe interval (default 2)
  --warmup-secs S         warmup before recording metrics (default 5)
  --duration-secs S       measured window in seconds (default 15)
  --join-stagger-ms MS    stagger between peer joins (default 75)"
        .into()
}

// ---------------------------------------------------------------------------
// Chat / WebSocket benchmark
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ChatCounters {
    connected: AtomicU64,
    connect_errors: AtomicU64,
    messages_sent: AtomicU64,
    deliveries_received: AtomicU64,
    ws_errors: AtomicU64,
    slow_consumer_kicks: AtomicU64,
    disconnects: AtomicU64,
    recording: AtomicBool,
    handshake_us: Mutex<Vec<u64>>,
    latencies: Mutex<SampleBuf>,
}

async fn run_chat(args: ChatArgs) -> Result<(), String> {
    let tokens = load_tokens(&args.tokens, args.clients)?;
    let senders = args.senders.min(args.clients);
    let counters = Arc::new(ChatCounters {
        latencies: Mutex::new(SampleBuf::new(200_000)),
        ..ChatCounters::default()
    });
    let stop = CancellationToken::new();
    let all_ready = Arc::new(Barrier::new(args.clients + 1));
    let connect_sem = Arc::new(tokio::sync::Semaphore::new(args.connect_concurrency.max(1)));

    let connect_start = Instant::now();
    let mut handles = Vec::with_capacity(args.clients);
    for (ix, entry) in tokens.into_iter().enumerate() {
        let url = args.url.clone();
        let counters = counters.clone();
        let stop = stop.clone();
        let all_ready = all_ready.clone();
        let sem = connect_sem.clone();
        let is_sender = ix < senders;
        let interval_ms = args.interval_ms.max(1);
        let payload_bytes = args.payload_bytes;
        handles.push(tokio::spawn(async move {
            chat_client_task(
                ix,
                url,
                entry.token,
                is_sender,
                interval_ms,
                payload_bytes,
                counters,
                all_ready,
                sem,
                stop,
            )
            .await;
        }));
    }

    all_ready.wait().await;
    let connect_elapsed_ms = connect_start.elapsed().as_secs_f64() * 1000.0;
    let connected = counters.connected.load(Ordering::Relaxed);
    eprintln!(
        "[chat] {connected}/{} connected in {connect_elapsed_ms:.0} ms; warming up {}s...",
        args.clients, args.warmup_secs
    );

    tokio::time::sleep(Duration::from_secs(args.warmup_secs)).await;
    let cpu_start = sample_proc_cpu();
    counters.recording.store(true, Ordering::SeqCst);
    let measure_start = Instant::now();
    tokio::time::sleep(Duration::from_secs(args.duration_secs)).await;
    counters.recording.store(false, Ordering::SeqCst);
    let measured_secs = measure_start.elapsed().as_secs_f64();
    let cpu_end = sample_proc_cpu();

    stop.cancel();
    for h in handles {
        let _ = h.await;
    }

    let sent = counters.messages_sent.load(Ordering::Relaxed);
    let received = counters.deliveries_received.load(Ordering::Relaxed);
    let expected = sent.saturating_mul(connected);
    let delivery_ratio = if expected > 0 {
        received as f64 / expected as f64
    } else {
        0.0
    };
    let handshake = summarize_us(std::mem::take(&mut *counters.handshake_us.lock().unwrap()));
    let latency = summarize_us(std::mem::take(
        &mut counters.latencies.lock().unwrap().samples,
    ));

    let report = json!({
        "mode": "chat",
        "clients_requested": args.clients,
        "clients_connected": connected,
        "connect_errors": counters.connect_errors.load(Ordering::Relaxed),
        "connect_total_ms": connect_elapsed_ms,
        "handshake_latency": handshake,
        "senders": senders,
        "interval_ms": args.interval_ms,
        "payload_bytes": args.payload_bytes,
        "measured_secs": measured_secs,
        "messages_sent": sent,
        "send_rate_msg_s": sent as f64 / measured_secs.max(0.001),
        "deliveries_received": received,
        "deliveries_expected": expected,
        "deliveries_per_sec": received as f64 / measured_secs.max(0.001),
        "delivery_ratio": delivery_ratio,
        "broadcast_latency": latency,
        "ws_errors": counters.ws_errors.load(Ordering::Relaxed),
        "slow_consumer_kicks": counters.slow_consumer_kicks.load(Ordering::Relaxed),
        "disconnects": counters.disconnects.load(Ordering::Relaxed),
        "loadgen_cpu_cores": proc_cpu_cores_used(cpu_start, cpu_end),
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    eprintln!(
        "[chat] sent={sent} deliveries={received}/{expected} ({:.2}%) p50={:.2}ms p95={:.2}ms p99={:.2}ms kicks={} errs={}",
        delivery_ratio * 100.0,
        latency.p50_ms,
        latency.p95_ms,
        latency.p99_ms,
        counters.slow_consumer_kicks.load(Ordering::Relaxed),
        counters.ws_errors.load(Ordering::Relaxed),
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn chat_client_task(
    ix: usize,
    url: String,
    token: String,
    is_sender: bool,
    interval_ms: u64,
    payload_bytes: usize,
    counters: Arc<ChatCounters>,
    all_ready: Arc<Barrier>,
    connect_sem: Arc<tokio::sync::Semaphore>,
    stop: CancellationToken,
) {
    let permit = match connect_sem.acquire().await {
        Ok(p) => p,
        Err(_) => {
            all_ready.wait().await;
            return;
        }
    };
    let t0 = Instant::now();
    let http = reqwest::Client::new();
    let base = normalize_base_url(&url);
    let (mut stream, _me, conn_id, hb_ms) = match open_sse(&http, &base, &token).await {
        Ok(v) => {
            counters
                .handshake_us
                .lock()
                .unwrap()
                .push(t0.elapsed().as_micros() as u64);
            counters.connected.fetch_add(1, Ordering::Relaxed);
            v
        }
        Err(e) => {
            if counters.connect_errors.fetch_add(1, Ordering::Relaxed) < 5 {
                eprintln!("[chat] client {ix} connect failed: {e}");
            }
            drop(permit);
            all_ready.wait().await;
            return;
        }
    };
    drop(permit);
    all_ready.wait().await;

    let mut local_latencies = Vec::with_capacity(2048);
    let mut hb_tick = tokio::time::interval(Duration::from_millis(u64::from(hb_ms.max(100))));
    hb_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let msg_url = format!("{base}{}", Operation::SendMessage.path());
    let hb_url = format!("{base}{}", gen_paths::connection_heartbeat(&conn_id));

    // Run outgoing HTTP POSTs concurrently so draining the SSE stream never blocks on POST RTT,
    // and drain each response body so reqwest reuses the HTTP/1.1 keep-alive socket.
    let sender_task = if is_sender {
        let http = http.clone();
        let token = token.clone();
        let counters = counters.clone();
        let stop = stop.clone();
        Some(tokio::spawn(async move {
            let mut send_tick = tokio::time::interval(Duration::from_millis(interval_ms));
            send_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            if interval_ms > 1 {
                let phase = (ix as u64 * 997) % interval_ms;
                tokio::time::sleep(Duration::from_millis(phase)).await;
                send_tick.reset();
            }
            let pad_len = payload_bytes.saturating_sub(STAMP_LEN);
            let pad: String = "x".repeat(pad_len);
            let mut seq = 0u64;
            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => break,
                    _ = send_tick.tick() => {
                        seq += 1;
                        let rec = counters.recording.load(Ordering::Relaxed);
                        let ts = now_us();
                        let tag = if rec { "LBYB" } else { "WARM" };
                        let content = format!("{tag}{ts:016X}{seq:016X}{pad}");
                        let nonce = next_rid("chat", ix, seq);
                        let body = RestMessageSend {
                            content,
                            nonce,
                            attachment_ids: Vec::new(),
                            reply_to: None,
                        };
                        match http.post(&msg_url).bearer_auth(&token).json(&body).send().await {
                            Ok(resp) => {
                                let ok = resp.status().is_success();
                                let _ = resp.bytes().await;
                                if ok {
                                    if rec {
                                        counters.messages_sent.fetch_add(1, Ordering::Relaxed);
                                    }
                                } else {
                                    counters.ws_errors.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Err(_) => {
                                counters.ws_errors.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }))
    } else {
        None
    };

    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            _ = hb_tick.tick() => {
                if let Ok(resp) = http.post(&hb_url).bearer_auth(&token).send().await {
                    let _ = resp.bytes().await;
                }
            }
            ev = stream.next_event() => match ev {
                Some(Ok(SseEvent::Chat(ev))) => {
                    if let GenChatEvent::Created { message } = ev.event
                        && let Some((sent_us, _)) = decode_stamp(message.content.as_bytes())
                        && counters.recording.load(Ordering::Relaxed)
                    {
                        let lat = now_us().saturating_sub(sent_us);
                        counters.deliveries_received.fetch_add(1, Ordering::Relaxed);
                        if local_latencies.len() < 4096 {
                            local_latencies.push(lat);
                        }
                    }
                }
                Some(Ok(SseEvent::Closed(c))) => {
                    if c.reason == ClosedReason::SlowConsumer {
                        counters.slow_consumer_kicks.fetch_add(1, Ordering::Relaxed);
                    }
                    counters.disconnects.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => {
                    counters.disconnects.fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
        }
    }

    if let Some(t) = sender_task {
        t.abort();
    }

    if !local_latencies.is_empty() {
        counters.latencies.lock().unwrap().merge(local_latencies);
    }
}

fn normalize_base_url(url: &str) -> String {
    let base = url
        .strip_prefix("ws://")
        .map(|rest| format!("http://{rest}"))
        .or_else(|| {
            url.strip_prefix("wss://")
                .map(|rest| format!("https://{rest}"))
        })
        .unwrap_or_else(|| url.to_owned());
    base.trim_end_matches("/api/v1/ws")
        .trim_end_matches("/api/v1/events")
        .trim_end_matches('/')
        .to_owned()
}

struct SseReader {
    resp: reqwest::Response,
    buf: String,
}

impl SseReader {
    fn new(resp: reqwest::Response) -> Self {
        Self {
            resp,
            buf: String::new(),
        }
    }

    async fn next_event(&mut self) -> Option<Result<SseEvent, String>> {
        loop {
            if let Some(split) = self.buf.find("\n\n").or_else(|| self.buf.find("\r\n\r\n")) {
                let sep = if self.buf[split..].starts_with("\r\n\r\n") {
                    4
                } else {
                    2
                };
                let block = self.buf[..split].to_owned();
                self.buf.drain(..split + sep);
                let mut event = String::new();
                let mut data_lines = Vec::new();
                for line in block.lines() {
                    let line = line.trim_end_matches('\r');
                    if let Some(rest) = line.strip_prefix("event:") {
                        event = rest.trim().to_owned();
                    } else if let Some(rest) = line.strip_prefix("data:") {
                        data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
                    }
                }
                if event.is_empty() && data_lines.is_empty() {
                    continue;
                }
                let data = data_lines.join("\n");
                match SseEvent::decode(&event, &data) {
                    Ok(Some(ev)) => return Some(Ok(ev)),
                    Ok(None) => continue,
                    Err(e) => return Some(Err(format!("sse decode: {e}"))),
                }
            }
            match self.resp.chunk().await {
                Ok(Some(chunk)) => {
                    self.buf.push_str(&String::from_utf8_lossy(&chunk));
                }
                Ok(None) => return None,
                Err(e) => return Some(Err(format!("sse read: {e}"))),
            }
        }
    }
}

async fn open_sse(
    http: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<(SseReader, UserId, ConnId, u32), String> {
    let url = format!("{base}{}?presence=online", Operation::StreamEvents.path());
    let resp = http
        .get(&url)
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .send()
        .await
        .map_err(|e| format!("sse connect: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("sse status: {}", resp.status()));
    }
    let mut reader = SseReader::new(resp);
    let ready = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(ev) = reader.next_event().await {
            if let Ok(SseEvent::Ready(r)) = ev {
                return Ok((r.me, r.conn_id, r.heartbeat_ms));
            }
        }
        Err("eof before ready".to_owned())
    })
    .await
    .map_err(|_| "timeout waiting for ready".to_owned())??;
    Ok((reader, ready.0, ready.1, ready.2))
}

// ---------------------------------------------------------------------------
// Shared WebRTC (str0m) peer helpers for `voice` and `share`
// ---------------------------------------------------------------------------

fn parse_sfu_candidates(sdp: &str) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for line in sdp.lines() {
        let Some(rest) = line.strip_prefix("a=candidate:") else {
            continue;
        };
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() < 6 || !parts[2].eq_ignore_ascii_case("udp") {
            continue;
        }
        if let (Ok(ip), Ok(port)) = (parts[4].parse::<IpAddr>(), parts[5].parse::<u16>()) {
            out.push(SocketAddr::new(ip, port));
        }
    }
    out
}

fn route_local_ip(remote: SocketAddr) -> io::Result<IpAddr> {
    let bind: SocketAddr = match remote {
        SocketAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        SocketAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    };
    let sock = std::net::UdpSocket::bind(bind)?;
    sock.connect(remote)?;
    Ok(sock.local_addr()?.ip())
}

fn bind_udp_socket(ip: IpAddr) -> io::Result<(UdpSocket, SocketAddr)> {
    let domain = match ip {
        IpAddr::V4(_) => Domain::IPV4,
        IpAddr::V6(_) => Domain::IPV6,
    };
    let raw = Socket::new(domain, Type::DGRAM, Some(SockProto::UDP))?;
    let _ = raw.set_recv_buffer_size(UDP_SOCKET_BUFFER);
    let _ = raw.set_send_buffer_size(UDP_SOCKET_BUFFER);
    raw.set_nonblocking(true)?;
    raw.bind(&SocketAddr::new(ip, 0).into())?;
    let std_sock: std::net::UdpSocket = raw.into();
    let local = std_sock.local_addr()?;
    Ok((UdpSocket::from_std(std_sock)?, local))
}

struct PeerTransport {
    rtc: Rtc,
    socket: UdpSocket,
    local: SocketAddr,
    connected: bool,
    voice_uplink: Option<Mid>,
    share_uplink: Option<Mid>,
    opus_pt: Option<Pt>,
    h264_pt: Option<Pt>,
}

impl PeerTransport {
    fn open(sdp: &Sdp, share_bps: Option<u32>) -> Result<Self, String> {
        let candidates = parse_sfu_candidates(sdp.as_str());
        let mut chosen = None;
        for c in candidates {
            if let Ok(ip) = route_local_ip(c) {
                chosen = Some(ip);
                break;
            }
        }
        let ip = chosen.ok_or_else(|| "no routable UDP candidate in SDP offer".to_owned())?;
        let (socket, local) = bind_udp_socket(ip).map_err(|e| format!("bind udp: {e}"))?;

        let mut config = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .set_reordering_size_audio(1)
            .set_reordering_timeout_audio(Some(Duration::from_millis(40)))
            .enable_bwe(Some(Bitrate::bps(
                share_bps
                    .map(|b| desired_bps(u64::from(b)) + 256_000)
                    .unwrap_or(BWE_START_BPS),
            )));
        config.codec_config().add_h264(
            H264_PT.into(),
            Some(H264_RTX_PT.into()),
            true,
            H264_LEVEL.profile_level_id(),
        );
        let mut rtc = config.build(Instant::now());
        rtc.add_local_candidate(
            Candidate::host(local, Protocol::Udp).map_err(|e| format!("candidate: {e}"))?,
        );
        if let Some(bps) = share_bps {
            let target = Bitrate::bps(desired_bps(u64::from(bps)) + 256_000);
            rtc.bwe().set_bitrate(target, target);
        }
        Ok(Self {
            rtc,
            socket,
            local,
            connected: false,
            voice_uplink: None,
            share_uplink: None,
            opus_pt: None,
            h264_pt: None,
        })
    }

    fn accept_offer(&mut self, me: &UserId, sdp: &Sdp, tracks: &[RtcTrack]) -> Result<Sdp, String> {
        let offer =
            SdpOffer::from_sdp_string(sdp.as_str()).map_err(|e| format!("parse SDP offer: {e}"))?;
        let answer = self
            .rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| format!("accept SDP offer: {e}"))?;
        self.voice_uplink = tracks
            .iter()
            .find(|t| t.user_id == *me && t.purpose == TrackPurpose::VoiceAudio)
            .map(|t| Mid::from(t.mid.as_str()));
        self.share_uplink = tracks
            .iter()
            .find(|t| t.user_id == *me && t.purpose == TrackPurpose::ScreenVideo)
            .map(|t| Mid::from(t.mid.as_str()));
        self.opus_pt = None;
        self.h264_pt = None;
        Ok(Sdp::new(answer.to_sdp_string()))
    }

    fn resolve_pt(&mut self, mid: Mid, codec: Codec) -> Option<Pt> {
        let cached = match codec {
            Codec::Opus => self.opus_pt,
            Codec::H264 => self.h264_pt,
            _ => None,
        };
        if cached.is_some() {
            return cached;
        }
        let pt = self
            .rtc
            .writer(mid)?
            .payload_params()
            .find(|p| p.spec().codec == codec)
            .map(|p| p.pt());
        match codec {
            Codec::Opus => self.opus_pt = pt,
            Codec::H264 => self.h264_pt = pt,
            _ => {}
        }
        pt
    }
}

// ---------------------------------------------------------------------------
// Voice SFU benchmark
// ---------------------------------------------------------------------------

#[derive(Default)]
struct VoiceCounters {
    ice_connected: AtomicU64,
    join_errors: AtomicU64,
    voice_ended: AtomicU64,
    packets_sent: AtomicU64,
    packets_unsent: AtomicU64,
    packets_received: AtomicU64,
    bytes_received: AtomicU64,
    recording: AtomicBool,
    latencies: Mutex<SampleBuf>,
    jitters_us: Mutex<SampleBuf>,
}

async fn run_voice(args: VoiceArgs) -> Result<(), String> {
    let tokens = load_tokens(&args.tokens, args.peers)?;
    let talkers = args.talkers.min(args.peers);
    let counters = Arc::new(VoiceCounters {
        latencies: Mutex::new(SampleBuf::new(200_000)),
        jitters_us: Mutex::new(SampleBuf::new(100_000)),
        ..VoiceCounters::default()
    });
    let stop = CancellationToken::new();
    let mut handles = Vec::with_capacity(args.peers);
    for (ix, entry) in tokens.into_iter().enumerate() {
        let url = args.url.clone();
        let counters = counters.clone();
        let stop = stop.clone();
        let is_talker = ix < talkers;
        let opus_bytes = args.opus_bytes;
        let stagger = Duration::from_millis(args.join_stagger_ms * ix as u64);
        handles.push(tokio::spawn(async move {
            tokio::time::sleep(stagger).await;
            Box::pin(voice_peer_task(
                ix,
                url,
                entry.token,
                is_talker,
                opus_bytes,
                counters,
                stop,
            ))
            .await;
        }));
    }

    // Wait up to 20s for ICE to connect on all peers.
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if counters.ice_connected.load(Ordering::Relaxed) as usize >= args.peers {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let connected = counters.ice_connected.load(Ordering::Relaxed);
    eprintln!(
        "[voice] {connected}/{} ICE connected (talkers={talkers}); warming up {}s...",
        args.peers, args.warmup_secs
    );

    tokio::time::sleep(Duration::from_secs(args.warmup_secs)).await;
    let cpu_start = sample_proc_cpu();
    counters.recording.store(true, Ordering::SeqCst);
    let measure_start = Instant::now();
    tokio::time::sleep(Duration::from_secs(args.duration_secs)).await;
    counters.recording.store(false, Ordering::SeqCst);
    let measured_secs = measure_start.elapsed().as_secs_f64();
    let cpu_end = sample_proc_cpu();

    stop.cancel();
    for h in handles {
        let _ = h.await;
    }

    let sent = counters.packets_sent.load(Ordering::Relaxed);
    let received = counters.packets_received.load(Ordering::Relaxed);
    let expected = sent.saturating_mul(connected.saturating_sub(1));
    let loss_pct = if expected > 0 {
        (1.0 - (received as f64 / expected as f64).min(1.0)) * 100.0
    } else {
        0.0
    };
    let latency = summarize_us(std::mem::take(
        &mut counters.latencies.lock().unwrap().samples,
    ));
    let jitter = summarize_us(std::mem::take(
        &mut counters.jitters_us.lock().unwrap().samples,
    ));
    let rx_mbps =
        (counters.bytes_received.load(Ordering::Relaxed) as f64 * 8.0) / (measured_secs * 1e6);

    let report = json!({
        "mode": "voice",
        "peers_requested": args.peers,
        "peers_connected": connected,
        "talkers": talkers,
        "opus_bytes": args.opus_bytes,
        "measured_secs": measured_secs,
        "packets_sent": sent,
        "packets_unsent": counters.packets_unsent.load(Ordering::Relaxed),
        "packets_received": received,
        "packets_expected": expected,
        "packet_loss_pct": loss_pct,
        "rx_mbps_total": rx_mbps,
        "audio_latency": latency,
        "interarrival_jitter": jitter,
        "join_errors": counters.join_errors.load(Ordering::Relaxed),
        "voice_ended": counters.voice_ended.load(Ordering::Relaxed),
        "loadgen_cpu_cores": proc_cpu_cores_used(cpu_start, cpu_end),
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    eprintln!(
        "[voice] connected={connected}/{} rx={received}/{expected} loss={loss_pct:.2}% p50={:.2}ms p99={:.2}ms jitter_p95={:.2}ms",
        args.peers, latency.p50_ms, latency.p99_ms, jitter.p95_ms
    );
    Ok(())
}

async fn voice_peer_task(
    ix: usize,
    url: String,
    token: String,
    is_talker: bool,
    opus_bytes: usize,
    counters: Arc<VoiceCounters>,
    stop: CancellationToken,
) {
    let http = reqwest::Client::new();
    let base = normalize_base_url(&url);
    let (mut stream, me, conn_id, hb_ms) = match open_sse(&http, &base, &token).await {
        Ok(v) => v,
        Err(e) => {
            if counters.join_errors.fetch_add(1, Ordering::Relaxed) < 5 {
                eprintln!("[voice] peer {ix} connect failed: {e}");
            }
            return;
        }
    };
    let join_url = format!("{base}{}", gen_paths::join_voice(&conn_id));
    let answer_url = format!("{base}{}", gen_paths::send_voice_answer(&conn_id));
    let leave_url = format!("{base}{}", gen_paths::leave_voice(&conn_id));
    let hb_url = format!("{base}{}", gen_paths::connection_heartbeat(&conn_id));
    let join = GenVoiceFlags {
        muted: !is_talker,
        deafened: false,
    };
    match http
        .post(&join_url)
        .bearer_auth(&token)
        .json(&join)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {}
        _ => {
            counters.join_errors.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }

    let mut transport: Option<PeerTransport> = None;
    let mut recv_buf = vec![0u8; RECV_BUFFER];
    let mut audio_tick = tokio::time::interval(Duration::from_millis(20));
    audio_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut hb_tick = tokio::time::interval(Duration::from_millis(u64::from(hb_ms.max(100))));
    hb_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut seq = 0u64;
    let mut rtp_ts = 0u64;
    let mut local_lat = Vec::with_capacity(4096);
    let mut local_jit = Vec::with_capacity(2048);
    // RFC 3550 smoothed inter-arrival jitter per inbound mid.
    let mut transit_state: HashMap<Mid, (i64, f64)> = HashMap::new();

    loop {
        let next_timeout = if let Some(tr) = transport.as_mut() {
            match drain_voice_rtc(
                tr,
                &counters,
                &mut local_lat,
                &mut local_jit,
                &mut transit_state,
            )
            .await
            {
                Ok(t) => Some(t),
                Err(_) => break,
            }
        } else {
            None
        };

        if let (Some(t), Some(tr)) = (next_timeout, transport.as_mut())
            && t <= Instant::now()
        {
            if tr.rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                break;
            }
            continue;
        }

        let sleep_fut = async {
            match next_timeout {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        let udp_fut = async {
            match transport.as_ref() {
                Some(tr) => tr.socket.recv_from(&mut recv_buf).await,
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            _ = sleep_fut => {
                if let Some(tr) = transport.as_mut()
                    && tr.rtc.handle_input(Input::Timeout(Instant::now())).is_err()
                {
                    break;
                }
            }
            pkt = udp_fut => {
                if let (Ok((n, from)), Some(tr)) = (pkt, transport.as_mut())
                    && let Ok(rec) = Receive::new(Protocol::Udp, from, tr.local, &recv_buf[..n])
                {
                    let _ = tr.rtc.handle_input(Input::Receive(Instant::now(), rec));
                }
            }
            _ = audio_tick.tick(), if is_talker => {
                if let Some(tr) = transport.as_mut()
                    && tr.connected
                    && let Some(mid) = tr.voice_uplink
                    && let Some(pt) = tr.resolve_pt(mid, Codec::Opus)
                {
                    seq += 1;
                    let rec = counters.recording.load(Ordering::Relaxed);
                    let payload = if rec {
                        build_opus_payload(opus_bytes, now_us(), seq)
                    } else {
                        vec![0xfc; opus_bytes.max(16)]
                    };
                    let time = MediaTime::new(rtp_ts, Frequency::FORTY_EIGHT_KHZ);
                    rtp_ts = rtp_ts.wrapping_add(960);
                    if let Some(writer) = tr.rtc.writer(mid) {
                        let writer = writer.audio_level(-20, true);
                        match writer.write(pt, Instant::now(), time, payload) {
                            Ok(()) => {
                                if rec {
                                    counters.packets_sent.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Err(_) => {
                                if rec {
                                    counters.packets_unsent.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                }
            }
            _ = hb_tick.tick() => {
                let _ = http.post(&hb_url).bearer_auth(&token).send().await;
            }
            ev = stream.next_event() => match ev {
                Some(Ok(SseEvent::RtcOffer(offer))) => {
                    if transport.is_none() {
                        match PeerTransport::open(&offer.sdp, None) {
                            Ok(tr) => transport = Some(tr),
                            Err(e) => {
                                eprintln!("[voice] peer {ix} open transport: {e}");
                                counters.join_errors.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    if let Some(tr) = transport.as_mut() {
                        let tracks: Vec<RtcTrack> = offer
                            .tracks
                            .iter()
                            .filter_map(|t| {
                                let purpose = match t.purpose {
                                    lobby_protocol::generated::TrackPurpose::VoiceAudio => TrackPurpose::VoiceAudio,
                                    lobby_protocol::generated::TrackPurpose::ScreenVideo => TrackPurpose::ScreenVideo,
                                    lobby_protocol::generated::TrackPurpose::WatchVideo => TrackPurpose::WatchVideo,
                                    lobby_protocol::generated::TrackPurpose::ScreenAudio => TrackPurpose::ScreenAudio,
                                    lobby_protocol::generated::TrackPurpose::WatchAudio => TrackPurpose::WatchAudio,
                                    lobby_protocol::generated::TrackPurpose::Unknown => return None,
                                };
                                Some(RtcTrack {
                                    mid: t.mid.as_str().to_owned(),
                                    user_id: t.user_id.clone(),
                                    purpose,
                                })
                            })
                            .collect();
                        match tr.accept_offer(&me, &offer.sdp, &tracks) {
                            Ok(answer) => {
                                let body = GenRtcAnswer {
                                    rev: offer.rev,
                                    sdp: answer,
                                    voice_session_id: offer.voice_session_id,
                                };
                                match http.post(&answer_url).bearer_auth(&token).json(&body).send().await {
                                    Ok(r) if r.status().is_success() => {}
                                    _ => break,
                                }
                            }
                            Err(e) => {
                                eprintln!("[voice] peer {ix} accept offer: {e}");
                                counters.join_errors.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                }
                Some(Ok(SseEvent::VoiceEnded(_))) => {
                    counters.voice_ended.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                Some(Ok(SseEvent::Closed(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            }
        }
    }

    let _ = http.delete(&leave_url).bearer_auth(&token).send().await;
    if !local_lat.is_empty() {
        counters.latencies.lock().unwrap().merge(local_lat);
    }
    if !local_jit.is_empty() {
        counters.jitters_us.lock().unwrap().merge(local_jit);
    }
}

async fn drain_voice_rtc(
    tr: &mut PeerTransport,
    counters: &VoiceCounters,
    local_lat: &mut Vec<u64>,
    local_jit: &mut Vec<u64>,
    transit_state: &mut HashMap<Mid, (i64, f64)>,
) -> Result<Instant, ()> {
    loop {
        match tr.rtc.poll_output().map_err(|_| ())? {
            Output::Timeout(t) => return Ok(t),
            Output::Transmit(tx) => {
                let _ = tr.socket.send_to(&tx.contents, tx.destination).await;
            }
            Output::Event(ev) => match ev {
                Event::IceConnectionStateChange(state) => {
                    let now_conn = matches!(
                        state,
                        IceConnectionState::Connected | IceConnectionState::Completed
                    );
                    if now_conn && !tr.connected {
                        tr.connected = true;
                        counters.ice_connected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Event::MediaData(data) => {
                    if counters.recording.load(Ordering::Relaxed)
                        && let Some((sent_us, _)) = decode_stamp(&data.data)
                    {
                        let recv_us = now_us();
                        let lat = recv_us.saturating_sub(sent_us);
                        counters.packets_received.fetch_add(1, Ordering::Relaxed);
                        counters
                            .bytes_received
                            .fetch_add(data.data.len() as u64, Ordering::Relaxed);
                        if local_lat.len() < 4096 {
                            local_lat.push(lat);
                        }
                        let transit = recv_us as i64 - sent_us as i64;
                        let entry = transit_state.entry(data.mid).or_insert((transit, 0.0));
                        let d = (transit - entry.0).unsigned_abs() as f64;
                        entry.0 = transit;
                        entry.1 += (d - entry.1) / 16.0;
                        if local_jit.len() < 2048 {
                            local_jit.push(entry.1.round() as u64);
                        }
                    }
                }
                _ => {}
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Screen Share + Watch SFU benchmark
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ShareCounters {
    ice_connected: AtomicU64,
    join_errors: AtomicU64,
    watch_dropped: AtomicU64,
    watch_dropped_warmup: AtomicU64,
    frames_sent: AtomicU64,
    frames_unsent: AtomicU64,
    bytes_sent: AtomicU64,
    keyframes_sent: AtomicU64,
    frames_received: AtomicU64,
    keyframes_received: AtomicU64,
    bytes_received: AtomicU64,
    discontinuities: AtomicU64,
    recording: AtomicBool,
    latencies: Mutex<SampleBuf>,
}

#[derive(Clone)]
enum ShareRole {
    Sharer {
        fps: u32,
        bitrate_kbps: u32,
        keyframe_secs: u64,
        ready_tx: mpsc::UnboundedSender<UserId>,
    },
    Watcher {
        target: UserId,
    },
}

async fn run_share(args: ShareArgs) -> Result<(), String> {
    let total_peers = args.sharers + args.watchers;
    let tokens = load_tokens(&args.tokens, total_peers)?;
    let counters = Arc::new(ShareCounters {
        latencies: Mutex::new(SampleBuf::new(200_000)),
        ..ShareCounters::default()
    });
    let stop = CancellationToken::new();
    let (sharer_tx, mut sharer_rx) = mpsc::unbounded_channel::<UserId>();

    let mut handles = Vec::with_capacity(total_peers);
    // Start sharers first so their UserIds are known and streams are live when watchers subscribe.
    for (ix, entry) in tokens[..args.sharers].iter().cloned().enumerate() {
        let url = args.url.clone();
        let counters = counters.clone();
        let stop = stop.clone();
        let role = ShareRole::Sharer {
            fps: args.fps.max(1),
            bitrate_kbps: args.bitrate_kbps.max(200),
            keyframe_secs: args.keyframe_secs.max(1),
            ready_tx: sharer_tx.clone(),
        };
        let stagger = Duration::from_millis(args.join_stagger_ms * ix as u64);
        handles.push(tokio::spawn(async move {
            tokio::time::sleep(stagger).await;
            Box::pin(share_peer_task(ix, url, entry.token, role, counters, stop)).await;
        }));
    }

    let mut sharer_ids = Vec::with_capacity(args.sharers);
    let sharer_deadline = Instant::now() + Duration::from_secs(20);
    while sharer_ids.len() < args.sharers && Instant::now() < sharer_deadline {
        let remain = sharer_deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remain, sharer_rx.recv()).await {
            Ok(Some(uid)) => sharer_ids.push(uid),
            _ => break,
        }
    }
    if sharer_ids.is_empty() {
        stop.cancel();
        return Err("no sharers became ready".into());
    }

    // Give sharers a moment to send their initial keyframe so the server marks shares Streaming.
    tokio::time::sleep(Duration::from_millis(500)).await;

    for (w_ix, entry) in tokens[args.sharers..].iter().cloned().enumerate() {
        let ix = args.sharers + w_ix;
        let target = sharer_ids[w_ix % sharer_ids.len()].clone();
        let url = args.url.clone();
        let counters = counters.clone();
        let stop = stop.clone();
        let stagger = Duration::from_millis(args.join_stagger_ms * w_ix as u64);
        handles.push(tokio::spawn(async move {
            tokio::time::sleep(stagger).await;
            Box::pin(share_peer_task(
                ix,
                url,
                entry.token,
                ShareRole::Watcher { target },
                counters,
                stop,
            ))
            .await;
        }));
    }

    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        if counters.ice_connected.load(Ordering::Relaxed) as usize >= total_peers {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let connected = counters.ice_connected.load(Ordering::Relaxed);
    eprintln!(
        "[share] {connected}/{total_peers} ICE connected (sharers={}, watchers={}); warming up {}s...",
        sharer_ids.len(),
        args.watchers,
        args.warmup_secs
    );

    tokio::time::sleep(Duration::from_secs(args.warmup_secs)).await;
    let cpu_start = sample_proc_cpu();
    counters.recording.store(true, Ordering::SeqCst);
    let measure_start = Instant::now();
    tokio::time::sleep(Duration::from_secs(args.duration_secs)).await;
    counters.recording.store(false, Ordering::SeqCst);
    let measured_secs = measure_start.elapsed().as_secs_f64();
    let cpu_end = sample_proc_cpu();

    stop.cancel();
    for h in handles {
        let _ = h.await;
    }

    let frames_sent = counters.frames_sent.load(Ordering::Relaxed);
    let frames_rx = counters.frames_received.load(Ordering::Relaxed);
    let tx_mbps =
        (counters.bytes_sent.load(Ordering::Relaxed) as f64 * 8.0) / (measured_secs * 1e6);
    let rx_mbps =
        (counters.bytes_received.load(Ordering::Relaxed) as f64 * 8.0) / (measured_secs * 1e6);
    let avg_watcher_fps = if args.watchers > 0 {
        (frames_rx as f64 / args.watchers as f64) / measured_secs.max(0.001)
    } else {
        0.0
    };
    let expected_rx = if !sharer_ids.is_empty() {
        (frames_sent as f64 / sharer_ids.len() as f64) * args.watchers as f64
    } else {
        0.0
    };
    let frame_delivery_ratio = if expected_rx > 0.0 {
        frames_rx as f64 / expected_rx
    } else {
        0.0
    };
    let latency = summarize_us(std::mem::take(
        &mut counters.latencies.lock().unwrap().samples,
    ));

    let report = json!({
        "mode": "share",
        "sharers": sharer_ids.len(),
        "watchers": args.watchers,
        "peers_connected": connected,
        "fps_target": args.fps,
        "bitrate_kbps_target": args.bitrate_kbps,
        "measured_secs": measured_secs,
        "frames_sent": frames_sent,
        "frames_unsent": counters.frames_unsent.load(Ordering::Relaxed),
        "keyframes_sent": counters.keyframes_sent.load(Ordering::Relaxed),
        "tx_mbps_total": tx_mbps,
        "frames_received": frames_rx,
        "keyframes_received": counters.keyframes_received.load(Ordering::Relaxed),
        "rx_mbps_total": rx_mbps,
        "avg_watcher_fps": avg_watcher_fps,
        "frame_delivery_ratio": frame_delivery_ratio,
        "discontinuities": counters.discontinuities.load(Ordering::Relaxed),
        "watch_dropped": counters.watch_dropped.load(Ordering::Relaxed),
        "watch_dropped_warmup": counters.watch_dropped_warmup.load(Ordering::Relaxed),
        "frame_latency": latency,
        "join_errors": counters.join_errors.load(Ordering::Relaxed),
        "loadgen_cpu_cores": proc_cpu_cores_used(cpu_start, cpu_end),
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    eprintln!(
        "[share] tx={tx_mbps:.1}Mbps rx={rx_mbps:.1}Mbps avg_fps={avg_watcher_fps:.1}/{} delivery={:.1}% gaps={} dropped={} p50={:.1}ms p99={:.1}ms",
        args.fps,
        frame_delivery_ratio * 100.0,
        counters.discontinuities.load(Ordering::Relaxed),
        counters.watch_dropped.load(Ordering::Relaxed),
        latency.p50_ms,
        latency.p99_ms,
    );
    Ok(())
}

async fn share_peer_task(
    ix: usize,
    url: String,
    token: String,
    role: ShareRole,
    counters: Arc<ShareCounters>,
    stop: CancellationToken,
) {
    let http = reqwest::Client::new();
    let base = normalize_base_url(&url);
    let (mut stream, me, conn_id, hb_ms) = match open_sse(&http, &base, &token).await {
        Ok(v) => v,
        Err(e) => {
            if counters.join_errors.fetch_add(1, Ordering::Relaxed) < 5 {
                eprintln!("[share] peer {ix} connect failed: {e}");
            }
            return;
        }
    };
    let join_url = format!("{base}{}", gen_paths::join_voice(&conn_id));
    let answer_url = format!("{base}{}", gen_paths::send_voice_answer(&conn_id));
    let leave_url = format!("{base}{}", gen_paths::leave_voice(&conn_id));
    let share_url = format!("{base}{}", gen_paths::start_screen_share(&conn_id));
    let watch_url = format!("{base}{}", gen_paths::watch_screen_share(&conn_id));
    let hb_url = format!("{base}{}", gen_paths::connection_heartbeat(&conn_id));
    let join = GenVoiceFlags {
        muted: true,
        deafened: false,
    };
    match http
        .post(&join_url)
        .bearer_auth(&token)
        .json(&join)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {}
        _ => {
            counters.join_errors.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }

    let (is_sharer, fps, bitrate_kbps, keyframe_every_frames) = match &role {
        ShareRole::Sharer {
            fps,
            bitrate_kbps,
            keyframe_secs,
            ..
        } => (
            true,
            *fps,
            *bitrate_kbps,
            (*fps as u64 * *keyframe_secs).max(1),
        ),
        ShareRole::Watcher { .. } => (false, 60, 0, 120),
    };
    let frame_bytes = if is_sharer {
        ((u64::from(bitrate_kbps) * 1000) / (8 * u64::from(fps.max(1)))) as usize
    } else {
        0
    };
    let keyframe_bytes = (frame_bytes * 2).min(240_000);
    let rtp_step = 90_000u64 / u64::from(fps.max(1));

    let mut transport: Option<PeerTransport> = None;
    let mut recv_buf = vec![0u8; RECV_BUFFER];
    let mut frame_tick =
        tokio::time::interval(Duration::from_micros(1_000_000 / u64::from(fps.max(1))));
    frame_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut hb_tick = tokio::time::interval(Duration::from_millis(u64::from(hb_ms.max(100))));
    hb_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut action_sent = false;
    let mut voice_active = false;
    let mut announced_streaming = false;
    let mut keyframe_requested = true;
    let mut seq = 0u64;
    let mut rtp_ts = 0u64;
    let mut local_lat = Vec::with_capacity(4096);
    let share_bps = is_sharer.then_some(bitrate_kbps * 1000);

    loop {
        let next_timeout = if let Some(tr) = transport.as_mut() {
            match drain_share_rtc(tr, &counters, &mut local_lat, &mut keyframe_requested).await {
                Ok(t) => Some(t),
                Err(_) => break,
            }
        } else {
            None
        };

        // Wait until the server confirms Voice is Active (`!joining`) before starting/watching.
        if !action_sent && voice_active {
            action_sent = true;
            match &role {
                ShareRole::Sharer { bitrate_kbps, .. } => {
                    let quality = if *bitrate_kbps >= 15_000 {
                        Quality::UpTo2160
                    } else if *bitrate_kbps >= 10_000 {
                        Quality::UpTo1440
                    } else {
                        Quality::UpTo1080
                    };
                    let start = GenShareStart {
                        audio: false,
                        quality,
                    };
                    match http
                        .post(&share_url)
                        .bearer_auth(&token)
                        .json(&start)
                        .send()
                        .await
                    {
                        Ok(r) if r.status().is_success() => {}
                        _ => break,
                    }
                }
                ShareRole::Watcher { target } => {
                    let watch = GenShareWatch {
                        sharer_id: target.clone(),
                    };
                    match http
                        .put(&watch_url)
                        .bearer_auth(&token)
                        .json(&watch)
                        .send()
                        .await
                    {
                        Ok(r) if r.status().is_success() => {}
                        _ => break,
                    }
                }
            }
        }

        if let (Some(t), Some(tr)) = (next_timeout, transport.as_mut())
            && t <= Instant::now()
        {
            if tr.rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                break;
            }
            continue;
        }

        let sleep_fut = async {
            match next_timeout {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        let udp_fut = async {
            match transport.as_ref() {
                Some(tr) => tr.socket.recv_from(&mut recv_buf).await,
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            _ = sleep_fut => {
                if let Some(tr) = transport.as_mut()
                    && tr.rtc.handle_input(Input::Timeout(Instant::now())).is_err()
                {
                    break;
                }
            }
            pkt = udp_fut => {
                if let (Ok((n, from)), Some(tr)) = (pkt, transport.as_mut())
                    && let Ok(rec) = Receive::new(Protocol::Udp, from, tr.local, &recv_buf[..n])
                {
                    let _ = tr.rtc.handle_input(Input::Receive(Instant::now(), rec));
                }
            }
            _ = frame_tick.tick(), if is_sharer => {
                if let Some(tr) = transport.as_mut()
                    && tr.connected
                    && let Some(mid) = tr.share_uplink
                    && let Some(pt) = tr.resolve_pt(mid, Codec::H264)
                {
                    let is_key = keyframe_requested || seq.is_multiple_of(keyframe_every_frames);
                    keyframe_requested = false;
                    seq += 1;
                    let size = if is_key { keyframe_bytes } else { frame_bytes };
                    let data = build_h264_frame(size, is_key, now_us(), seq);
                    let len = data.len() as u64;
                    let time = MediaTime::new(rtp_ts, Frequency::NINETY_KHZ);
                    rtp_ts = rtp_ts.wrapping_add(rtp_step);
                    let rec = counters.recording.load(Ordering::Relaxed);
                    if let Some(writer) = tr.rtc.writer(mid) {
                        match writer.write(pt, Instant::now(), time, data) {
                            Ok(()) => {
                                if rec {
                                    counters.frames_sent.fetch_add(1, Ordering::Relaxed);
                                    counters.bytes_sent.fetch_add(len, Ordering::Relaxed);
                                    if is_key {
                                        counters.keyframes_sent.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                            Err(_) => {
                                if rec {
                                    counters.frames_unsent.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                }
            }
            _ = hb_tick.tick() => {
                let _ = http.post(&hb_url).bearer_auth(&token).send().await;
            }
            ev = stream.next_event() => match ev {
                Some(Ok(SseEvent::RtcOffer(offer))) => {
                    if transport.is_none() {
                        match PeerTransport::open(&offer.sdp, share_bps) {
                            Ok(tr) => transport = Some(tr),
                            Err(e) => {
                                eprintln!("[share] peer {ix} open transport: {e}");
                                counters.join_errors.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    if let Some(tr) = transport.as_mut() {
                        let prev_share = tr.share_uplink;
                        let tracks: Vec<RtcTrack> = offer
                            .tracks
                            .iter()
                            .filter_map(|t| {
                                let purpose = match t.purpose {
                                    lobby_protocol::generated::TrackPurpose::VoiceAudio => TrackPurpose::VoiceAudio,
                                    lobby_protocol::generated::TrackPurpose::ScreenVideo => TrackPurpose::ScreenVideo,
                                    lobby_protocol::generated::TrackPurpose::WatchVideo => TrackPurpose::WatchVideo,
                                    lobby_protocol::generated::TrackPurpose::ScreenAudio => TrackPurpose::ScreenAudio,
                                    lobby_protocol::generated::TrackPurpose::WatchAudio => TrackPurpose::WatchAudio,
                                    lobby_protocol::generated::TrackPurpose::Unknown => return None,
                                };
                                Some(RtcTrack {
                                    mid: t.mid.as_str().to_owned(),
                                    user_id: t.user_id.clone(),
                                    purpose,
                                })
                            })
                            .collect();
                        match tr.accept_offer(&me, &offer.sdp, &tracks) {
                            Ok(answer) => {
                                if tr.share_uplink.is_some() && tr.share_uplink != prev_share {
                                    keyframe_requested = true;
                                }
                                let body = GenRtcAnswer {
                                    rev: offer.rev,
                                    sdp: answer,
                                    voice_session_id: offer.voice_session_id,
                                };
                                match http.post(&answer_url).bearer_auth(&token).json(&body).send().await {
                                    Ok(r) if r.status().is_success() => {}
                                    _ => break,
                                }
                            }
                            Err(e) => {
                                eprintln!("[share] peer {ix} accept offer: {e}");
                                counters.join_errors.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                }
                Some(Ok(SseEvent::MemberUpsert(u))) if u.member.id == me => {
                    if let Some(v) = u.member.voice {
                        if !v.joining {
                            voice_active = true;
                        }
                        if !announced_streaming
                            && v.screen_share.is_some()
                            && let ShareRole::Sharer { ready_tx, .. } = &role
                        {
                            announced_streaming = true;
                            let _ = ready_tx.send(me.clone());
                        }
                    }
                }
                Some(Ok(SseEvent::WatchDropped(_))) => {
                    if counters.recording.load(Ordering::Relaxed) {
                        counters.watch_dropped.fetch_add(1, Ordering::Relaxed);
                    } else {
                        counters.watch_dropped_warmup.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Some(Ok(SseEvent::VoiceEnded(_)))
                | Some(Ok(SseEvent::Closed(_)))
                | Some(Err(_))
                | None => break,
                Some(Ok(_)) => {}
            }
        }
    }

    let _ = http.delete(&leave_url).bearer_auth(&token).send().await;
    if !local_lat.is_empty() {
        counters.latencies.lock().unwrap().merge(local_lat);
    }
}

async fn drain_share_rtc(
    tr: &mut PeerTransport,
    counters: &ShareCounters,
    local_lat: &mut Vec<u64>,
    keyframe_requested: &mut bool,
) -> Result<Instant, ()> {
    loop {
        match tr.rtc.poll_output().map_err(|_| ())? {
            Output::Timeout(t) => return Ok(t),
            Output::Transmit(tx) => {
                let _ = tr.socket.send_to(&tx.contents, tx.destination).await;
            }
            Output::Event(ev) => match ev {
                Event::IceConnectionStateChange(state) => {
                    let now_conn = matches!(
                        state,
                        IceConnectionState::Connected | IceConnectionState::Completed
                    );
                    if now_conn && !tr.connected {
                        tr.connected = true;
                        counters.ice_connected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Event::KeyframeRequest(_) => {
                    *keyframe_requested = true;
                }
                Event::MediaData(data) if counters.recording.load(Ordering::Relaxed) => {
                    counters.frames_received.fetch_add(1, Ordering::Relaxed);
                    counters
                        .bytes_received
                        .fetch_add(data.data.len() as u64, Ordering::Relaxed);
                    if data.is_keyframe() {
                        counters.keyframes_received.fetch_add(1, Ordering::Relaxed);
                    }
                    if !data.contiguous && !data.is_keyframe() {
                        counters.discontinuities.fetch_add(1, Ordering::Relaxed);
                    }
                    if let Some((sent_us, _)) = decode_stamp(&data.data) {
                        let lat = now_us().saturating_sub(sent_us);
                        if local_lat.len() < 4096 {
                            local_lat.push(lat);
                        }
                    }
                }
                _ => {}
            },
        }
    }
}

#[tokio::main]
async fn main() {
    let cmd = match parse_args() {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    let _ = rustls_graviola::default_provider().install_default();
    let _ = epoch();
    let res = match cmd {
        Command::Chat(a) => run_chat(a).await,
        Command::Voice(a) => run_voice(a).await,
        Command::Share(a) => run_share(a).await,
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
