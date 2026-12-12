//! Opt-in frame-pacing probe enabled by `LOBBY_FRAME_LOG=<path>`.
//!
//! When unset, nothing is attached and normal runs pay zero cost. When set, hooks
//! `window.on_next_frame` to record inter-frame intervals in memory and flush compact JSONL
//! summaries periodically and on quit.

use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{AnyWindowHandle, App, Window};
use serde::Serialize;
use tracing::{info, warn};

/// 60 fps frame budget: intervals longer than this count as slow/dropped frames.
pub const SLOW_FRAME_THRESHOLD: Duration = Duration::from_micros(16_700);
/// How often buffered frame samples flush to the JSONL log while running.
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
/// Hard cap on per-window stored samples so high-refresh displays keep memory bounded.
const MAX_BUFFERED_SAMPLES: usize = 4096;

/// One compact JSONL record describing frame pacing over a flush window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameSummary {
    pub ts_ms: i64,
    pub window_ms: u64,
    pub frames: u64,
    pub fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub dropped: u64,
    pub reason: &'static str,
}

/// Pure in-memory frame interval accumulator and percentile calculator.
pub struct FrameStats {
    intervals_us: Vec<u64>,
    dropped: u64,
    total_frames: u64,
    last_frame: Option<Instant>,
    window_start: Instant,
}

impl FrameStats {
    pub fn new(now: Instant) -> Self {
        Self {
            intervals_us: Vec::with_capacity(256),
            dropped: 0,
            total_frames: 0,
            last_frame: None,
            window_start: now,
        }
    }

    /// Records the arrival of a frame at `now`. The first call anchors the clock; each subsequent
    /// call records the elapsed interval since the previous frame.
    pub fn record_frame(&mut self, now: Instant) {
        if let Some(prev) = self.last_frame {
            self.record_interval(now.saturating_duration_since(prev));
        }
        self.last_frame = Some(now);
    }

    /// Records one measured inter-frame interval directly.
    pub fn record_interval(&mut self, dt: Duration) {
        let us = dt.as_micros().min(u64::MAX as u128) as u64;
        if self.intervals_us.len() < MAX_BUFFERED_SAMPLES {
            self.intervals_us.push(us);
        }
        self.total_frames += 1;
        if dt > SLOW_FRAME_THRESHOLD {
            self.dropped += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.total_frames == 0
    }

    pub fn is_full(&self) -> bool {
        self.intervals_us.len() >= MAX_BUFFERED_SAMPLES
    }

    pub fn window_elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.window_start)
    }

    /// Computes summary statistics for the frames recorded since the last flush, resetting the
    /// accumulator for the next window. Returns `None` when no intervals were recorded.
    pub fn take_summary(
        &mut self,
        now: Instant,
        ts_ms: i64,
        reason: &'static str,
    ) -> Option<FrameSummary> {
        let window_ms = self.window_elapsed(now).as_millis().min(u64::MAX as u128) as u64;
        self.window_start = now;
        if self.total_frames == 0 {
            return None;
        }
        self.intervals_us.sort_unstable();
        let p50_ms = us_to_ms(percentile_u64(&self.intervals_us, 50.0));
        let p95_ms = us_to_ms(percentile_u64(&self.intervals_us, 95.0));
        let p99_ms = us_to_ms(percentile_u64(&self.intervals_us, 99.0));
        let max_ms = us_to_ms(*self.intervals_us.last().unwrap_or(&0));
        let frames = self.total_frames;
        let dropped = self.dropped;
        let fps = if window_ms > 0 {
            round2(frames as f64 / (window_ms as f64 / 1000.0))
        } else {
            0.0
        };
        self.intervals_us.clear();
        self.total_frames = 0;
        self.dropped = 0;
        Some(FrameSummary {
            ts_ms,
            window_ms,
            frames,
            fps,
            p50_ms,
            p95_ms,
            p99_ms,
            max_ms,
            dropped,
            reason,
        })
    }
}

/// Nearest-rank percentile on a non-empty sorted slice.
fn percentile_u64(sorted: &[u64], pct: f64) -> u64 {
    debug_assert!(!sorted.is_empty());
    let rank = ((pct / 100.0) * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

fn us_to_ms(us: u64) -> f64 {
    round2(us as f64 / 1000.0)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn write_jsonl_line(writer: &mut impl io::Write, summary: &FrameSummary) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, summary)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    writer.write_all(b"\n")?;
    writer.flush()
}

struct ProbeSink {
    path: PathBuf,
    writer: BufWriter<File>,
    stats: FrameStats,
    stopped: bool,
}

impl ProbeSink {
    fn open(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self {
            path: path.to_owned(),
            writer: BufWriter::new(file),
            stats: FrameStats::new(Instant::now()),
            stopped: false,
        })
    }

    fn on_frame(&mut self, now: Instant) {
        if self.stopped {
            return;
        }
        self.stats.record_frame(now);
        if self.stats.window_elapsed(now) >= FLUSH_INTERVAL || self.stats.is_full() {
            self.flush(now, "interval");
        }
    }

    fn finish(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.flush(Instant::now(), "quit");
    }

    fn flush(&mut self, now: Instant, reason: &'static str) {
        let ts_ms = chrono::Utc::now().timestamp_millis();
        let Some(summary) = self.stats.take_summary(now, ts_ms, reason) else {
            return;
        };
        if let Err(e) = write_jsonl_line(&mut self.writer, &summary) {
            warn!(path = %self.path.display(), error = %e, "cannot write LOBBY_FRAME_LOG");
        }
    }
}

/// Attaches the opt-in frame-timing probe to a GPUI window.
pub struct FrameProbe;

