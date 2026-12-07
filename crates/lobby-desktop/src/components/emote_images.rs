//! Decoded 7TV emote images as GPU `RenderImage`s (supporting multi-frame animated WebP/GIF):
//! one byte-budgeted LRU keyed by 7TV emote ID, shared across Lobbies on this device.
//!
//! All animated copies of an emote synchronize to one shared monotonic clock, and views displaying
//! animated emotes wake on a single coalesced timer set for the earliest next frame change (rather
//! than repainting on every monitor vsync), keeping even hundreds of on-screen emotes smooth.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, Context, Corners, Entity, EntityId, Global, Hsla, IntoElement, ObjectFit,
    ParentElement as _, RenderImage, SharedString, Styled as _, Task, Window, canvas, div,
};
use image::{Delay, Frame, RgbaImage};
use lobby_client::{
    DecodedEmote, EmoteCache, EmoteCacheError, Lru,
    message_text::{EmoteMap, EmoteSegment, split_emotes},
};
use lobby_protocol::SevenTvId;

use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui;

/// Decoded emote frames in GPU memory (animated emotes hold multiple frames).
const EMOTE_DECODED_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// Minimum coalesced wake-up interval (~60 FPS ceiling even if many emotes are offset in phase).
const MIN_TICK_MS: u64 = 16;
/// Max emotes expanded inside a single-line reply preview snippet.
const SNIPPET_EMOTES_MAX: usize = 16;
/// Height in design pixels of emotes rendered inside single-line reply previews.
pub const REPLY_EMOTE_HEIGHT: f32 = 16.;
const SNIPPET_PLACEHOLDER_RADIUS: f32 = ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.);

/// One decoded 7TV emote ready for GPU rendering, with precomputed cumulative frame timings so
/// synced frame lookup is O(log F) with zero allocations.
#[derive(Clone)]
pub struct EmoteTexture {
    pub image: Arc<RenderImage>,
    cumulative_ms: Arc<[u64]>,
    total_ms: u64,
}

impl EmoteTexture {
    /// Returns `(frame_index, ms_until_next_frame)` for `elapsed_ms` since the shared epoch.
    pub fn frame_at(&self, elapsed_ms: u64) -> (usize, u64) {
        let count = self.cumulative_ms.len();
        if count <= 1 || self.total_ms == 0 {
            return (0, 0);
        }
        let pos = elapsed_ms % self.total_ms;
        let idx = self
            .cumulative_ms
            .partition_point(|&end| end <= pos)
            .min(count - 1);
        let remaining = self.cumulative_ms[idx].saturating_sub(pos).max(1);
        (idx, remaining)
    }

    pub fn is_animated(&self) -> bool {
        self.cumulative_ms.len() > 1 && self.total_ms > 0
    }
}

#[derive(Clone)]
pub enum EmoteSlot {
    Loading,
    Ready(EmoteTexture),
    Failed,
}

/// Loads a 7TV emote's [`EmoteSlot`] from [`EmoteImages`].
pub type EmotePictureOf = Arc<dyn Fn(&SevenTvId, &mut App) -> EmoteSlot + Send + Sync>;

pub fn emote_pictures(images: Entity<EmoteImages>) -> EmotePictureOf {
    Arc::new(move |id, cx| {
        if let Some(slot) = images.read(cx).peek(id) {
            return slot;
        }
        images.update(cx, |m, cx| m.slot(id, cx))
    })
}

/// Computes display `(width, height)` in design pixels for an emote of intrinsic `width x height`
/// scaled to `target_h`, clamped to avoid extreme slivers or overly wide banners.
pub fn emote_box(width: u16, height: u16, target_h: f32) -> (f32, f32) {
    let w = f32::from(width.max(1));
    let h = f32::from(height.max(1));
    let scaled_w = (target_h * (w / h)).clamp(target_h * 0.5, target_h * 3.0);
    (scaled_w.round(), target_h)
}

/// One piece of a single-line reply preview snippet, pre-resolved against the Lobby's emotes so
/// feed animation ticks never re-parse reply text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnippetPart {
    Text(SharedString),
    Emote {
        id: SevenTvId,
        name: SharedString,
        width: u16,
        height: u16,
    },
}

/// Collapses newlines in `text` to spaces and resolves `:name:` tokens against `emotes`.
pub fn snippet_parts(text: &str, emotes: &EmoteMap) -> Vec<SnippetPart> {
    let single_line: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    split_emotes(&single_line, emotes, SNIPPET_EMOTES_MAX)
        .into_iter()
        .map(|seg| match seg {
            EmoteSegment::Text(s) => SnippetPart::Text(SharedString::from(s.to_owned())),
            EmoteSegment::Emote(e) => SnippetPart::Emote {
                id: e.id.clone(),
                name: SharedString::from(format!(":{}:", e.name)),
                width: e.width,
                height: e.height,
            },
        })
        .collect()
}

/// Renders a single-line preview snippet (reply quote or composer reply bar) with live synced
/// 7TV emotes, falling back to standard truncated text when the snippet contains no emotes.
pub fn render_emote_snippet(
    parts: &[SnippetPart],
    emotes: Option<&EmotePictureOf>,
    height: f32,
    text_color: Hsla,
    cx: &mut App,
) -> AnyElement {
    let has_emote = parts.iter().any(|p| matches!(p, SnippetPart::Emote { .. }));
    if !has_emote {
        let plain = match parts {
            [] => SharedString::default(),
            [SnippetPart::Text(s)] => s.clone(),
            many => {
                let mut combined = String::new();
                for part in many {
                    if let SnippetPart::Text(s) = part {
                        combined.push_str(s);
                    }
                }
                SharedString::from(combined)
            }
        };
        return div()
            .min_w_0()
            .flex_1()
            .text_xs()
            .text_color(text_color)
            .truncate()
            .child(plain)
            .into_any_element();
    }
    let placeholder = cx.theme().secondary.opacity(0.45);
    let mut row = div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_xs()
        .text_color(text_color);
    for part in parts {
        match part {
            SnippetPart::Text(s) => {
                row = row.child(div().whitespace_nowrap().child(s.clone()));
            }
            SnippetPart::Emote {
                id,
                name,
                width,
                height: ih,
            } => {
                let (w, h) = emote_box(*width, *ih, height);
                let cell = match emotes.map(|load| load(id, cx)) {
                    Some(EmoteSlot::Ready(texture)) => div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(u(w))
                        .h(u(h))
                        .mx(u(1.))
                        .child(synced_emote_img(texture)),
                    Some(EmoteSlot::Loading) => div()
                        .flex_shrink_0()
                        .w(u(w))
                        .h(u(h))
                        .mx(u(1.))
                        .rounded(u(SNIPPET_PLACEHOLDER_RADIUS))
                        .bg(placeholder),
                    Some(EmoteSlot::Failed) | None => div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(name.clone()),
                };
                row = row.child(cell);
            }
        }
    }
    row.into_any_element()
}

fn animation_epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn elapsed_ms() -> u64 {
    animation_epoch().elapsed().as_millis() as u64
}

struct TickEntry {
    due: Instant,
    _task: Task<()>,
}

/// Coalesces emote animation wake-ups to at most one timer per view, firing at the earliest
/// frame transition among all animated emotes painted in that view. Pauses while Lobby's main
/// window is inactive (only that window paints emotes), holding the frame from pause time so
/// unrelated repaints do not step frozen emotes.
#[derive(Default)]
struct EmoteTickScheduler {
    pending: HashMap<EntityId, TickEntry>,
    paused: HashSet<EntityId>,
    paused_at_ms: Option<u64>,
}

impl Global for EmoteTickScheduler {}