impl FrameProbe {
    /// Attaches the probe to `window` when `path` is `Some`, registering both the per-frame hook
    /// and a quit flush. Does nothing when `None`.
    pub fn attach(path: Option<&Path>, window: AnyWindowHandle, cx: &mut App) {
        let Some(path) = path else { return };
        let sink = match ProbeSink::open(path) {
            Ok(sink) => Rc::new(RefCell::new(sink)),
            Err(e) => {
                warn!(path = %path.display(), error = %e, "cannot open LOBBY_FRAME_LOG");
                return;
            }
        };
        info!(path = %path.display(), "LOBBY_FRAME_LOG enabled");

        let quit_sink = sink.clone();
        cx.on_app_quit(move |_| {
            quit_sink.borrow_mut().finish();
            async {}
        })
        .detach();

        let _ = window.update(cx, |_, window, _| {
            schedule_next_frame(sink, window);
        });
    }
}

fn schedule_next_frame(sink: Rc<RefCell<ProbeSink>>, window: &mut Window) {
    window.on_next_frame(move |window, _| {
        let keep_going = {
            let mut state = sink.borrow_mut();
            state.on_frame(Instant::now());
            !state.stopped
        };
        if keep_going {
            schedule_next_frame(sink, window);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_stats_yields_no_summary() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        assert!(stats.is_empty());
        assert_eq!(stats.take_summary(start, 1_000, "quit"), None);
    }

    #[test]
    fn percentiles_max_and_dropped_are_accurate() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        // 100 samples: 1.00 ms ..= 100.00 ms, fed in reverse order to verify sorting.
        for ms in (1u64..=100).rev() {
            stats.record_interval(Duration::from_millis(ms));
        }
        let end = start + Duration::from_secs(2);
        let summary = stats
            .take_summary(end, 1_700_000_000_000, "interval")
            .expect("summary present");

        assert_eq!(summary.ts_ms, 1_700_000_000_000);
        assert_eq!(summary.window_ms, 2000);
        assert_eq!(summary.frames, 100);
        assert_eq!(summary.fps, 50.0);
        assert_eq!(summary.p50_ms, 50.0);
        assert_eq!(summary.p95_ms, 95.0);
        assert_eq!(summary.p99_ms, 99.0);
        assert_eq!(summary.max_ms, 100.0);
        // Threshold is strictly > 16.7 ms: 17 ms ..= 100 ms -> 84 dropped frames.
        assert_eq!(summary.dropped, 84);
        assert_eq!(summary.reason, "interval");
        assert!(stats.is_empty(), "take_summary resets the window");
    }

    #[test]
    fn threshold_boundary_only_counts_strictly_over_16_7ms_as_dropped() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        stats.record_interval(Duration::from_micros(16_699));
        stats.record_interval(Duration::from_micros(16_700));
        stats.record_interval(Duration::from_micros(16_701));

        let summary = stats
            .take_summary(start + Duration::from_secs(1), 42, "quit")
            .unwrap();
        assert_eq!(summary.frames, 3);
        assert_eq!(summary.dropped, 1);
        assert_eq!(summary.p50_ms, 16.7);
        assert_eq!(summary.max_ms, 16.7);
    }

    #[test]
    fn record_frame_anchors_first_timestamp_and_measures_deltas() {
        let t0 = Instant::now();
        let mut stats = FrameStats::new(t0);
        stats.record_frame(t0);
        assert!(stats.is_empty(), "first frame only anchors the clock");
        stats.record_frame(t0 + Duration::from_millis(16));
        stats.record_frame(t0 + Duration::from_millis(32));
        stats.record_frame(t0 + Duration::from_millis(62));

        let summary = stats
            .take_summary(t0 + Duration::from_millis(62), 99, "interval")
            .unwrap();
        assert_eq!(summary.frames, 3);
        assert_eq!(summary.p50_ms, 16.0);
        assert_eq!(summary.max_ms, 30.0);
        assert_eq!(summary.dropped, 1);
    }

    #[test]
    fn single_sample_and_jsonl_round_trip() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        stats.record_interval(Duration::from_micros(8_330));
        let summary = stats
            .take_summary(start + Duration::from_millis(500), 1234, "quit")
            .unwrap();
        assert_eq!(summary.p50_ms, 8.33);
        assert_eq!(summary.p95_ms, 8.33);
        assert_eq!(summary.p99_ms, 8.33);
        assert_eq!(summary.max_ms, 8.33);
        assert_eq!(summary.dropped, 0);
        assert_eq!(summary.fps, 2.0);

        let mut buf = Vec::new();
        write_jsonl_line(&mut buf, &summary).unwrap();
        let line = String::from_utf8(buf).unwrap();
        assert!(line.ends_with('\n'));
        let parsed: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(parsed["frames"], 1);
        assert_eq!(parsed["p50_ms"], 8.33);
        assert_eq!(parsed["dropped"], 0);
        assert_eq!(parsed["reason"], "quit");
    }

    #[test]
    fn buffer_cap_bounds_memory_while_counting_all_frames() {
        let start = Instant::now();
        let mut stats = FrameStats::new(start);
        for _ in 0..(MAX_BUFFERED_SAMPLES + 50) {
            stats.record_interval(Duration::from_millis(20));
        }
        assert!(stats.is_full());
        let summary = stats
            .take_summary(start + Duration::from_secs(1), 0, "interval")
            .unwrap();
        assert_eq!(summary.frames, (MAX_BUFFERED_SAMPLES + 50) as u64);
        assert_eq!(summary.dropped, (MAX_BUFFERED_SAMPLES + 50) as u64);
        assert_eq!(summary.max_ms, 20.0);
    }
}