/// Pauses animated emote ticks while Lobby is not the active window, and wakes any paused views
/// when focus returns.
pub fn set_window_active(active: bool, cx: &mut App) {
    if !cx.has_global::<EmoteTickScheduler>() {
        if active {
            return;
        }
        cx.set_global(EmoteTickScheduler::default());
    }
    let to_notify: Vec<EntityId> = {
        let scheduler = cx.global_mut::<EmoteTickScheduler>();
        if active {
            scheduler.paused_at_ms = None;
            scheduler.paused.drain().collect()
        } else {
            scheduler.paused_at_ms.get_or_insert_with(elapsed_ms);
            let views: Vec<EntityId> = scheduler.pending.drain().map(|(view, _)| view).collect();
            scheduler.paused.extend(views);
            Vec::new()
        }
    };
    for view in to_notify {
        cx.notify(view);
    }
}

fn pause_view_tick(view: EntityId, cx: &mut App) -> u64 {
    if !cx.has_global::<EmoteTickScheduler>() {
        cx.set_global(EmoteTickScheduler::default());
    }
    let scheduler = cx.global_mut::<EmoteTickScheduler>();
    scheduler.pending.remove(&view);
    scheduler.paused.insert(view);
    *scheduler.paused_at_ms.get_or_insert_with(elapsed_ms)
}

fn schedule_view_tick(view: EntityId, wait_ms: u64, cx: &mut App) {
    let wait = Duration::from_millis(wait_ms.max(MIN_TICK_MS));
    let due = Instant::now() + wait;
    if !cx.has_global::<EmoteTickScheduler>() {
        cx.set_global(EmoteTickScheduler::default());
    }
    let scheduler = cx.global_mut::<EmoteTickScheduler>();
    scheduler.paused_at_ms = None;
    scheduler.paused.remove(&view);
    if scheduler.pending.get(&view).is_some_and(|e| e.due <= due) {
        return;
    }
    let timer = cx.background_executor().timer(wait);
    let task = cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| {
            if cx.has_global::<EmoteTickScheduler>() {
                let pending = &mut cx.global_mut::<EmoteTickScheduler>().pending;
                if pending.get(&view).is_some_and(|e| e.due == due) {
                    pending.remove(&view);
                }
            }
            cx.notify(view);
        });
    });
    cx.global_mut::<EmoteTickScheduler>()
        .pending
        .insert(view, TickEntry { due, _task: task });
}

/// Renders an [`EmoteTexture`] with all animated instances synchronized to one shared clock and
/// coalesced frame pacing per view.
pub fn synced_emote_img(texture: EmoteTexture) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            if texture.image.frame_count() == 0 {
                return;
            }
            let frame_index = if texture.is_animated() && !cx.reduce_motion() {
                if window.is_window_active() {
                    let (idx, remaining_ms) = texture.frame_at(elapsed_ms());
                    if window.is_visible() {
                        schedule_view_tick(window.current_view(), remaining_ms, cx);
                    }
                    idx
                } else {
                    let frozen = pause_view_tick(window.current_view(), cx);
                    texture.frame_at(frozen).0
                }
            } else {
                0
            };
            let image_bounds =
                ObjectFit::Contain.get_bounds(bounds, texture.image.size(frame_index));
            let _ = window.paint_image(
                bounds,
                image_bounds,
                Corners::default(),
                texture.image.clone(),
                frame_index,
                false,
            );
        },
    )
    .size_full()
}

pub struct EmoteImages {
    cache: EmoteCache,
    lru: Lru<SevenTvId, EmoteTexture>,
    loading: HashMap<SevenTvId, Task<()>>,
    failed: HashSet<SevenTvId>,
    evicted: Vec<Arc<RenderImage>>,
}

impl EmoteImages {
    pub fn new(cache: EmoteCache, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this: &mut EmoteImages, cx| {
            let held = this.lru.clear().into_iter().map(|t| t.image);
            for image in this.evicted.drain(..).chain(held) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            cache,
            lru: Lru::new(EMOTE_DECODED_BUDGET_BYTES),
            loading: HashMap::new(),
            failed: HashSet::new(),
            evicted: Vec::new(),
        }
    }

    pub fn retry_failed(&mut self) {
        self.failed.clear();
    }

    /// Read-only fast path for already-loaded or failed emotes; avoids leasing the entity mutably
    /// on every animation frame when hundreds of emotes are visible.
    pub fn peek(&self, id: &SevenTvId) -> Option<EmoteSlot> {
        if let Some(texture) = self.lru.peek(id) {
            return Some(EmoteSlot::Ready(texture.clone()));
        }
        if self.failed.contains(id) {
            return Some(EmoteSlot::Failed);
        }
        if self.loading.contains_key(id) {
            return Some(EmoteSlot::Loading);
        }
        None
    }

    pub fn slot(&mut self, id: &SevenTvId, cx: &mut Context<Self>) -> EmoteSlot {
        if let Some(texture) = self.lru.get(id) {
            return EmoteSlot::Ready(texture.clone());
        }
        if self.failed.contains(id) {
            return EmoteSlot::Failed;
        }
        if !self.loading.contains_key(id) {
            let task = self.cache.image(id);
            let at = id.clone();
            let load = cx.spawn(async move |this, cx| {
                let decoded = task.await.unwrap_or(Err(EmoteCacheError::Decode));
                let _ = this.update(cx, |images, cx| images.arrived(at, decoded, cx));
            });
            self.loading.insert(id.clone(), load);
        }
        EmoteSlot::Loading
    }

    pub fn release(&mut self, window: &mut Window) {
        for image in self.evicted.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    fn arrived(
        &mut self,
        id: SevenTvId,
        decoded: Result<DecodedEmote, EmoteCacheError>,
        cx: &mut Context<Self>,
    ) {
        self.loading.remove(&id);
        match decoded.map(render_emote) {
            Ok(Some((texture, weight))) => {
                let out = self.lru.insert(id, texture, weight);
                self.evicted.extend(out.into_iter().map(|t| t.image));
            }
            Ok(None) => {
                tracing::warn!(%id, "decoded 7TV emote had invalid frame dimensions");
                self.failed.insert(id);
            }
            Err(error) => {
                tracing::warn!(%id, %error, "7TV emote could not be loaded");
                self.failed.insert(id);
            }
        }
        cx.notify();
    }
}

fn render_emote(decoded: DecodedEmote) -> Option<(EmoteTexture, usize)> {
    let weight = decoded.bytes();
    let mut frames = Vec::with_capacity(decoded.frames.len());
    let mut cumulative_ms = Vec::with_capacity(decoded.frames.len());
    let mut total_ms = 0u64;
    for f in decoded.frames {
        let buffer = RgbaImage::from_raw(f.width, f.height, f.bgra)?;
        let delay_ms = u64::from(f.delay_ms.max(1));
        total_ms = total_ms.saturating_add(delay_ms);
        cumulative_ms.push(total_ms);
        let delay = Delay::from_numer_denom_ms(f.delay_ms, 1);
        frames.push(Frame::from_parts(buffer, 0, 0, delay));
    }
    if frames.is_empty() {
        return None;
    }
    let texture = EmoteTexture {
        image: Arc::new(RenderImage::new(frames)),
        cumulative_ms: cumulative_ms.into(),
        total_ms,
    };
    Some((texture, weight))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_frame_lookup_wraps_and_reports_exact_remaining_delay() {
        let mk = |delay_ms| lobby_client::DecodedFrame {
            width: 2,
            height: 2,
            bgra: vec![255; 16],
            delay_ms,
        };
        let (tex, _) = render_emote(DecodedEmote {
            frames: vec![mk(30), mk(70), mk(50)],
        })
        .unwrap();
        assert!(tex.is_animated());
        assert_eq!(tex.frame_at(0), (0, 30));
        assert_eq!(tex.frame_at(29), (0, 1));
        assert_eq!(tex.frame_at(30), (1, 70));
        assert_eq!(tex.frame_at(99), (1, 1));
        assert_eq!(tex.frame_at(100), (2, 50));
        assert_eq!(tex.frame_at(150), (0, 30));
        assert_eq!(tex.frame_at(335), (1, 65));
    }
}
